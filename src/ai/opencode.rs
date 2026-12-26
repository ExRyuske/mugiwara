use crate::config::{home_dir, AiConfig};
use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

pub fn find_opencode_bin(configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() && p.is_file() {
            return Some(p);
        }
        if let Some(found) = which_in_path(trimmed) {
            return Some(found);
        }
    }
    if let Some(found) = which_in_path("opencode") {
        return Some(found);
    }
    let home = home_dir();
    [
        home.join(".opencode/bin/opencode"),
        home.join(".local/bin/opencode"),
    ]
    .into_iter()
    .find(|cand| cand.is_file())
}

fn which_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(bin);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn opencode_version(configured: &str) -> Option<String> {
    let bin = find_opencode_bin(configured)?;
    let out = Command::new(bin).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

pub fn session_id_path() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("strawhat").join("opencode_session_id")
}

pub fn load_session_id_from(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub fn save_session_id_to(path: &Path, session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, format!("{trimmed}\n")).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

pub fn clear_session_id_at(path: &Path) {
    let _ = fs::remove_file(path);
}

pub fn load_session_id() -> Option<String> {
    load_session_id_from(&session_id_path())
}

pub fn save_session_id(session_id: &str) {
    save_session_id_to(&session_id_path(), session_id);
}

pub fn clear_session_id() {
    clear_session_id_at(&session_id_path());
}

pub fn opencode_config_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("opencode").join("opencode.json")
}

