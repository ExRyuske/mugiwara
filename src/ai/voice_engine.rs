use crate::ai::voice::{find_onnxruntime_lib, gigaam_model_dir, gigaam_vad_dir, openwakeword_dir};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde_json::json;
use std::env;
use std::f64::consts::PI;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 320;
const HOP_LENGTH: usize = 160;
const N_MELS: usize = 64;
const N_BINS: usize = N_FFT / 2 + 1; // 161
const CLAMP_MIN: f32 = 1e-9;
const CLAMP_MAX: f32 = 1e9;

const VAD_WINDOW_FRAMES: usize = 1000;
const VAD_WINDOW_SAMPLES: usize = (VAD_WINDOW_FRAMES - 1) * HOP_LENGTH + N_FFT; // 160_160
const ASR_MAX_CHUNK_SAMPLES: usize = 25 * SAMPLE_RATE;
const ASR_CHUNK_SAMPLES: usize = 20 * SAMPLE_RATE;

const OWW_CHUNK: usize = 1280; // 80ms @ 16kHz
const OWW_MEL_TAIL: usize = OWW_CHUNK + HOP_LENGTH * 3; // 1760
const OWW_MEL_FRAMES_REQ: usize = 76;
const OWW_MEL_MAX: usize = 10 * 97;
const OWW_EMBED_DIM: usize = 96;
const OWW_EMBED_MAX: usize = 120;
const OWW_THRESHOLD: f32 = 0.5;
const OWW_WARMUP_CHUNKS: usize = 5;

const VAD_CHUNKS: usize = 4; // 4 * 80ms = 320ms
const VAD_THRESHOLD: f32 = 0.5;
const PRE_ROLL_BLOCKS: usize = 2;
const SILENCE_BLOCKS: usize = 3;
const MAX_UTT_BLOCKS: usize = 48; // ~15s
const MIN_UTT_SAMPLES: usize = 5120; // 0.32s @ 16kHz

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn init_ort() -> Result<&'static Environment, String> {
    let res = ORT_ENV.get_or_init(|| {
        let lib_path = find_onnxruntime_lib().ok_or_else(|| {
            "libonnxruntime.so not found; run `strawhat voice install` or install onnxruntime"
                .to_string()
        })?;
        ort::init_from(&lib_path)
            .map_err(|e| format!("failed to load {}: {e}", lib_path.display()))?
            .with_name("strawhat")
            .build()
            .map_err(|e| format!("ort environment init failed: {e}"))
    });
    match res {
        Ok(env) => Ok(env),
        Err(e) => Err(e.clone()),
    }
}

fn load_ort_session(
    env: &Environment,
    path: &Path,
    intra_threads: usize,
) -> Result<Session, String> {
    Session::builder(env)
        .map_err(|e| format!("ort session builder: {e}"))?
        .with_intra_threads(intra_threads)
        .map_err(|e| format!("ort intra threads: {e}"))?
        .commit_from_file(path)
        .map_err(|e| format!("load ONNX {}: {e}", path.display()))
}

pub struct GigaamPreprocessor {
    window: [f32; N_FFT],
    fbanks: Vec<f32>, // [N_BINS * N_MELS]
    fft: Arc<dyn Fft<f32>>,
}

impl GigaamPreprocessor {
    pub fn new() -> Self {
        let mut window = [0.0f32; N_FFT];
        for (n, slot) in window.iter_mut().enumerate() {
            // Periodic Hann window matching np.hanning(N_FFT + 1)[:-1]
            *slot = (0.5 * (1.0 - (2.0 * PI * n as f64 / N_FFT as f64).cos())) as f32;
        }
        let fbanks = build_htk_mel_fbanks();
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(N_FFT);
        Self {
            window,
            fbanks,
            fft,
        }
    }

