use crate::config::{home_dir, AiConfig};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const HF_GIGAAM_V4_BASE: &str = "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main";
const GIGAAM_FILES: &[(&str, u64)] = &[
    ("v4_ctc.int8.onnx", 10 * 1024 * 1024),
    ("v4_ctc_e2e_vocab.txt", 100),
    ("config.json", 40),
];

const HF_GIGAAM_VAD_BASE: &str = "https://huggingface.co/istupakov/gigaam-vad-onnx/resolve/main";
const GIGAAM_VAD_FILES: &[(&str, u64)] = &[("vad.onnx", 100 * 1024), ("config.json", 20)];

const OWW_RELEASE_BASE: &str = "https://github.com/dscripka/openWakeWord/releases/download/v0.5.1";
const OWW_FILES: &[(&str, u64)] = &[
    ("melspectrogram.onnx", 100 * 1024),
    ("embedding_model.onnx", 100 * 1024),
    ("hey_jarvis_v0.1.onnx", 10 * 1024),
    ("alexa_v0.1.onnx", 10 * 1024),
    ("hey_mycroft_v0.1.onnx", 10 * 1024),
];

const ORT_VERSION: &str = "1.32.0";

const KNOWN_BUILTIN_WAKE_MODELS: &[&str] = &[
    "hey_jarvis",
    "alexa",
    "hey_mycroft",
    "hey_rhasspy",
    "timer",
    "weather",
];

pub fn default_wake_words() -> Vec<String> {
    vec![
        "hey_jarvis".to_string(),
        "alexa".to_string(),
        "hey_mycroft".to_string(),
    ]
}

/// Filters configured wake words to valid built-in openWakeWord names or existing ONNX paths,
/// falling back to `default_wake_words()` when none match (e.g. legacy Russian word lists).
pub fn effective_wake_words(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if KNOWN_BUILTIN_WAKE_MODELS.contains(&lower.as_str()) {
            if !out.contains(&lower) {
                out.push(lower);
            }
            continue;
        }
        let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
            home_dir().join(rest)
        } else {
            PathBuf::from(trimmed)
        };
        if expanded.is_file() {
            let s = expanded.to_string_lossy().to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    if out.is_empty() {
        default_wake_words()
    } else {
        out
    }
}

pub fn asr_dir() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("strawhat").join("asr")
}

pub fn gigaam_model_dir() -> PathBuf {
    asr_dir().join("gigaam-v4")
}

pub fn gigaam_vad_dir() -> PathBuf {
    asr_dir().join("gigaam-vad")
}

pub fn openwakeword_dir() -> PathBuf {
    asr_dir().join("openwakeword")
}

pub fn onnxruntime_local_path() -> PathBuf {
    asr_dir().join("libonnxruntime.so")
}