/// Ensures `"strawhat"` local stdio MCP server is registered inside OpenCode's
/// `opencode.json` (`mcp.servers.strawhat`), preserving any existing user config.
pub fn merge_mcp_into_config_json(existing_raw: Option<&str>, exe_path: &Path) -> String {
    let mut root: Value = existing_raw
        .and_then(|s| serde_json::from_str(s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let obj = root.as_object_mut().expect("object");
    let mcp = obj.entry("mcp").or_insert_with(|| json!({}));
    if !mcp.is_object() {
        *mcp = json!({});
    }
    let servers = mcp
        .as_object_mut()
        .expect("mcp object")
        .entry("servers")
        .or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    servers.as_object_mut().expect("servers object").insert(
        "strawhat".to_string(),
        json!({
            "type": "local",
            "command": [exe_path.to_string_lossy(), "mcp"]
        }),
    );
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

pub fn ensure_mcp_registered(exe_path: &Path) -> Result<bool, String> {
    let cfg_path = opencode_config_path();
    let existing = fs::read_to_string(&cfg_path).ok();
    let desired = merge_mcp_into_config_json(existing.as_deref(), exe_path);
    if existing.as_deref() == Some(desired.as_str()) {
        return Ok(false);
    }
    if let Some(parent) = cfg_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create opencode config dir: {e}"))?;
    }
    let tmp = cfg_path.with_extension("json.tmp");
    fs::write(&tmp, &desired).map_err(|e| format!("write opencode.json: {e}"))?;
    fs::rename(&tmp, &cfg_path).map_err(|e| format!("rename opencode.json: {e}"))?;
    Ok(true)
}

/// Only pass `--model` when the user configured a full `provider/model` slug
/// so legacy bare model names from older `strawhat` configs fall back cleanly
/// to OpenCode's own configured default model.
pub fn valid_opencode_model_arg(model: &str) -> Option<&str> {
    let trimmed = model.trim();
    if trimmed.contains('/') && !trimmed.contains(char::is_whitespace) {
        Some(trimmed)
    } else {
        None
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn encode_jpeg_scaled(pixmap: &Pixmap, max_w: u32, quality: u8) -> Result<Vec<u8>, String> {
    let sw = pixmap.width().max(1);
    let sh = pixmap.height().max(1);
    let target = if sw > max_w && max_w >= 320 {
        let scale = max_w as f32 / sw as f32;
        let dw = max_w;
        let dh = ((sh as f32) * scale).round().max(1.0) as u32;
        let mut dst = Pixmap::new(dw, dh).ok_or("failed to allocate scaled screenshot")?;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        dst.draw_pixmap(
            0,
            0,
            pixmap.as_ref(),
            &paint,
            Transform::from_scale(scale, scale),
            None,
        );
        dst
    } else {
        pixmap.clone()
    };

    let mut rgb = Vec::with_capacity((target.width() * target.height() * 3) as usize);
    for px in target.data().as_chunks::<4>().0 {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality.clamp(35, 95));
    enc.encode(
        &rgb,
        target.width(),
        target.height(),
        ExtendedColorType::Rgb8,
    )
    .map_err(|e| format!("jpeg encode failed: {e}"))?;
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenCodeStreamEvent {
    Session(String),
    Text(String),
    ToolUse(String),
    Error(String),
}

/// Parses one JSONL line emitted by `opencode run --format json` (OpenCode v2).
pub fn parse_opencode_json_line(line: &str) -> Vec<OpenCodeStreamEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(sid) = v
        .get("sessionID")
        .or_else(|| v.get("part").and_then(|p| p.get("sessionID")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.push(OpenCodeStreamEvent::Session(sid.to_string()));
    }
    match v.get("type").and_then(Value::as_str).unwrap_or("") {
        "text" => {
            if let Some(txt) = v
                .get("part")
                .and_then(|p| p.get("text"))
                .or_else(|| v.get("text"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                out.push(OpenCodeStreamEvent::Text(txt.trim().to_string()));
            }
        }
        "tool_use" => {
            if let Some(tool) = v
                .get("part")
                .and_then(|p| p.get("tool"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                out.push(OpenCodeStreamEvent::ToolUse(tool.to_string()));
            }
        }
        "error" => {
            let msg = v
                .get("error")
                .and_then(|e| e.get("data"))
                .and_then(|d| d.get("message"))
                .or_else(|| v.get("error").and_then(|e| e.get("message")))
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("OpenCode error");
            out.push(OpenCodeStreamEvent::Error(msg.to_string()));
        }
        _ => {}
    }
    out
}

pub fn build_prompt_with_hint(user_prompt: &str, cfg: &AiConfig, has_screenshot: bool) -> String {
    let mut parts = Vec::new();
    let custom = cfg.system_prompt.trim();
    if !custom.is_empty() {
        parts.push(custom.to_string());
    }
    if cfg.computer_use_enabled {
        let sc = if has_screenshot {
            "A current desktop screenshot is attached. "
        } else {
            ""
        };
        parts.push(format!(
            "[strawhat desktop overlay: {sc}You have MCP tools from server `strawhat` to inspect/control this Hyprland desktop and draw visual annotations on screen (`take_screenshot`, `draw_annotations`, `clear_annotations`, `mouse_move`, `mouse_click`, `mouse_double_click`, `mouse_drag`, `mouse_scroll`, `type_text`, `key_press`, `list_windows`, `focus_window`, `launch_app`). Keep replies concise for a compact floating bar.]"
        ));
    }
    parts.push(user_prompt.trim().to_string());
    parts.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
pub fn run_opencode_prompt(
    cfg: &AiConfig,
    user_prompt: &str,
    session_id: Option<&str>,
    screenshot_jpg: Option<&[u8]>,
    cancel: &Arc<AtomicBool>,
    active_pid: &Arc<AtomicU32>,
    mut on_session: impl FnMut(String),
    mut on_status: impl FnMut(String),
    mut on_text: impl FnMut(String),
) -> Result<String, String> {
    let Some(bin) = find_opencode_bin(&cfg.opencode_bin) else {
        return Err(crate::i18n::tr(
            "OpenCode не найден. Установите: pacman -S opencode (или https://opencode.ai)",
            "OpenCode not found. Install: pacman -S opencode (or https://opencode.ai)",
        )
        .to_string());
    };

    if cfg.computer_use_enabled {
        if let Ok(exe) = env::current_exe() {
            match ensure_mcp_registered(&exe) {
                Ok(true) => {
                    let _ = Command::new(&bin)
                        .arg("reload")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                Ok(false) => {}
                Err(e) => eprintln!("strawhat: failed to register MCP in opencode.json: {e}"),
            }
        }
    }

    let tmp_dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    let shot_path = screenshot_jpg.and_then(|bytes| {
        let p = tmp_dir.join(format!("strawhat-opencode-shot-{}.jpg", std::process::id()));
        fs::write(&p, bytes).ok().map(|()| p)
    });

    let mut cmd = Command::new(&bin);
    cmd.args(["run", "--format", "json"]);
    if cfg.computer_use_enabled {
        cmd.arg("--auto");
    }
    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        cmd.args(["--session", sid.trim()]);
    }
    if let Some(model) = valid_opencode_model_arg(&cfg.model) {
        cmd.args(["--model", model]);
    }
    if !cfg.agent.trim().is_empty() {
        cmd.args(["--agent", cfg.agent.trim()]);
    }
    if let Some(p) = &shot_path {
        cmd.arg("--file").arg(p);
    }
    let full_prompt = build_prompt_with_hint(user_prompt, cfg, shot_path.is_some());
    cmd.arg(full_prompt)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        if let Some(p) = &shot_path {
            let _ = fs::remove_file(p);
        }
        format!("failed to start opencode: {e}")
    })?;
    active_pid.store(child.id(), Ordering::Relaxed);

    let mut final_text = String::new();
    let mut last_error: Option<String> = None;
    let mut used_tools: Vec<String> = Vec::new();
    let mut saw_session: Option<String> = None;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(line) = line else {
                break;
            };
            for ev in parse_opencode_json_line(&line) {
                match ev {
                    OpenCodeStreamEvent::Session(sid) => {
                        if saw_session.as_deref() != Some(sid.as_str()) {
                            saw_session = Some(sid.clone());
                            on_session(sid);
                        }
                    }
                    OpenCodeStreamEvent::ToolUse(name) => {
                        used_tools.push(name.clone());
                        on_status(format!("{}: {name}", crate::i18n::tr("Инструмент", "Tool")));
                    }
                    OpenCodeStreamEvent::Text(t) => {
                        final_text = t.clone();
                        on_text(t);
                    }
                    OpenCodeStreamEvent::Error(e) => {
                        last_error = Some(e);
                    }
                }
            }
        }
    }

    let out = child.wait_with_output();
    active_pid.store(0, Ordering::Relaxed);
    if let Some(p) = &shot_path {
        let _ = fs::remove_file(p);
    }

    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }
    let out = out.map_err(|e| format!("opencode wait failed: {e}"))?;
    if let Some(err) = last_error {
        return Err(err);
    }
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("opencode exited with {}", out.status)
        } else {
            stderr
        });
    }
    if final_text.trim().is_empty() && !used_tools.is_empty() {
        Ok(format!(
            "{} [{}]",
            crate::i18n::tr("Выполнено", "Done"),
            used_tools.join(", ")
        ))
    } else {
        Ok(final_text.trim().to_string())
    }
}