    /// Computes `[1, 64, n_frames]` log-mel features matching `onnx-asr`'s `gigaam_v4` preprocessor.
    pub fn extract(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        if samples.len() < N_FFT {
            return (Vec::new(), 0);
        }
        let n_frames = (samples.len() - N_FFT) / HOP_LENGTH + 1;
        let mut out = vec![0.0f32; N_MELS * n_frames];
        let mut buf = vec![Complex::new(0.0f32, 0.0f32); N_FFT];
        let mut power = [0.0f32; N_BINS];

        for t in 0..n_frames {
            let start = t * HOP_LENGTH;
            for i in 0..N_FFT {
                buf[i] = Complex::new(samples[start + i] * self.window[i], 0.0);
            }
            self.fft.process(&mut buf);
            for k in 0..N_BINS {
                let c = buf[k];
                power[k] = c.re * c.re + c.im * c.im;
            }
            for m in 0..N_MELS {
                let mut acc = 0.0f32;
                for (k, &pk) in power.iter().enumerate() {
                    acc += pk * self.fbanks[k * N_MELS + m];
                }
                out[m * n_frames + t] = acc.clamp(CLAMP_MIN, CLAMP_MAX).ln();
            }
        }
        (out, n_frames)
    }
}

fn hz_to_mel_htk(f: f64) -> f64 {
    2595.0 * (1.0 + f / 700.0).log10()
}

fn mel_to_hz_htk(m: f64) -> f64 {
    700.0 * (10.0_f64.powf(m / 2595.0) - 1.0)
}

fn build_htk_mel_fbanks() -> Vec<f32> {
    let m_min = hz_to_mel_htk(0.0);
    let m_max = hz_to_mel_htk(SAMPLE_RATE as f64 * 0.5);
    let mut f_pts = [0.0f64; N_MELS + 2];
    for (i, slot) in f_pts.iter_mut().enumerate() {
        let m = m_min + (m_max - m_min) * (i as f64) / ((N_MELS + 1) as f64);
        *slot = mel_to_hz_htk(m);
    }

    let mut fb = vec![0.0f32; N_BINS * N_MELS];
    let df = (SAMPLE_RATE as f64 * 0.5) / ((N_BINS - 1) as f64);
    for k in 0..N_BINS {
        let freq = k as f64 * df;
        for m in 0..N_MELS {
            let f0 = f_pts[m];
            let f1 = f_pts[m + 1];
            let f2 = f_pts[m + 2];
            let down = (freq - f0) / (f1 - f0);
            let up = (f2 - freq) / (f2 - f1);
            fb[k * N_MELS + m] = down.min(up).max(0.0) as f32;
        }
    }
    fb
}

pub struct GigaamVad {
    session: Session,
}

impl GigaamVad {
    pub fn load(path: &Path) -> Result<Self, String> {
        let env = init_ort()?;
        let session = load_ort_session(env, path, 2)?;
        Ok(Self { session })
    }

    pub fn max_speech_prob(
        &mut self,
        pre: &GigaamPreprocessor,
        samples: &[f32],
    ) -> Result<f32, String> {
        if samples.len() < N_FFT {
            return Ok(0.0);
        }
        let mut max_p = 0.0f32;
        let step = VAD_WINDOW_FRAMES * HOP_LENGTH;
        let mut start = 0usize;
        while start < samples.len() {
            let end = (start + VAD_WINDOW_SAMPLES).min(samples.len());
            let chunk = &samples[start..end];
            if chunk.len() < N_FFT {
                break;
            }
            let (feats, n_frames) = pre.extract(chunk);
            if n_frames == 0 {
                break;
            }
            let t_feats = Tensor::from_array(([1usize, N_MELS, n_frames], feats))
                .map_err(|e| format!("VAD feats tensor: {e}"))?;
            let t_lens = Tensor::from_array(([1usize], vec![n_frames as i64]))
                .map_err(|e| format!("VAD lengths tensor: {e}"))?;
            let outputs = self
                .session
                .run(ort::inputs!["features" => t_feats, "lengths" => t_lens])
                .map_err(|e| format!("VAD run: {e}"))?;
            let (_, logits) = outputs["logits"]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("VAD logits extract: {e}"))?;
            for &logit in logits {
                let p = 1.0 / (1.0 + (-logit).exp());
                if p > max_p {
                    max_p = p;
                }
            }
            if end == samples.len() {
                break;
            }
            start += step;
        }
        Ok(max_p)
    }

    pub fn is_speech(
        &mut self,
        pre: &GigaamPreprocessor,
        samples: &[f32],
        threshold: f32,
    ) -> Result<bool, String> {
        Ok(self.max_speech_prob(pre, samples)? >= threshold)
    }
}