pub fn find_onnxruntime_lib() -> Option<PathBuf> {
    if let Some(val) = env::var_os("STRAWHAT_ONNXRUNTIME_LIB") {
        let p = PathBuf::from(val);
        if p.is_file() {
            return Some(p);
        }
    }
    let local = onnxruntime_local_path();
    if local.is_file() {
        return Some(local);
    }
    for cand in [
        "/usr/lib/libonnxruntime.so",
        "/usr/lib/libonnxruntime.so.1",
        "/usr/lib64/libonnxruntime.so",
        "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
        "/usr/lib/aarch64-linux-gnu/libonnxruntime.so",
        "/usr/local/lib/libonnxruntime.so",
    ] {
        let p = PathBuf::from(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn is_onnxruntime_installed() -> bool {
    find_onnxruntime_lib().is_some()
}

pub fn is_gigaam_installed() -> bool {
    gigaam_model_dir().join("v4_ctc.int8.onnx").is_file()
        && gigaam_model_dir().join("v4_ctc_e2e_vocab.txt").is_file()
        && is_onnxruntime_installed()
}

pub fn is_gigaam_vad_installed() -> bool {
    gigaam_vad_dir().join("vad.onnx").is_file()
}

pub fn is_openwakeword_installed() -> bool {
    let dir = openwakeword_dir();
    dir.join("melspectrogram.onnx").is_file() && dir.join("embedding_model.onnx").is_file()
}

fn download_files(base_url: &str, dest_dir: &Path, files: &[(&str, u64)]) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("create {}: {e}", dest_dir.display()))?;
    for (name, min_bytes) in files {
        let dest = dest_dir.join(name);
        if fs::metadata(&dest)
            .map(|m| m.is_file() && m.len() >= *min_bytes)
            .unwrap_or(false)
        {
            println!("Already present: {}", dest.display());
            continue;
        }
        let url = format!("{base_url}/{name}");
        let tmp = dest.with_extension("part");
        println!("Downloading {url} -> {}", dest.display());
        let status = Command::new("curl")
            .args(["-fL", "--retry", "3", "-o"])
            .arg(&tmp)
            .arg(&url)
            .status()
            .map_err(|e| format!("curl failed: {e}"))?;
        if !status.success() {
            let _ = fs::remove_file(&tmp);
            return Err(format!("curl failed downloading {url}"));
        }
        fs::rename(&tmp, &dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    }
    Ok(())
}

pub fn ensure_onnxruntime_installed() -> Result<PathBuf, String> {
    if let Some(found) = find_onnxruntime_lib() {
        println!("ONNX Runtime already available: {}", found.display());
        return Ok(found);
    }
    let ort_arch = match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => {
            return Err(format!(
                "unsupported architecture '{other}' for auto ONNX Runtime download; install system onnxruntime"
            ));
        }
    };
    let dest = onnxruntime_local_path();
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let tmp_dir = env::temp_dir().join(format!("strawhat-ort-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("create temp dir: {e}"))?;

    let archive = tmp_dir.join("onnxruntime.tgz");
    let url = format!(
        "https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/onnxruntime-linux-{ort_arch}-{ORT_VERSION}.tgz"
    );
    println!("Downloading ONNX Runtime {ORT_VERSION} ({ort_arch})...");
    let dl = Command::new("curl")
        .args(["-fL", "--retry", "3", "-o"])
        .arg(&archive)
        .arg(&url)
        .status()
        .map_err(|e| format!("curl failed: {e}"))?;
    if !dl.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("failed downloading {url}"));
    }
    let untar = Command::new("tar")
        .args(["-xzf"])
        .arg(&archive)
        .arg("-C")
        .arg(&tmp_dir)
        .status()
        .map_err(|e| format!("tar failed: {e}"))?;
    if !untar.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err("failed extracting onnxruntime archive".to_string());
    }

    let mut best_so: Option<(u64, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(&tmp_dir) {
        for entry in entries.flatten() {
            let lib_dir = entry.path().join("lib");
            if !lib_dir.is_dir() {
                continue;
            }
            if let Ok(libs) = fs::read_dir(&lib_dir) {
                for lf in libs.flatten() {
                    let p = lf.path();
                    let name = lf.file_name().to_string_lossy().to_string();
                    if !name.starts_with("libonnxruntime.so") {
                        continue;
                    }
                    let Ok(meta) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if meta.file_type().is_file() {
                        let len = meta.len();
                        if best_so.as_ref().map(|(b, _)| len > *b).unwrap_or(true) {
                            best_so = Some((len, p));
                        }
                    }
                }
            }
        }
    }
    let Some((_, src_so)) = best_so else {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err("libonnxruntime.so not found inside downloaded archive".to_string());
    };
    let tmp_dest = dest.with_extension("so.tmp");
    fs::copy(&src_so, &tmp_dest).map_err(|e| {
        let _ = fs::remove_dir_all(&tmp_dir);
        format!("copy libonnxruntime.so: {e}")
    })?;
    fs::rename(&tmp_dest, &dest).map_err(|e| {
        let _ = fs::remove_dir_all(&tmp_dir);
        format!("install libonnxruntime.so: {e}")
    })?;
    let _ = fs::remove_dir_all(&tmp_dir);
    println!("Installed ONNX Runtime -> {}", dest.display());
    Ok(dest)
}

pub fn install_gigaam_v4() -> Result<(), String> {
    download_files(HF_GIGAAM_V4_BASE, &gigaam_model_dir(), GIGAAM_FILES)?;
    download_files(HF_GIGAAM_VAD_BASE, &gigaam_vad_dir(), GIGAAM_VAD_FILES)?;
    download_files(OWW_RELEASE_BASE, &openwakeword_dir(), OWW_FILES)?;
    ensure_onnxruntime_installed()?;
    println!(
        "Native Rust GigaAM v4 + GigaAM-VAD + openWakeWord ready (no Python) in {}",
        asr_dir().display()
    );
    Ok(())
}

pub fn transcribe_whisper_api(wav_path: &Path, cfg: &AiConfig) -> Result<String, String> {
    let url = if cfg.stt_api_url.trim().is_empty() {
        "https://api.openai.com/v1/audio/transcriptions"
    } else {
        cfg.stt_api_url.trim()
    };
    let key = if !cfg.stt_api_key.trim().is_empty() {
        cfg.stt_api_key.trim().to_string()
    } else {
        env::var("OPENAI_API_KEY").unwrap_or_default()
    };
    let model = if cfg.stt_model.trim().is_empty() {
        "whisper-1"
    } else {
        cfg.stt_model.trim()
    };
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "30", "-X", "POST", url]);
    if !key.is_empty() {
        cmd.args(["-H", &format!("Authorization: Bearer {key}")]);
    }
    cmd.args(["-F", &format!("file=@{}", wav_path.display())])
        .args(["-F", &format!("model={model}")]);
    let out = cmd
        .output()
        .map_err(|e| format!("whisper-api curl failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("whisper-api json: {e}"))?;
    Ok(v.get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerLineEvent {
    Wake,
    Command(String),
    Status(String),
    UtteranceWav(PathBuf),
}

pub fn parse_worker_event_line(line: &str) -> Option<WorkerLineEvent> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match v.get("event").and_then(serde_json::Value::as_str)? {
        "wake" => Some(WorkerLineEvent::Wake),
        "command" => {
            let text = v
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            (!text.is_empty()).then_some(WorkerLineEvent::Command(text))
        }
        "status" => {
            let text = v
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            Some(WorkerLineEvent::Status(text))
        }
        "utterance_wav" => {
            let p = v
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            (!p.is_empty()).then(|| WorkerLineEvent::UtteranceWav(PathBuf::from(p)))
        }
        _ => None,
    }
}

pub fn transcribe_file_once(wav_path: &Path, cfg: &AiConfig) -> Result<String, String> {
    if cfg.stt_backend.eq_ignore_ascii_case("whisper-api") {
        return transcribe_whisper_api(wav_path, cfg);
    }
    crate::ai::voice_engine::transcribe_wav_file(wav_path)
}

pub fn run_voice_worker_cli(args: &[String]) -> Result<(), String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--transcribe" {
            let wav = args
                .get(i + 1)
                .ok_or("usage: strawhat voice-worker --transcribe <wav-path>")?;
            let text = crate::ai::voice_engine::transcribe_wav_file(Path::new(wav))?;
            println!(
                "{}",
                serde_json::json!({ "event": "command", "text": text })
            );
            return Ok(());
        }
        i += 1;
    }
    crate::ai::voice_engine::run_listen_worker()
}