pub fn list_opencode_models(cfg: &AiConfig) -> Result<Vec<String>, String> {
    let bin = find_opencode_bin(&cfg.opencode_bin).ok_or("opencode binary not found")?;
    let out = Command::new(bin)
        .arg("models")
        .output()
        .map_err(|e| format!("failed to run opencode models: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

pub fn launch_opencode_tui(cfg: &AiConfig) -> Result<(), String> {
    let bin = find_opencode_bin(&cfg.opencode_bin)
        .ok_or("opencode binary not found (install: pacman -S opencode)")?;
    if cfg.computer_use_enabled {
        if let Ok(exe) = env::current_exe() {
            if matches!(ensure_mcp_registered(&exe), Ok(true)) {
                let _ = Command::new(&bin)
                    .arg("reload")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
    let term_env = env::var("TERMINAL").unwrap_or_default();
    let mut candidates: Vec<&str> = Vec::new();
    if !term_env.trim().is_empty() {
        candidates.push(term_env.trim());
    }
    candidates.extend([
        "alacritty",
        "kitty",
        "foot",
        "ghostty",
        "konsole",
        "wezterm",
    ]);
    for term in candidates {
        if which_in_path(term).is_some() {
            let mut cmd = Command::new(term);
            match term {
                "wezterm" => {
                    cmd.args(["start", "--"]).arg(&bin);
                }
                _ => {
                    cmd.arg("-e").arg(&bin);
                }
            }
            if cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    Err("no terminal emulator found to open OpenCode".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_opencode_jsonl_and_merges_mcp_config() {
        let step = r#"{"type":"step_start","sessionID":"ses_abc123","part":{"type":"step-start"}}"#;
        assert_eq!(
            parse_opencode_json_line(step),
            vec![OpenCodeStreamEvent::Session("ses_abc123".to_string())]
        );

        let text =
            r#"{"type":"text","sessionID":"ses_abc123","part":{"type":"text","text":"PONG"}}"#;
        assert_eq!(
            parse_opencode_json_line(text),
            vec![
                OpenCodeStreamEvent::Session("ses_abc123".to_string()),
                OpenCodeStreamEvent::Text("PONG".to_string())
            ]
        );

        let tool = r#"{"type":"tool_use","sessionID":"ses_abc123","part":{"tool":"strawhat_mouse_click"}}"#;
        assert_eq!(
            parse_opencode_json_line(tool),
            vec![
                OpenCodeStreamEvent::Session("ses_abc123".to_string()),
                OpenCodeStreamEvent::ToolUse("strawhat_mouse_click".to_string())
            ]
        );

        let err = r#"{"type":"error","error":{"data":{"message":"rate limited"}}}"#;
        assert_eq!(
            parse_opencode_json_line(err),
            vec![OpenCodeStreamEvent::Error("rate limited".to_string())]
        );

        assert_eq!(
            valid_opencode_model_arg("opencode/deepseek-v4.1-flash-free"),
            Some("opencode/deepseek-v4.1-flash-free")
        );
        assert_eq!(valid_opencode_model_arg("deepseek-v4.1-flash-1214"), None);

        let merged = merge_mcp_into_config_json(
            Some(
                r#"{"theme":"dark","mcp":{"servers":{"other":{"type":"local","command":["x"]}}}}"#,
            ),
            Path::new("/home/u/.local/bin/strawhat"),
        );
        let v: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcp"]["servers"]["other"]["command"][0], "x");
        assert_eq!(v["mcp"]["servers"]["strawhat"]["type"], "local");
        assert_eq!(
            v["mcp"]["servers"]["strawhat"]["command"],
            json!(["/home/u/.local/bin/strawhat", "mcp"])
        );

        let tmp = env::temp_dir().join(format!("strawhat-oc-sid-{}", std::process::id()));
        save_session_id_to(&tmp, "ses_test_99");
        assert_eq!(load_session_id_from(&tmp).as_deref(), Some("ses_test_99"));
        clear_session_id_at(&tmp);
        assert_eq!(load_session_id_from(&tmp), None);
    }
}