pub struct GigaamAsr {
    session: Session,
    vocab: Vec<String>,
    blank_id: usize,
}

impl GigaamAsr {
    pub fn load(model_path: &Path, vocab_path: &Path) -> Result<Self, String> {
        let env = init_ort()?;
        let (vocab, blank_id) = load_vocab(vocab_path)?;
        let session = load_ort_session(env, model_path, 4)?;
        Ok(Self {
            session,
            vocab,
            blank_id,
        })
    }

    pub fn transcribe(
        &mut self,
        pre: &GigaamPreprocessor,
        samples: &[f32],
    ) -> Result<String, String> {
        if samples.len() < N_FFT {
            return Ok(String::new());
        }
        if samples.len() <= ASR_MAX_CHUNK_SAMPLES {
            return self.transcribe_chunk(pre, samples);
        }
        let mut parts = Vec::new();
        for chunk in samples.chunks(ASR_CHUNK_SAMPLES) {
            if chunk.len() < N_FFT {
                continue;
            }
            let txt = self.transcribe_chunk(pre, chunk)?;
            if !txt.trim().is_empty() {
                parts.push(txt);
            }
        }
        Ok(parts.join(" "))
    }

    fn transcribe_chunk(
        &mut self,
        pre: &GigaamPreprocessor,
        samples: &[f32],
    ) -> Result<String, String> {
        let (feats, n_frames) = pre.extract(samples);
        if n_frames == 0 {
            return Ok(String::new());
        }
        let t_feats = Tensor::from_array(([1usize, N_MELS, n_frames], feats))
            .map_err(|e| format!("ASR feats tensor: {e}"))?;
        let t_lens = Tensor::from_array(([1usize], vec![n_frames as i64]))
            .map_err(|e| format!("ASR lengths tensor: {e}"))?;
        let outputs = self
            .session
            .run(ort::inputs!["features" => t_feats, "feature_lengths" => t_lens])
            .map_err(|e| format!("ASR run: {e}"))?;
        let (lp_shape, lp_data) = outputs["e2e_log_probs"]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("ASR log_probs extract: {e}"))?;
        if lp_shape.len() < 3 {
            return Err(format!("unexpected e2e_log_probs rank: {}", lp_shape.len()));
        }
        let max_steps = lp_shape[1].max(0) as usize;
        let vocab_size = lp_shape[2].max(0) as usize;
        let valid_steps = outputs["encoded_lengths"]
            .try_extract_tensor::<i64>()
            .ok()
            .and_then(|(_, s)| s.first().copied())
            .map(|n| (n.max(0) as usize).min(max_steps))
            .unwrap_or(max_steps);
        Ok(decode_ctc_greedy(
            lp_data,
            valid_steps,
            vocab_size,
            &self.vocab,
            self.blank_id,
        ))
    }
}