fn spawn_audio_capture() -> Result<Child, String> {
    let candidates: &[(&str, &[&str])] = &[
        (
            "pw-record",
            &["--format", "s16", "--rate", "16000", "--channels", "1", "-"],
        ),
        (
            "parecord",
            &["--raw", "--format=s16le", "--rate=16000", "--channels=1"],
        ),
        (
            "arecord",
            &[
                "-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "raw", "-",
            ],
        ),
    ];
    for (bin, args) in candidates {
        if let Ok(child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            return Ok(child);
        }
    }
    Err("no audio capture utility found (need pw-record, parecord, or arecord)".to_string())
}

pub enum VoiceEvent {
    WakeDetected,
    Command(String),
    Status(String),
}

pub fn run_voice_loop(
    cfg: AiConfig,
    stop: Arc<AtomicBool>,
    on_event: impl Fn(VoiceEvent) + Send + 'static,
) -> Result<(), String> {
    if !is_gigaam_installed() && !cfg.stt_backend.eq_ignore_ascii_case("whisper-api") {
        on_event(VoiceEvent::Status(
            crate::i18n::tr(
                "GigaAM не установлен (strawhat voice install)",
                "GigaAM missing (strawhat voice install)",
            )
            .to_string(),
        ));
        return Err("GigaAM v4 or libonnxruntime.so not installed".to_string());
    }
    let exe = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let mut cap = spawn_audio_capture()?;
    let cap_stdout = cap.stdout.take().ok_or("audio capture stdout missing")?;
    let wake_models = effective_wake_words(&cfg.wake_words).join(",");

    let mut worker = match Command::new(exe)
        .args(["voice-worker", "--listen"])
        .env("STRAWHAT_STT_BACKEND", &cfg.stt_backend)
        .env(
            "STRAWHAT_WAKE_ENABLED",
            if cfg.wake_word_enabled { "1" } else { "0" },
        )
        .env("STRAWHAT_WAKE_MODELS", wake_models)
        .stdin(Stdio::from(cap_stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = cap.kill();
            let _ = cap.wait();
            on_event(VoiceEvent::Status(format!("Voice worker error: {e}")));
            return Err(format!("failed to spawn voice-worker: {e}"));
        }
    };

    let Some(stdout) = worker.stdout.take() else {
        let _ = cap.kill();
        let _ = worker.kill();
        return Err("voice worker stdout missing".to_string());
    };
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(line) = line else {
            break;
        };
        match parse_worker_event_line(&line) {
            Some(WorkerLineEvent::Wake) => on_event(VoiceEvent::WakeDetected),
            Some(WorkerLineEvent::Command(text)) => on_event(VoiceEvent::Command(text)),
            Some(WorkerLineEvent::Status(text)) => on_event(VoiceEvent::Status(text)),
            Some(WorkerLineEvent::UtteranceWav(wav_path)) => {
                if let Ok(text) = transcribe_whisper_api(&wav_path, &cfg) {
                    if !text.trim().is_empty() {
                        on_event(VoiceEvent::Command(text));
                    }
                }
                let _ = fs::remove_file(&wav_path);
            }
            None => {}
        }
    }

    let _ = cap.kill();
    let _ = cap.wait();
    let _ = worker.kill();
    let _ = worker.wait();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_worker_events_and_resolves_default_wake_words() {
        assert_eq!(
            parse_worker_event_line(r#"{"event":"wake"}"#),
            Some(WorkerLineEvent::Wake)
        );
        assert_eq!(
            parse_worker_event_line(r#"{"event":"command","text":"открой браузер"}"#),
            Some(WorkerLineEvent::Command("открой браузер".to_string()))
        );
        assert_eq!(
            parse_worker_event_line(r#"{"event":"status","text":""}"#),
            Some(WorkerLineEvent::Status(String::new()))
        );
        assert_eq!(
            parse_worker_event_line(r#"{"event":"command","text":"  "}"#),
            None
        );

        let fallback = effective_wake_words(&["strawhat".to_string(), "страухат".to_string()]);
        assert_eq!(fallback, vec!["hey_jarvis", "alexa", "hey_mycroft"]);
        assert_eq!(
            effective_wake_words(&["Alexa".to_string()]),
            vec!["alexa".to_string()]
        );
    }
}