pub fn load_vocab(path: &Path) -> Result<(Vec<String>, usize), String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("read vocab {}: {e}", path.display()))?;
    let mut entries: Vec<(usize, String)> = Vec::new();
    let mut max_id = 0usize;
    let mut blank_id: Option<usize> = None;
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let Some((tok, id_str)) = trimmed.rsplit_once(char::is_whitespace) else {
            continue;
        };
        let Ok(id) = id_str.trim().parse::<usize>() else {
            continue;
        };
        let tok_clean = tok.trim_end();
        if tok_clean == "<blk>" || tok_clean == "<blank>" {
            blank_id = Some(id);
        }
        if id > max_id {
            max_id = id;
        }
        entries.push((id, tok_clean.to_string()));
    }
    if entries.is_empty() {
        return Err(format!("vocab file {} is empty", path.display()));
    }
    let mut vocab = vec![String::new(); max_id + 1];
    for (id, tok) in entries {
        vocab[id] = tok;
    }
    let blank = blank_id.unwrap_or(vocab.len().saturating_sub(1));
    Ok((vocab, blank))
}

pub fn decode_ctc_greedy(
    log_probs: &[f32],
    valid_steps: usize,
    vocab_size: usize,
    vocab: &[String],
    blank_id: usize,
) -> String {
    if vocab_size == 0 || valid_steps == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut prev: Option<usize> = None;
    for t in 0..valid_steps {
        let off = t * vocab_size;
        if off + vocab_size > log_probs.len() {
            break;
        }
        let row = &log_probs[off..off + vocab_size];
        let mut best_id = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (idx, &v) in row.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_id = idx;
            }
        }
        if best_id != blank_id && prev != Some(best_id) {
            if let Some(tok) = vocab.get(best_id) {
                out.push_str(tok);
            }
        }
        prev = Some(best_id);
    }
    out.replace('\u{2581}', " ").trim().to_string()
}

struct WakeClassifier {
    name: String,
    session: Session,
    input_name: String,
    req_frames: usize,
}

pub struct OpenWakeWord {
    melspec: Session,
    embedding: Session,
    classifiers: Vec<WakeClassifier>,
    raw_ring: Vec<f32>,
    melspec_buf: Vec<[f32; 32]>,
    embed_buf: Vec<[f32; OWW_EMBED_DIM]>,
    warmup_chunks: usize,
}

impl OpenWakeWord {
    pub fn load(models_dir: &Path, wake_words: &[String]) -> Result<Self, String> {
        let env = init_ort()?;
        let mel_path = models_dir.join("melspectrogram.onnx");
        let emb_path = models_dir.join("embedding_model.onnx");
        if !mel_path.is_file() || !emb_path.is_file() {
            return Err("openWakeWord base ONNX models missing".to_string());
        }
        let melspec = load_ort_session(env, &mel_path, 1)?;
        let embedding = load_ort_session(env, &emb_path, 1)?;

        let mut classifiers = Vec::new();
        for w in wake_words {
            let trimmed = w.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p = PathBuf::from(trimmed);
            let model_path = if p.is_file() {
                p
            } else {
                let c1 = models_dir.join(format!("{}_v0.1.onnx", trimmed.to_ascii_lowercase()));
                let c2 = models_dir.join(format!("{}.onnx", trimmed.to_ascii_lowercase()));
                if c1.is_file() {
                    c1
                } else if c2.is_file() {
                    c2
                } else {
                    continue;
                }
            };
            let Ok(session) = load_ort_session(env, &model_path, 1) else {
                continue;
            };
            let input_name = session
                .inputs()
                .first()
                .map(|i| i.name().to_string())
                .unwrap_or_else(|| "x.1".to_string());
            let req_frames = session
                .inputs()
                .first()
                .and_then(|i| i.dtype().tensor_shape())
                .and_then(|s| s.get(1).copied())
                .filter(|&d| d > 0)
                .map(|d| d as usize)
                .unwrap_or(16);
            let name = model_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(trimmed)
                .to_string();
            classifiers.push(WakeClassifier {
                name,
                session,
                input_name,
                req_frames,
            });
        }
        if classifiers.is_empty() {
            return Err("no valid openWakeWord classifier ONNX models found".to_string());
        }

        Ok(Self {
            melspec,
            embedding,
            classifiers,
            raw_ring: Vec::with_capacity(OWW_CHUNK * 4),
            melspec_buf: vec![[1.0f32; 32]; OWW_MEL_FRAMES_REQ],
            embed_buf: vec![[0.0f32; OWW_EMBED_DIM]; 16],
            warmup_chunks: 0,
        })
    }

    pub fn reset(&mut self) {
        self.raw_ring.clear();
        self.melspec_buf.clear();
        self.melspec_buf.resize(OWW_MEL_FRAMES_REQ, [1.0f32; 32]);
        self.embed_buf.clear();
        self.embed_buf.resize(16, [0.0f32; OWW_EMBED_DIM]);
        self.warmup_chunks = 0;
    }

    pub fn predict_chunk(&mut self, chunk_i16: &[i16]) -> Result<Option<String>, String> {
        // openWakeWord melspectrogram.onnx expects int16-scale float32 values (NOT normalized [-1, 1]).
        self.raw_ring.extend(chunk_i16.iter().map(|&v| v as f32));
        if self.raw_ring.len() > SAMPLE_RATE * 10 {
            let drop_n = self.raw_ring.len() - SAMPLE_RATE * 10;
            self.raw_ring.drain(..drop_n);
        }
        if self.raw_ring.len() < 400 {
            return Ok(None);
        }

        let tail_len = self.raw_ring.len().min(OWW_MEL_TAIL);
        let tail = self.raw_ring[self.raw_ring.len() - tail_len..].to_vec();
        {
            let mel_in = Tensor::from_array(([1usize, tail_len], tail))
                .map_err(|e| format!("oww melspec tensor: {e}"))?;
            let mel_out = self
                .melspec
                .run(ort::inputs!["input" => mel_in])
                .map_err(|e| format!("oww melspec run: {e}"))?;
            let (_, mel_vals) = mel_out[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("oww melspec extract: {e}"))?;
            for frame in mel_vals.as_chunks::<32>().0 {
                let mut row = [0.0f32; 32];
                for (d, &v) in row.iter_mut().zip(frame.iter()) {
                    *d = v / 10.0 + 2.0;
                }
                self.melspec_buf.push(row);
            }
        }
        if self.melspec_buf.len() > OWW_MEL_MAX {
            let drop_n = self.melspec_buf.len() - OWW_MEL_MAX;
            self.melspec_buf.drain(..drop_n);
        }
        if self.melspec_buf.len() < OWW_MEL_FRAMES_REQ {
            return Ok(None);
        }

        let start = self.melspec_buf.len() - OWW_MEL_FRAMES_REQ;
        let mut emb_input = Vec::with_capacity(OWW_MEL_FRAMES_REQ * 32);
        for row in &self.melspec_buf[start..] {
            emb_input.extend_from_slice(row);
        }
        {
            let emb_in = Tensor::from_array(([1usize, OWW_MEL_FRAMES_REQ, 32, 1], emb_input))
                .map_err(|e| format!("oww emb tensor: {e}"))?;
            let emb_out = self
                .embedding
                .run(ort::inputs!["input_1" => emb_in])
                .map_err(|e| format!("oww emb run: {e}"))?;
            let (_, emb_vals) = emb_out[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("oww emb extract: {e}"))?;
            if emb_vals.len() >= OWW_EMBED_DIM {
                let mut e_row = [0.0f32; OWW_EMBED_DIM];
                e_row.copy_from_slice(&emb_vals[..OWW_EMBED_DIM]);
                self.embed_buf.push(e_row);
                if self.embed_buf.len() > OWW_EMBED_MAX {
                    let drop_n = self.embed_buf.len() - OWW_EMBED_MAX;
                    self.embed_buf.drain(..drop_n);
                }
            }
        }

        self.warmup_chunks = self.warmup_chunks.saturating_add(1);
        if self.warmup_chunks < OWW_WARMUP_CHUNKS {
            return Ok(None);
        }

        let mut detected: Option<String> = None;
        for clf in &mut self.classifiers {
            let req = clf.req_frames;
            let mut feat = vec![0.0f32; req * OWW_EMBED_DIM];
            let avail = self.embed_buf.len().min(req);
            let dst_off = (req - avail) * OWW_EMBED_DIM;
            let src_start = self.embed_buf.len() - avail;
            for (i, row) in self.embed_buf[src_start..].iter().enumerate() {
                let pos = dst_off + i * OWW_EMBED_DIM;
                feat[pos..pos + OWW_EMBED_DIM].copy_from_slice(row);
            }
            let clf_in = Tensor::from_array(([1usize, req, OWW_EMBED_DIM], feat))
                .map_err(|e| format!("oww clf tensor: {e}"))?;
            let clf_out = match clf
                .session
                .run(ort::inputs![clf.input_name.as_str() => clf_in])
            {
                Ok(o) => o,
                Err(_) => continue,
            };
            let score = clf_out[0]
                .try_extract_tensor::<f32>()
                .ok()
                .and_then(|(_, s)| s.first().copied())
                .unwrap_or(0.0);
            if score >= OWW_THRESHOLD {
                detected = Some(clf.name.clone());
                break;
            }
        }
        if detected.is_some() {
            self.reset();
        }
        Ok(detected)
    }
}

pub fn read_wav_mono_16k_f32(path: &Path) -> Result<Vec<f32>, String> {
    let data = fs::read(path).map_err(|e| format!("read wav {}: {e}", path.display()))?;
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(format!("invalid RIFF/WAVE header in {}", path.display()));
    }
    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut pcm_bytes: Option<&[u8]> = None;

    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        pos += 8;
        if pos + size > data.len() {
            break;
        }
        let body = &data[pos..pos + size];
        if id == b"fmt " && size >= 16 {
            audio_format = u16::from_le_bytes([body[0], body[1]]);
            channels = u16::from_le_bytes([body[2], body[3]]);
            sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            bits_per_sample = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            pcm_bytes = Some(body);
        }
        pos += size + (size & 1);
    }

    if audio_format != 1 || bits_per_sample != 16 || channels == 0 || sample_rate == 0 {
        return Err(format!(
            "unsupported WAV format (fmt={audio_format}, bits={bits_per_sample}, ch={channels}, sr={sample_rate}); need PCM16"
        ));
    }
    let pcm = pcm_bytes.ok_or("WAV missing data chunk")?;
    let frame_bytes = channels as usize * 2;
    let n_frames = pcm.len() / frame_bytes;
    let mut mono = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let mut sum = 0.0f32;
        for c in 0..channels as usize {
            let idx = f * frame_bytes + c * 2;
            let s = i16::from_le_bytes([pcm[idx], pcm[idx + 1]]);
            sum += s as f32 / 32768.0;
        }
        mono.push(sum / channels as f32);
    }

    if sample_rate == SAMPLE_RATE as u32 {
        return Ok(mono);
    }
    // Simple linear resampling to 16 kHz
    let ratio = sample_rate as f64 / SAMPLE_RATE as f64;
    let out_len = ((mono.len() as f64) / ratio).round().max(0.0) as usize;
    let mut resampled = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src = i as f64 * ratio;
        let idx = src.floor() as usize;
        if idx + 1 >= mono.len() {
            resampled.push(*mono.last().unwrap_or(&0.0));
        } else {
            let frac = (src - idx as f64) as f32;
            resampled.push(mono[idx] * (1.0 - frac) + mono[idx + 1] * frac);
        }
    }
    Ok(resampled)
}

pub fn write_wav_tmp(pcm_i16: &[i16]) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = env::temp_dir().join(format!("strawhat-utt-{}-{ts}.wav", std::process::id()));
    let data_bytes = (pcm_i16.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    buf.extend_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in pcm_i16 {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(&path, &buf).map_err(|e| format!("write temp wav: {e}"))?;
    Ok(path)
}

fn emit_event(val: serde_json::Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{val}");
    let _ = out.flush();
}

pub fn transcribe_wav_file(path: &Path) -> Result<String, String> {
    let model_path = gigaam_model_dir().join("v4_ctc.int8.onnx");
    let vocab_path = gigaam_model_dir().join("v4_ctc_e2e_vocab.txt");
    let samples = read_wav_mono_16k_f32(path)?;
    let pre = GigaamPreprocessor::new();
    let mut asr = GigaamAsr::load(&model_path, &vocab_path)?;
    asr.transcribe(&pre, &samples)
}

pub fn run_listen_worker() -> Result<(), String> {
    let stt_backend = env::var("STRAWHAT_STT_BACKEND")
        .unwrap_or_else(|_| "gigaam-v4".to_string())
        .to_ascii_lowercase();
    let wake_enabled = env::var("STRAWHAT_WAKE_ENABLED").unwrap_or_else(|_| "1".to_string()) == "1";
    let wake_models: Vec<String> = env::var("STRAWHAT_WAKE_MODELS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();

    let pre = GigaamPreprocessor::new();
    let vad_path = gigaam_vad_dir().join("vad.onnx");
    let mut vad = GigaamVad::load(&vad_path)?;
    let mut asr = if stt_backend == "whisper-api" {
        None
    } else {
        let model_path = gigaam_model_dir().join("v4_ctc.int8.onnx");
        let vocab_path = gigaam_model_dir().join("v4_ctc_e2e_vocab.txt");
        Some(GigaamAsr::load(&model_path, &vocab_path)?)
    };
    let mut oww = if wake_enabled {
        match OpenWakeWord::load(&openwakeword_dir(), &wake_models) {
            Ok(w) => Some(w),
            Err(e) => {
                emit_event(json!({ "event": "status", "text": format!("openWakeWord: {e}") }));
                None
            }
        }
    } else {
        None
    };

    emit_event(json!({ "event": "status", "text": "" }));

    let mut stdin = io::stdin().lock();
    let mut raw_buf = [0u8; OWW_CHUNK * 2];
    let mut chunk_i16 = vec![0i16; OWW_CHUNK];
    let mut pre_roll: std::collections::VecDeque<Vec<i16>> =
        std::collections::VecDeque::with_capacity(PRE_ROLL_BLOCKS);
    let mut vad_buf: Vec<i16> = Vec::with_capacity(OWW_CHUNK * VAD_CHUNKS);
    let mut utt_i16: Vec<i16> = Vec::new();
    let mut utt_blocks = 0usize;
    let mut speaking = false;
    let mut silence_blocks = 0usize;
    let mut wake_until: Option<Instant> = None;

    loop {
        match stdin.read_exact(&mut raw_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("voice stdin read: {e}")),
        }
        for (i, slot) in chunk_i16.iter_mut().enumerate() {
            *slot = i16::from_le_bytes([raw_buf[i * 2], raw_buf[i * 2 + 1]]);
        }

        let in_wake_window = wake_until.map(|t| Instant::now() < t).unwrap_or(false);
        if let Some(ref mut detector) = oww {
            if !speaking && !in_wake_window {
                if let Ok(Some(_)) = detector.predict_chunk(&chunk_i16) {
                    wake_until = Some(Instant::now() + std::time::Duration::from_secs(15));
                    emit_event(json!({ "event": "wake" }));
                    continue;
                }
                if pre_roll.len() == PRE_ROLL_BLOCKS {
                    pre_roll.pop_front();
                }
                pre_roll.push_back(chunk_i16.clone());
                continue;
            }
        }

        vad_buf.extend_from_slice(&chunk_i16);
        if vad_buf.len() < OWW_CHUNK * VAD_CHUNKS {
            continue;
        }
        let block_f32: Vec<f32> = vad_buf.iter().map(|&v| v as f32 / 32768.0).collect();
        let is_speech = vad
            .is_speech(&pre, &block_f32, VAD_THRESHOLD)
            .unwrap_or(false);
        let block_i16 = std::mem::take(&mut vad_buf);
        vad_buf.reserve(OWW_CHUNK * VAD_CHUNKS);

        if !speaking {
            if is_speech {
                speaking = true;
                silence_blocks = 0;
                utt_i16.clear();
                for pr in pre_roll.drain(..) {
                    utt_i16.extend_from_slice(&pr);
                }
                utt_i16.extend_from_slice(&block_i16);
                utt_blocks = 1;
            } else {
                if pre_roll.len() == PRE_ROLL_BLOCKS {
                    pre_roll.pop_front();
                }
                pre_roll.push_back(block_i16);
            }
            continue;
        }

        utt_i16.extend_from_slice(&block_i16);
        utt_blocks += 1;
        if is_speech {
            silence_blocks = 0;
        } else {
            silence_blocks += 1;
        }

        if silence_blocks >= SILENCE_BLOCKS || utt_blocks >= MAX_UTT_BLOCKS {
            speaking = false;
            silence_blocks = 0;
            utt_blocks = 0;
            let captured = std::mem::take(&mut utt_i16);
            if captured.len() < MIN_UTT_SAMPLES {
                continue;
            }
            if stt_backend == "whisper-api" {
                if let Ok(wav_path) = write_wav_tmp(&captured) {
                    wake_until = None;
                    emit_event(json!({
                        "event": "utterance_wav",
                        "path": wav_path.to_string_lossy(),
                    }));
                }
            } else if let Some(ref mut engine) = asr {
                let full_f32: Vec<f32> = captured.iter().map(|&v| v as f32 / 32768.0).collect();
                if let Ok(text) = engine.transcribe(&pre, &full_f32) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        wake_until = None;
                        emit_event(json!({ "event": "command", "text": trimmed }));
                    }
                }
                if oww.is_some() {
                    emit_event(json!({ "event": "status", "text": "" }));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gigaam_preprocessor_shape_and_finite_values() {
        let pre = GigaamPreprocessor::new();
        assert_eq!(pre.fbanks.len(), N_BINS * N_MELS);
        assert!(pre.fbanks.iter().all(|&v| (0.0..=1.0).contains(&v)));

        let samples: Vec<f32> = (0..1600)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16000.0).sin() * 0.2)
            .collect();
        let (feats, n_frames) = pre.extract(&samples);
        assert_eq!(n_frames, (1600 - N_FFT) / HOP_LENGTH + 1);
        assert_eq!(feats.len(), N_MELS * n_frames);
        assert!(feats.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn decodes_ctc_greedy_russian_and_collapses_blanks() {
        let vocab = vec![
            "\u{2581}".to_string(),
            "п".to_string(),
            "р".to_string(),
            "и".to_string(),
            "в".to_string(),
            "е".to_string(),
            "т".to_string(),
            "<blk>".to_string(),
        ];
        let v = vocab.len();
        let seq = [7usize, 0, 1, 1, 7, 2, 3, 4, 5, 6, 7];
        let mut lp = vec![-10.0f32; seq.len() * v];
        for (t, &tok) in seq.iter().enumerate() {
            lp[t * v + tok] = 0.0;
        }
        assert_eq!(decode_ctc_greedy(&lp, seq.len(), v, &vocab, 7), "привет");
    }

    #[test]
    fn wav_write_and_read_roundtrip() {
        let pcm: Vec<i16> = vec![0, 1000, -1000, 16384, -16384, 500];
        let path = write_wav_tmp(&pcm).unwrap();
        let back = read_wav_mono_16k_f32(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(back.len(), pcm.len());
        for (a, b) in back.iter().zip(pcm.iter()) {
            assert!((a - (*b as f32 / 32768.0)).abs() < 1e-4);
        }
    }
}
