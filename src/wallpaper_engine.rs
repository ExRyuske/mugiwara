use crate::config::home_dir;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpePropertyKind {
    Slider,
    Bool,
    Color,
    Combo,
    Text,
}

#[derive(Debug, Clone)]
pub struct WpeProperty {
    pub key: String,
    pub label: String,
    pub kind: WpePropertyKind,
    pub value: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpeItemSource {
    Workshop,
    Custom,
    Builtin,
}

#[derive(Debug, Clone)]
pub struct WpeItem {
    pub id: String,
    pub dir: PathBuf,
    pub title: String,
    pub kind: String,
    pub source: WpeItemSource,
    pub preview_path: Option<PathBuf>,
    pub file_path: Option<PathBuf>,
    pub properties: Vec<WpeProperty>,
}

#[derive(Debug, Clone, Default)]
pub struct SteamWpeState {
    pub has_wallpaperconfig: bool,
    pub selected_bg: Option<String>,
    pub monitors: BTreeMap<String, String>,
    pub fps: Option<u32>,
    pub volume: Option<u32>,
    pub silent: Option<bool>,
    pub pause_on_fullscreen: Option<bool>,
    pub scaling: Option<String>,
    pub properties: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize)]
struct ProjectJson {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    general: Option<Value>,
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
        .unwrap_or(false)
}

pub fn is_supported_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "mp4" | "webm" | "mkv" | "mov" | "avi"
            )
        })
        .unwrap_or(false)
}

pub fn install_engine() -> Result<(), String> {
    if is_installed() {
        println!("linux-wallpaperengine is already installed.");
        return Ok(());
    }
    for aur in ["paru", "yay"] {
        if find_in_path(aur).is_some() {
            println!("Installing linux-wallpaperengine via {aur}...");
            let status = Command::new(aur)
                .args(["-S", "--needed", "linux-wallpaperengine-git"])
                .status()
                .map_err(|e| format!("{aur} failed: {e}"))?;
            if status.success() && is_installed() {
                println!("linux-wallpaperengine installed successfully.");
                return Ok(());
            }
            return Err(format!(
                "{aur} installation failed; you can also build https://github.com/Almamu/linux-wallpaperengine manually"
            ));
        }
    }
    for req in ["git", "cmake", "g++"] {
        if find_in_path(req).is_none() {
            return Err(format!(
                "missing build dependency '{req}' (install git, cmake, g++, lz4, sdl2, glfw, mpv, glew, ffmpeg or install linux-wallpaperengine-git from AUR)"
            ));
        }
    }
    let tmp = env::temp_dir().join(format!("strawhat-lwe-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    println!(
        "Cloning Almamu/linux-wallpaperengine into {}...",
        tmp.display()
    );
    let st = Command::new("git")
        .args([
            "clone",
            "--depth",
            "1",
            "https://github.com/Almamu/linux-wallpaperengine.git",
        ])
        .arg(&tmp)
        .status()
        .map_err(|e| format!("git clone failed: {e}"))?;
    if !st.success() {
        let _ = fs::remove_dir_all(&tmp);
        return Err("failed to clone Almamu/linux-wallpaperengine".to_string());
    }
    let build_dir = tmp.join("build");
    let _ = fs::create_dir_all(&build_dir);
    let prefix = home_dir().join(".local");
    let cfg_ok = Command::new("cmake")
        .args(["-B"])
        .arg(&build_dir)
        .args(["-S"])
        .arg(&tmp)
        .arg(format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()))
        .args(["-DCMAKE_BUILD_TYPE=Release"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !cfg_ok {
        let _ = fs::remove_dir_all(&tmp);
        return Err(
            "cmake configure failed (check system deps: lz4, sdl2, glfw, mpv, glew, ffmpeg)"
                .to_string(),
        );
    }
    let bld_ok = Command::new("cmake")
        .args(["--build"])
        .arg(&build_dir)
        .args(["-j"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !bld_ok {
        let _ = fs::remove_dir_all(&tmp);
        return Err("cmake build failed for linux-wallpaperengine".to_string());
    }
    let inst_ok = Command::new("cmake")
        .args(["--install"])
        .arg(&build_dir)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_dir_all(&tmp);
    if !inst_ok {
        return Err("cmake install failed for linux-wallpaperengine".to_string());
    }
    println!("Installed linux-wallpaperengine under {}", prefix.display());
    Ok(())
}

pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in content.lines() {
        let mut parts = Vec::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '"' {
                let mut tok = String::new();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        if let Some(esc) = chars.next() {
                            tok.push(esc);
                        }
                    } else if ch == '"' {
                        break;
                    } else {
                        tok.push(ch);
                    }
                }
                parts.push(tok);
            }
        }
        if parts.len() >= 2 && parts[0].eq_ignore_ascii_case("path") && !parts[1].is_empty() {
            out.push(PathBuf::from(&parts[1]));
        }
    }
    out
}

fn steam_libraries() -> Vec<PathBuf> {
    let home = home_dir();
    let steam_roots = [
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".steam/root"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ];
    let mut libs: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    for root in steam_roots {
        if root.is_dir() {
            let key = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if seen.insert(key) {
                libs.push(root.clone());
            }
            let vdf = root.join("steamapps/libraryfolders.vdf");
            if let Ok(content) = fs::read_to_string(vdf) {
                for lib in parse_library_folders_vdf(&content) {
                    if lib.is_dir() {
                        let k = fs::canonicalize(&lib).unwrap_or_else(|_| lib.clone());
                        if seen.insert(k) {
                            libs.push(lib);
                        }
                    }
                }
            }
        }
    }
    libs
}

pub fn workshop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for lib in steam_libraries() {
        let ws = lib.join("steamapps/workshop/content/431960");
        if ws.is_dir() {
            let key = fs::canonicalize(&ws).unwrap_or_else(|_| ws.clone());
            if seen.insert(key) {
                dirs.push(ws);
            }
        }
    }
    dirs
}

pub fn find_steam_wpe_install_dir() -> Option<PathBuf> {
    for lib in steam_libraries() {
        let cand = lib.join("steamapps/common/wallpaper_engine");
        if cand.is_dir() {
            return Some(cand);
        }
    }
    None
}

pub fn find_steam_wpe_assets_dir() -> Option<PathBuf> {
    let assets = find_steam_wpe_install_dir()?.join("assets");
    assets.is_dir().then_some(assets)
}

pub fn detect_wayland_display() -> Option<String> {
    if let Ok(val) = env::var("WAYLAND_DISPLAY") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let mut cands: Vec<String> = fs::read_dir(runtime)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if name.starts_with("wayland-") && !name.ends_with(".lock") {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    cands.sort();
    cands.into_iter().next()
}

pub fn detect_x11_display() -> Option<String> {
    if let Ok(val) = env::var("DISPLAY") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let mut nums: Vec<u32> = fs::read_dir("/tmp/.X11-unix")
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let rest = name.strip_prefix('X')?;
            rest.parse::<u32>().ok()
        })
        .collect();
    nums.sort();
    nums.into_iter().next().map(|n| format!(":{n}"))
}

pub fn lwe_log_path() -> PathBuf {
    if let Some(rt) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(rt).join("strawhat-lwe.log");
    }
    PathBuf::from("/tmp/strawhat-lwe.log")
}

pub fn steam_wpe_config_path() -> Option<PathBuf> {
    let cfg = find_steam_wpe_install_dir()?.join("config.json");
    cfg.is_file().then_some(cfg)
}

pub fn launch_steam_wpe_ui() -> Result<(), String> {
    let mut cmd = Command::new("steam");
    cmd.arg("steam://rungameid/431960")
        .env("XDG_SESSION_TYPE", "wayland")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(wd) = detect_wayland_display() {
        cmd.env("WAYLAND_DISPLAY", wd);
    }
    if let Some(disp) = detect_x11_display() {
        cmd.env("DISPLAY", disp);
    }
    unsafe {
        cmd.pre_exec(|| {
            let _ = rustix::process::setsid();
            Ok(())
        });
    }
    cmd.spawn()
        .map_err(|e| format!("failed to launch Steam Wallpaper Engine UI: {e}"))?;
    Ok(())
}

fn value_to_compact_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_color_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix('#') {
        let bytes = hex.as_bytes();
        if !bytes.iter().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match bytes.len() {
            3 | 4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some((r, g, b))
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some((r, g, b))
            }
            _ => None,
        };
    }
    let parts: Vec<f64> = t
        .split_whitespace()
        .filter_map(|p| p.parse::<f64>().ok())
        .collect();
    if parts.len() >= 3 {
        let to_u8 = |v: f64| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };
        return Some((to_u8(parts[0]), to_u8(parts[1]), to_u8(parts[2])));
    }
    None
}

pub fn format_color_float(r: u8, g: u8, b: u8) -> String {
    format!(
        "{:.4} {:.4} {:.4}",
        r as f64 / 255.0,
        g as f64 / 255.0,
        b as f64 / 255.0
    )
}

pub fn parse_project_properties(general: Option<&Value>) -> Vec<WpeProperty> {
    let Some(props) = general
        .and_then(|g| g.get("properties"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out: Vec<(i64, WpeProperty)> = Vec::new();
    for (key, raw) in props {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let kind_str = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("text")
            .to_ascii_lowercase();
        if key.trim().is_empty()
            || matches!(
                kind_str.as_str(),
                "group" | "image" | "scenetexture" | "file" | "directory"
            )
        {
            continue;
        }
        let kind = match kind_str.as_str() {
            "slider" => WpePropertyKind::Slider,
            "bool" | "boolean" => WpePropertyKind::Bool,
            "color" => WpePropertyKind::Color,
            "combo" | "combobox" => WpePropertyKind::Combo,
            _ => WpePropertyKind::Text,
        };
        if kind == WpePropertyKind::Text && !obj.contains_key("value") {
            continue;
        }
        let raw_label = obj
            .get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(key);
        let label = if raw_label.trim() == "ui_browse_properties_scheme_color" {
            "Scheme Color".to_string()
        } else {
            let cleaned = strip_html_tags(raw_label);
            if cleaned.is_empty() {
                key.clone()
            } else {
                cleaned
            }
        };
        let value = obj
            .get("value")
            .map(value_to_compact_string)
            .unwrap_or_default();
        let min = obj.get("min").and_then(Value::as_f64);
        let max = obj.get("max").and_then(Value::as_f64);
        let step = obj.get("step").and_then(Value::as_f64);
        let options = obj
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|it| {
                        let o = it.as_object()?;
                        let val = o.get("value").map(value_to_compact_string)?;
                        let lbl_raw = o.get("label").and_then(Value::as_str).unwrap_or(&val);
                        let lbl = strip_html_tags(lbl_raw);
                        Some((if lbl.is_empty() { val.clone() } else { lbl }, val))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let order = obj.get("order").and_then(Value::as_i64).unwrap_or(i64::MAX);
        out.push((
            order,
            WpeProperty {
                key: key.clone(),
                label,
                kind,
                value,
                min,
                max,
                step,
                options,
            },
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.key.cmp(&b.1.key)));
    out.into_iter().map(|(_, p)| p).collect()
}

/// Translates Windows/Proton paths from Wallpaper Engine `config.json` into Linux paths or IDs.
pub fn map_proton_path_to_linux(raw: &str, install_dir: &Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Some(trimmed.to_string());
    }
    let norm = trimmed.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();

    // Extract workshop content ID directly (works across any drive letter or library)
    if let Some(pos) = lower.find("steamapps/workshop/content/431960/") {
        let rest = &norm[pos + "steamapps/workshop/content/431960/".len()..];
        if let Some(id) = rest.split('/').next().filter(|s| !s.is_empty()) {
            return Some(id.to_string());
        }
    }

    // Z:\home\user\... -> /home/user/...
    if norm.len() >= 3 && norm.as_bytes()[1] == b':' && norm.as_bytes()[2] == b'/' {
        let drive = norm.as_bytes()[0].to_ascii_lowercase();
        let after = &norm[2..];
        if drive == b'z' {
            let p = PathBuf::from(after);
            if p.is_dir() {
                return Some(p.to_string_lossy().to_string());
            }
            if let Some(parent) = p.parent() {
                if parent.join("project.json").is_file() {
                    return Some(parent.to_string_lossy().to_string());
                }
            }
            return Some(after.to_string());
        }
        // C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\projects\...
        if let Some(idx) = lower.find("wallpaper_engine/") {
            let rel = &norm[idx + "wallpaper_engine/".len()..];
            let mapped = install_dir.join(rel);
            if mapped.is_dir() {
                return Some(mapped.to_string_lossy().to_string());
            }
            if let Some(parent) = mapped.parent() {
                if parent.join("project.json").is_file() {
                    return Some(parent.to_string_lossy().to_string());
                }
            }
        }
    }

    let p_norm = PathBuf::from(&norm);
    if p_norm.is_dir() {
        return Some(norm);
    }
    if let Some(parent) = p_norm.parent() {
        if parent.join("project.json").is_file() {
            return Some(parent.to_string_lossy().to_string());
        }
    }
    Some(norm)
}

fn is_win_device_path(key: &str) -> bool {
    key.starts_with("//?/")
        || key.starts_with(r"\\?\")
        || key.starts_with(r"\\.\")
        || key.starts_with("//./")
}

fn parse_monitor_index(key: &str) -> Option<i64> {
    let lower = key.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("monitor")?;
    if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
        rest.parse::<i64>().ok()
    } else {
        None
    }
}

fn is_monitor_key(key: &str) -> bool {
    is_win_device_path(key) || parse_monitor_index(key).is_some()
}

fn is_internal_we_prop_key(k: &str) -> bool {
    matches!(
        k.trim().to_ascii_lowercase().as_str(),
        "alignment"
            | "rate"
            | "playbackrate"
            | "volume"
            | "mute"
            | "audiomute"
            | "audiooutput"
            | "brightness"
            | "contrast"
            | "saturation"
            | "hue"
            | "position"
            | "videohardwareacceleration"
            | "videoloopmode"
            | "mirror"
            | "fps"
            | "showcoloroptions"
            | "properties"
            | "userproperties"
    )
}

fn extract_selected_entry_path(entry: &Value) -> Option<&str> {
    if let Some(s) = entry
        .get("file")
        .and_then(Value::as_str)
        .or_else(|| entry.as_str())
    {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t);
        }
    }
    if let Some(items) = entry
        .get("playlist")
        .and_then(|p| p.get("items"))
        .and_then(Value::as_array)
    {
        for it in items {
            if let Some(s) = it.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(s);
            }
        }
    }
    None
}

fn selectedwallpapers_has_entry(wc: Option<&Value>) -> bool {
    wc.and_then(|w| w.get("selectedwallpapers"))
        .and_then(Value::as_object)
        .map(|sel| {
            sel.values()
                .any(|v| extract_selected_entry_path(v).is_some())
        })
        .unwrap_or(false)
}

fn profile_has_selected_wallpapers(obj: &serde_json::Map<String, Value>) -> bool {
    selectedwallpapers_has_entry(obj.get("wallpaperconfig"))
        || selectedwallpapers_has_entry(obj.get("wallpaperconfigvdesktop"))
}

fn normalize_wpe_volume(vol_raw: f64) -> u32 {
    if vol_raw > 0.0 && vol_raw <= 1.0 {
        (vol_raw * 100.0).round() as u32
    } else {
        vol_raw.round().clamp(0.0, 100.0) as u32
    }
}

fn collect_wpe_props(
    props_obj: &serde_json::Map<String, Value>,
    bg_id: &str,
    state: &mut SteamWpeState,
) {
    let is_selected = state.selected_bg.as_deref() == Some(bg_id);
    let mut to_insert: Vec<(String, String)> = Vec::new();
    for (k, v) in props_obj {
        if k == "properties" || k == "userproperties" {
            if let Some(sub) = v.as_object() {
                collect_wpe_props(sub, bg_id, state);
            }
            continue;
        }
        if is_monitor_key(k) {
            if let Some(sub) = v.as_object() {
                collect_wpe_props(sub, bg_id, state);
            }
            continue;
        }
        if is_internal_we_prop_key(k) {
            if is_selected {
                match k.trim().to_ascii_lowercase().as_str() {
                    "alignment" if state.scaling.is_none() => {
                        if let Some(s) = v.as_str() {
                            state.scaling = Some(normalize_wpe_scaling(s).to_string());
                        }
                    }
                    "mute" | "audiomute" if state.silent.is_none() => {
                        if let Some(b) = v.as_bool() {
                            state.silent = Some(b);
                        }
                    }
                    "volume" if state.volume.is_none() => {
                        if let Some(num) = v.as_f64() {
                            let pct = normalize_wpe_volume(num);
                            state.volume = Some(pct);
                            if state.silent.is_none() {
                                state.silent = Some(pct == 0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        let s = value_to_compact_string(v);
        if !s.is_empty() {
            to_insert.push((k.clone(), s));
        }
    }
    if !to_insert.is_empty() {
        let entry = state.properties.entry(bg_id.to_string()).or_default();
        for (k, v) in to_insert {
            entry.insert(k, v);
        }
    }
}

fn parse_props_section(section: Option<&Value>, install_dir: &Path, state: &mut SteamWpeState) {
    let Some(map) = section.and_then(Value::as_object) else {
        return;
    };
    for (outer_key, outer_val) in map {
        let Some(outer_obj) = outer_val.as_object() else {
            continue;
        };
        if is_monitor_key(outer_key) {
            for (proj_path, proj_val) in outer_obj {
                if let Some(proj_obj) = proj_val.as_object() {
                    if let Some(bg_id) = map_proton_path_to_linux(proj_path, install_dir) {
                        collect_wpe_props(proj_obj, &bg_id, state);
                    }
                }
            }
            continue;
        }
        if let Some(bg_id) = map_proton_path_to_linux(outer_key, install_dir) {
            collect_wpe_props(outer_obj, &bg_id, state);
        }
    }
}

pub fn parse_steam_wpe_config(config_path: &Path, install_dir: &Path) -> Option<SteamWpeState> {
    let raw = fs::read_to_string(config_path).ok()?;
    parse_steam_wpe_config_str(&raw, install_dir)
}

pub fn parse_steam_wpe_config_str(raw: &str, install_dir: &Path) -> Option<SteamWpeState> {
    let root: Value = serde_json::from_str(raw).ok()?;
    let obj = root.as_object()?;
    let candidates: Vec<(&str, &serde_json::Map<String, Value>)> = obj
        .iter()
        .filter_map(|(k, v)| {
            if k.starts_with('?') {
                return None;
            }
            let o = v.as_object()?;
            if o.contains_key("general")
                || o.contains_key("wallpaperconfig")
                || o.contains_key("wproperties")
                || o.contains_key("version")
            {
                Some((k.as_str(), o))
            } else {
                None
            }
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let profile = candidates
        .iter()
        .find(|(k, o)| *k == "steamuser" && profile_has_selected_wallpapers(o))
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, o)| profile_has_selected_wallpapers(o))
        })
        .or_else(|| candidates.iter().find(|(k, _)| *k == "steamuser"))
        .or_else(|| candidates.first())?
        .1;

    let mut state = SteamWpeState::default();
    let mut mon_locations: HashMap<String, (i64, i64)> = HashMap::new();
    let general = profile.get("general").and_then(Value::as_object);
    let mut vdesktop_enabled = false;

    if let Some(general) = general {
        if let Some(user) = general.get("user").and_then(Value::as_object) {
            if let Some(fps) = user.get("fps").and_then(Value::as_u64) {
                state.fps = Some((fps as u32).clamp(1, 120));
            }
            if let Some(vol_raw) = user
                .get("volume")
                .or_else(|| user.get("mastervolume"))
                .and_then(Value::as_f64)
            {
                let pct = normalize_wpe_volume(vol_raw);
                state.volume = Some(pct);
                if state.silent.is_none() {
                    state.silent = Some(pct == 0);
                }
            }
            if let Some(mute) = user
                .get("audiomute")
                .or_else(|| user.get("mute"))
                .and_then(Value::as_bool)
            {
                state.silent = Some(mute);
            }
            if user.get("audiooutput").and_then(Value::as_bool) == Some(false) {
                state.silent = Some(true);
            }
            if let Some(pb) = user.get("playbackfullscreen").and_then(Value::as_str) {
                match pb.trim().to_ascii_lowercase().as_str() {
                    "run" | "keep" | "keep_running" | "keeprunning" => {
                        state.pause_on_fullscreen = Some(false);
                    }
                    "pause" | "stop" | "mute" => {
                        state.pause_on_fullscreen = Some(true);
                    }
                    _ => {}
                }
            }
            if let Some(sc) = user
                .get("scaling")
                .or_else(|| user.get("alignment"))
                .and_then(Value::as_str)
            {
                state.scaling = Some(normalize_wpe_scaling(sc).to_string());
            }
            vdesktop_enabled = user
                .get("vdesktopenabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(mmap) = user.get("monitormap").and_then(Value::as_object) {
                for (mk, mv) in mmap {
                    let loc = mv
                        .get("location")
                        .and_then(Value::as_i64)
                        .unwrap_or(i64::MAX);
                    let ts = mv.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
                    mon_locations.insert(mk.to_ascii_lowercase(), (loc, ts));
                }
            }
        }
    }

    // Wallpaper Engine v2.x (version 6) stores `wallpaperconfig` directly under the profile.
    let primary_wc = profile.get("wallpaperconfig");
    let vdesktop_wc = profile.get("wallpaperconfigvdesktop");
    if primary_wc.is_some() || vdesktop_wc.is_some() {
        state.has_wallpaperconfig = true;
    }
    let chosen_wc = primary_wc
        .filter(|&w| selectedwallpapers_has_entry(Some(w)))
        .or_else(|| {
            if vdesktop_enabled || vdesktop_wc.is_some() {
                vdesktop_wc.filter(|&w| selectedwallpapers_has_entry(Some(w)))
            } else {
                None
            }
        });

    if let Some(sel) = chosen_wc
        .and_then(|w| w.get("selectedwallpapers"))
        .and_then(Value::as_object)
    {
        let mut entries: Vec<((i64, i64, &str), &str, &Value)> = sel
            .iter()
            .map(|(mk, mv)| {
                let (loc, ts) = if let Some(idx) = parse_monitor_index(mk) {
                    (idx, 0)
                } else if let Some(&(l, t)) = mon_locations.get(&mk.to_ascii_lowercase()) {
                    (l, t)
                } else {
                    (i64::MAX, 0)
                };
                ((loc, -ts, mk.as_str()), mk.as_str(), mv)
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        for (seq_idx, ((loc, _, _), mon_key, entry)) in entries.into_iter().enumerate() {
            if state.scaling.is_none() {
                if let Some(align) = entry.get("alignment").and_then(Value::as_str) {
                    state.scaling = Some(normalize_wpe_scaling(align).to_string());
                }
            }
            if let Some(raw_path) = extract_selected_entry_path(entry) {
                if let Some(mapped) = map_proton_path_to_linux(raw_path, install_dir) {
                    let norm_key = if is_win_device_path(mon_key) {
                        if loc != i64::MAX && loc >= 0 {
                            format!("Monitor{loc}")
                        } else {
                            format!("Monitor{seq_idx}")
                        }
                    } else {
                        mon_key.to_string()
                    };
                    if state.selected_bg.is_none() {
                        state.selected_bg = Some(mapped.clone());
                    }
                    state.monitors.insert(norm_key, mapped);
                }
            }
        }
    }

    parse_props_section(profile.get("wproperties"), install_dir, &mut state);
    state.properties.retain(|_, m| !m.is_empty());

    Some(state)
}

pub fn custom_wallpapers_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("strawhat").join("wallpapers");
    }
    home_dir().join(".local/share/strawhat/wallpapers")
}

pub fn workshop_dirs_mtime_sig() -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        for b in v.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    let mut dirs = workshop_dirs();
    dirs.push(custom_wallpapers_dir());
    for d in dirs {
        if let Ok(meta) = fs::metadata(&d) {
            let ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|dur| dur.as_nanos() as u64)
                .unwrap_or(0);
            mix(ns);
        }
        let count = fs::read_dir(&d)
            .map(|rd| rd.flatten().count() as u64)
            .unwrap_or(0);
        mix(count);
    }
    hash
}

pub fn open_steam_workshop(item_id: Option<&str>) -> Result<(), String> {
    let clean_id = item_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    let (steam_uri, web_url) = match clean_id {
        Some(id) => (
            format!("steam://url/CommunityFilePage/{id}"),
            format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}"),
        ),
        None => (
            "steam://url/SteamWorkshopPage/431960".to_string(),
            "https://steamcommunity.com/app/431960/workshop/".to_string(),
        ),
    };
    let mut cmd = if find_in_path("steam").is_some() {
        let mut c = Command::new("steam");
        c.arg(&steam_uri);
        c
    } else if find_in_path("xdg-open").is_some() {
        let mut c = Command::new("xdg-open");
        c.arg(&web_url);
        c
    } else {
        return Err("neither 'steam' nor 'xdg-open' found in PATH".to_string());
    };
    cmd.env("XDG_SESSION_TYPE", "wayland")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(wd) = detect_wayland_display() {
        cmd.env("WAYLAND_DISPLAY", wd);
    }
    if let Some(disp) = detect_x11_display() {
        cmd.env("DISPLAY", disp);
    }
    unsafe {
        cmd.pre_exec(|| {
            let _ = rustix::process::setsid();
            Ok(())
        });
    }
    cmd.spawn()
        .map_err(|e| format!("failed to open Steam Workshop: {e}"))?;
    Ok(())
}

fn slugify_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, ' ' | '-' | '_') && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "custom_wallpaper".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("create dir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read dir {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        let meta = fs::metadata(&sp).map_err(|e| format!("stat {}: {e}", sp.display()))?;
        if meta.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else if meta.is_file() {
            fs::copy(&sp, &dp)
                .map_err(|e| format!("copy {} -> {}: {e}", sp.display(), dp.display()))?;
        }
    }
    Ok(())
}

fn unique_custom_target(base_root: &Path, stem: &str) -> PathBuf {
    let slug = slugify_name(stem);
    let mut cand = base_root.join(&slug);
    let mut idx = 2u32;
    while cand.exists() {
        cand = base_root.join(format!("{slug}_{idx}"));
        idx += 1;
    }
    cand
}

pub fn import_local_wallpaper(src: &Path) -> Result<WpeItem, String> {
    import_local_wallpaper_into(src, &custom_wallpapers_dir())
}

fn import_local_wallpaper_into(src: &Path, dest_root: &Path) -> Result<WpeItem, String> {
    if !src.exists() {
        return Err(format!("path does not exist: {}", src.display()));
    }
    fs::create_dir_all(dest_root)
        .map_err(|e| format!("failed to create {}: {e}", dest_root.display()))?;
    if src.is_dir() {
        if !src.join("project.json").is_file() {
            return Err("selected directory does not contain project.json".to_string());
        }
        let stem = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("custom_wallpaper");
        let dst = unique_custom_target(dest_root, stem);
        copy_dir_recursive(src, &dst)?;
        return parse_project_dir(&dst, WpeItemSource::Custom)
            .ok_or_else(|| "imported project.json is invalid".to_string());
    }
    if !(is_supported_image(src) || is_supported_video(src)) {
        return Err("unsupported file type (use mp4/webm/mkv/mov/avi/png/jpg/webp/gif or a folder with project.json)".to_string());
    }
    let stem = src
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("wallpaper");
    let fname = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid filename")?;
    let dst = unique_custom_target(dest_root, stem);
    fs::create_dir_all(&dst).map_err(|e| format!("failed to create {}: {e}", dst.display()))?;
    let dst_media = dst.join(fname);
    fs::copy(src, &dst_media).map_err(|e| format!("failed to copy media: {e}"))?;
    let is_vid = is_supported_video(src);
    let preview_name = if is_vid {
        if find_in_path("ffmpeg").is_some() {
            let pv = dst.join("preview.jpg");
            let ok = Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-ss",
                    "0.5",
                    "-i",
                    &dst_media.to_string_lossy(),
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=640:-2",
                    &pv.to_string_lossy(),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok && pv.is_file() {
                "preview.jpg".to_string()
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        fname.to_string()
    };
    let proj = serde_json::json!({
        "title": stem,
        "type": if is_vid { "video" } else { "image" },
        "file": fname,
        "preview": preview_name,
    });
    fs::write(
        dst.join("project.json"),
        serde_json::to_vec_pretty(&proj).map_err(|e| format!("json error: {e}"))?,
    )
    .map_err(|e| format!("failed to write project.json: {e}"))?;
    parse_project_dir(&dst, WpeItemSource::Custom)
        .ok_or_else(|| "failed to read imported wallpaper".to_string())
}

pub fn pick_local_wallpaper_dialog() -> Result<Option<PathBuf>, String> {
    let mut cmd = if find_in_path("zenity").is_some() {
        let mut c = Command::new("zenity");
        c.args([
            "--file-selection",
            "--title=Select wallpaper (video / image)",
            "--file-filter=Wallpapers | *.mp4 *.webm *.mkv *.mov *.avi *.png *.jpg *.jpeg *.webp *.gif",
            "--file-filter=All files | *",
        ]);
        c
    } else if find_in_path("kdialog").is_some() {
        let mut c = Command::new("kdialog");
        c.args([
            "--getopenfilename",
            &home_dir().to_string_lossy(),
            "*.mp4 *.webm *.mkv *.mov *.avi *.png *.jpg *.jpeg *.webp *.gif | Wallpapers",
        ]);
        c
    } else {
        return Err(
            "neither 'zenity' nor 'kdialog' found; use `strawhat wallpaper import <path>`"
                .to_string(),
        );
    };
    cmd.env("XDG_SESSION_TYPE", "wayland")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(wd) = detect_wayland_display() {
        cmd.env("WAYLAND_DISPLAY", wd);
    }
    if let Some(disp) = detect_x11_display() {
        cmd.env("DISPLAY", disp);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("file picker failed: {e}"))?;
    if !out.status.success() {
        return Ok(None);
    }
    let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if picked.is_empty() {
        Ok(None)
    } else {
        Ok(Some(PathBuf::from(picked)))
    }
}

fn cache_patched_dir_for(id: &str) -> PathBuf {
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    cache_base.join("strawhat").join("wpe_patched").join(id)
}

fn is_within_dir(child: &Path, root: &Path) -> bool {
    let Ok(c_child) = fs::canonicalize(child) else {
        return false;
    };
    let Ok(c_root) = fs::canonicalize(root) else {
        return false;
    };
    c_child.starts_with(&c_root) && c_child != c_root
}

/// Deletes a Workshop or Custom wallpaper from disk (with root safety check) and clears caches.
/// Returns `Ok(true)` if deleted from disk, or `Ok(false)` for Builtin items (caller hides them).
pub fn delete_wallpaper_item(item: &WpeItem) -> Result<bool, String> {
    let _ = fs::remove_file(hd_cache_path(&item.id));
    let _ = fs::remove_dir_all(cache_patched_dir_for(&item.id));
    if item.source == WpeItemSource::Builtin {
        return Ok(false);
    }
    let mut allowed_roots = workshop_dirs();
    allowed_roots.push(custom_wallpapers_dir());
    delete_wallpaper_item_checked(item, &allowed_roots)
}

fn delete_wallpaper_item_checked(
    item: &WpeItem,
    allowed_roots: &[PathBuf],
) -> Result<bool, String> {
    if item.source == WpeItemSource::Builtin {
        return Ok(false);
    }
    let safe = allowed_roots.iter().any(|r| is_within_dir(&item.dir, r));
    if !safe {
        return Err(format!(
            "refusing to delete wallpaper outside managed folders: {}",
            item.dir.display()
        ));
    }
    if item.dir.is_dir() {
        fs::remove_dir_all(&item.dir)
            .map_err(|e| format!("failed to remove {}: {e}", item.dir.display()))?;
    }
    Ok(true)
}

pub fn is_on_battery() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    for entry in entries.flatten() {
        let status_path = entry.path().join("status");
        if let Ok(raw) = fs::read_to_string(status_path) {
            if raw.trim().eq_ignore_ascii_case("discharging") {
                return true;
            }
        }
    }
    false
}

pub fn parse_project_dir(dir: &Path, source: WpeItemSource) -> Option<WpeItem> {
    let proj_path = dir.join("project.json");
    if !proj_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&proj_path).ok()?;
    let proj: ProjectJson = serde_json::from_str(&raw).ok()?;
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }
    let title = if proj.title.trim().is_empty() {
        id.clone()
    } else {
        proj.title.trim().to_string()
    };
    let kind = if proj.kind.trim().is_empty() {
        "scene".to_string()
    } else {
        proj.kind.trim().to_ascii_lowercase()
    };
    let mut preview_path = None;
    if !proj.preview.trim().is_empty() {
        let p = dir.join(proj.preview.trim());
        if p.is_file() {
            preview_path = Some(p);
        }
    }
    if preview_path.is_none() {
        for ext in ["jpg", "jpeg", "png", "webp", "gif"] {
            let cand = dir.join(format!("preview.{ext}"));
            if cand.is_file() {
                preview_path = Some(cand);
                break;
            }
        }
    }
    let file_path = if !proj.file.trim().is_empty() {
        let p = dir.join(proj.file.trim());
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    } else {
        None
    };
    let properties = parse_project_properties(proj.general.as_ref());
    Some(WpeItem {
        id,
        dir: dir.to_path_buf(),
        title,
        kind,
        source,
        preview_path,
        file_path,
        properties,
    })
}

pub fn discover_workshop_items() -> Vec<WpeItem> {
    let mut items = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut scan_roots: Vec<(PathBuf, WpeItemSource)> = Vec::new();
    let custom_dir = custom_wallpapers_dir();
    if custom_dir.is_dir() {
        scan_roots.push((custom_dir, WpeItemSource::Custom));
    }
    for ws in workshop_dirs() {
        scan_roots.push((ws, WpeItemSource::Workshop));
    }
    if let Some(install) = find_steam_wpe_install_dir() {
        for sub in ["projects/defaultprojects", "projects/myprojects"] {
            let p = install.join(sub);
            if p.is_dir() {
                scan_roots.push((p, WpeItemSource::Builtin));
            }
        }
    }
    for (root, source) in scan_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            if let Some(item) = parse_project_dir(&p, source) {
                if seen_ids.insert(item.id.clone()) {
                    items.push(item);
                }
            }
        }
    }
    items.sort_by_key(|it| it.title.to_ascii_lowercase());
    items
}

pub fn find_item(id_or_path: &str) -> Option<WpeItem> {
    let trimmed = id_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.is_dir() {
        let src = if is_within_dir(&direct, &custom_wallpapers_dir()) {
            WpeItemSource::Custom
        } else if workshop_dirs().iter().any(|w| is_within_dir(&direct, w)) {
            WpeItemSource::Workshop
        } else {
            WpeItemSource::Builtin
        };
        if let Some(item) = parse_project_dir(&direct, src) {
            return Some(item);
        }
    } else if direct.is_file() && (is_supported_image(&direct) || is_supported_video(&direct)) {
        let id = direct
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("wallpaper")
            .to_string();
        let kind = if is_supported_video(&direct) {
            "video".to_string()
        } else {
            "image".to_string()
        };
        return Some(WpeItem {
            id,
            dir: direct.parent().unwrap_or(Path::new(".")).to_path_buf(),
            title: direct
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Wallpaper")
                .to_string(),
            kind,
            source: WpeItemSource::Custom,
            preview_path: if is_supported_image(&direct) {
                Some(direct.clone())
            } else {
                None
            },
            file_path: Some(direct),
            properties: Vec::new(),
        });
    }
    let custom_cand = custom_wallpapers_dir().join(trimmed);
    if custom_cand.is_dir() {
        if let Some(item) = parse_project_dir(&custom_cand, WpeItemSource::Custom) {
            return Some(item);
        }
    }
    for ws_dir in workshop_dirs() {
        let cand = ws_dir.join(trimmed);
        if cand.is_dir() {
            if let Some(item) = parse_project_dir(&cand, WpeItemSource::Workshop) {
                return Some(item);
            }
        }
    }
    if let Some(install) = find_steam_wpe_install_dir() {
        for sub in ["projects/defaultprojects", "projects/myprojects"] {
            let cand = install.join(sub).join(trimmed);
            if cand.is_dir() {
                if let Some(item) = parse_project_dir(&cand, WpeItemSource::Builtin) {
                    return Some(item);
                }
            }
        }
    }
    None
}

pub fn parse_wpe_cmdline(args: &[String], preferred_monitor: Option<&str>) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let mut cur_screen: Option<String> = None;
    let mut first_bg: Option<String> = None;
    let mut matched_bg: Option<String> = None;
    let mut dir_val: Option<String> = None;
    let mut last_positional: Option<String> = None;

    let mut i = 1usize; // skip argv[0]
    while i < args.len() {
        let a = &args[i];
        if a == "--screen-root" {
            if let Some(v) = args.get(i + 1) {
                cur_screen = Some(v.clone());
                i += 2;
                continue;
            }
        } else if let Some(v) = a.strip_prefix("--screen-root=") {
            cur_screen = Some(v.to_string());
            i += 1;
            continue;
        } else if a == "--bg" || a == "-b" {
            if let Some(v) = args.get(i + 1) {
                if !v.is_empty() {
                    if first_bg.is_none() {
                        first_bg = Some(v.clone());
                    }
                    if let Some(pref) = preferred_monitor {
                        if cur_screen.as_deref() == Some(pref) {
                            matched_bg = Some(v.clone());
                        }
                    }
                }
                i += 2;
                continue;
            }
        } else if let Some(v) = a.strip_prefix("--bg=") {
            if !v.is_empty() {
                if first_bg.is_none() {
                    first_bg = Some(v.to_string());
                }
                if let Some(pref) = preferred_monitor {
                    if cur_screen.as_deref() == Some(pref) {
                        matched_bg = Some(v.to_string());
                    }
                }
            }
            i += 1;
            continue;
        } else if a == "--dir" {
            if let Some(v) = args.get(i + 1) {
                if !v.is_empty() {
                    dir_val = Some(v.clone());
                }
                i += 2;
                continue;
            }
        } else if let Some(v) = a.strip_prefix("--dir=") {
            if !v.is_empty() {
                dir_val = Some(v.to_string());
            }
            i += 1;
            continue;
        } else if matches!(
            a.as_str(),
            "--fps"
                | "--volume"
                | "--scaling"
                | "--clamping"
                | "--window"
                | "--assets-dir"
                | "--set-property"
                | "--dump-structure"
        ) {
            i += 2;
            continue;
        } else if !a.starts_with('-') && !a.is_empty() {
            last_positional = Some(a.clone());
        }
        i += 1;
    }

    matched_bg.or(first_bg).or(dir_val).or(last_positional)
}

pub fn detect_running_bg(preferred_monitor: Option<&str>) -> Option<String> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let cmd_path = entry.path().join("cmdline");
        let Ok(bytes) = fs::read(cmd_path) else {
            continue;
        };
        if bytes.is_empty() || is_lwe_subprocess_cmdline(&bytes) {
            continue;
        }
        let args: Vec<String> = bytes
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).to_string())
            .collect();
        let Some(argv0) = args.first() else {
            continue;
        };
        let exe_name = Path::new(argv0)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(argv0);
        if exe_name == "linux-wallpaperengine" {
            if let Some(bg) = parse_wpe_cmdline(&args, preferred_monitor) {
                return Some(bg);
            }
        }
    }
    None
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(bin);
        if let Ok(meta) = fs::metadata(&cand) {
            if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
                return Some(cand);
            }
        }
    }
    None
}

pub fn is_installed() -> bool {
    find_in_path("linux-wallpaperengine").is_some()
}

pub fn find_lwe_libcef_path() -> Option<PathBuf> {
    if let Some(bin) = find_in_path("linux-wallpaperengine") {
        let canon = fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone());
        if let Some(parent) = canon.parent() {
            let cand = parent.join("libcef.so");
            if cand.is_file() {
                return Some(cand);
            }
        }
        // AUR packages install a small wrapper script in /usr/bin that cds into /opt/linux-wallpaperengine
        if let Ok(meta) = fs::metadata(&canon) {
            if meta.len() < 8192 {
                if let Ok(script) = fs::read_to_string(&canon) {
                    for line in script.lines() {
                        for seg in line.split(';') {
                            let trimmed = seg.trim();
                            if let Some(rest) = trimmed.strip_prefix("cd ") {
                                let dir = rest.trim().trim_matches('"').trim_matches('\'');
                                let cand = Path::new(dir).join("libcef.so");
                                if cand.is_file() {
                                    return Some(cand);
                                }
                            }
                        }
                        for raw_tok in line.split_whitespace() {
                            let tok =
                                raw_tok.trim_matches(|c| matches!(c, '"' | '\'' | ';' | '(' | ')'));
                            if tok.starts_with('/') && tok.contains("linux-wallpaperengine") {
                                let p = Path::new(tok);
                                let cand_dir = if p.is_dir() {
                                    p
                                } else {
                                    p.parent().unwrap_or(p)
                                };
                                let cand = cand_dir.join("libcef.so");
                                if cand.is_file() {
                                    return Some(cand);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let home = home_dir();
    for dir in [
        PathBuf::from("/opt/linux-wallpaperengine"),
        PathBuf::from("/usr/lib/linux-wallpaperengine"),
        PathBuf::from("/usr/local/lib/linux-wallpaperengine"),
        home.join(".local/lib/linux-wallpaperengine"),
        home.join(".local/share/linux-wallpaperengine"),
    ] {
        let cand = dir.join("libcef.so");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

const WPE_SHIM_SO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/libstrawhat_wpe_shim.so"));

fn fnv1a_64_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

pub fn ensure_wpe_shim_path() -> Option<PathBuf> {
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    let dir = cache_base.join("strawhat");
    let hash = fnv1a_64_bytes(WPE_SHIM_SO);
    let fname = format!("libstrawhat_wpe_shim_{hash:016x}.so");
    let target = dir.join(&fname);
    if let Ok(meta) = fs::metadata(&target) {
        if meta.is_file() && meta.len() == WPE_SHIM_SO.len() as u64 {
            return Some(target);
        }
    }
    fs::create_dir_all(&dir).ok()?;
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("libstrawhat_wpe_shim_") && s.ends_with(".so") && s != fname {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let tmp = dir.join(format!("{fname}.tmp"));
    fs::write(&tmp, WPE_SHIM_SO).ok()?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
    fs::rename(&tmp, &target).ok()?;
    Some(target)
}

pub fn cef_profile_dir() -> PathBuf {
    let data_base = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"));
    data_base.join("strawhat").join("wpe_cef_profile")
}

pub fn clean_stale_cef_locks(profile_dir: &Path) {
    for lock in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let p = profile_dir.join(lock);
        let _ = fs::remove_file(p);
    }
}

pub fn has_hardware_gpu() -> bool {
    let Ok(entries) = fs::read_dir("/dev/dri") else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("renderD"))
}

fn is_lwe_subprocess_cmdline(bytes: &[u8]) -> bool {
    bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .any(|s| s.starts_with(b"--type="))
}

fn build_ld_preload_list(prepend: &[&Path], existing: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for p in prepend {
        let s = p.to_string_lossy();
        if !s.is_empty() && !parts.iter().any(|x| x == s.as_ref()) {
            parts.push(s.to_string());
        }
    }
    if let Some(ex) = existing {
        for part in ex.split(':').map(str::trim).filter(|s| !s.is_empty()) {
            if !parts.iter().any(|x| x == part) {
                parts.push(part.to_string());
            }
        }
    }
    parts.join(":")
}

pub fn is_web_wallpaper(bg_or_path: &str) -> bool {
    let Some(item) = find_item(bg_or_path) else {
        return false;
    };
    if item.kind.eq_ignore_ascii_case("web") {
        return true;
    }
    item.file_path
        .as_ref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "html" | "htm"))
        .unwrap_or(false)
}

fn is_scene_wallpaper(bg_or_path: &str) -> bool {
    find_item(bg_or_path)
        .map(|it| it.kind.eq_ignore_ascii_case("scene"))
        .unwrap_or(false)
}

fn effective_plan_bgs<'a>(
    bg: &'a str,
    monitors: &[String],
    monitor_bgs: &'a BTreeMap<String, String>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (idx, mon) in monitors.iter().enumerate() {
        if !mon.is_empty() {
            out.push(bg_for_monitor(bg, mon, idx, monitor_bgs));
        }
    }
    if out.is_empty() {
        out.push(bg);
    }
    out
}

fn plan_uses_web(bg: &str, monitors: &[String], monitor_bgs: &BTreeMap<String, String>) -> bool {
    effective_plan_bgs(bg, monitors, monitor_bgs)
        .into_iter()
        .any(is_web_wallpaper)
}

fn plan_all_web(bg: &str, monitors: &[String], monitor_bgs: &BTreeMap<String, String>) -> bool {
    let bgs = effective_plan_bgs(bg, monitors, monitor_bgs);
    !bgs.is_empty() && bgs.into_iter().all(is_web_wallpaper)
}

fn plan_uses_scene(bg: &str, monitors: &[String], monitor_bgs: &BTreeMap<String, String>) -> bool {
    effective_plan_bgs(bg, monitors, monitor_bgs)
        .into_iter()
        .any(is_scene_wallpaper)
}

fn hex_rgba_to_float_str(hex8: &str) -> String {
    let val = u32::from_str_radix(hex8, 16).unwrap_or(0);
    let r = ((val >> 24) & 0xFF) as f64 / 255.0;
    let g = ((val >> 16) & 0xFF) as f64 / 255.0;
    let b = ((val >> 8) & 0xFF) as f64 / 255.0;
    let a = (val & 0xFF) as f64 / 255.0;
    format!("{r:.4} {g:.4} {b:.4} {a:.4}")
}

pub fn sanitize_css_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let suffix = trimmed.strip_prefix('#')?;
    let all_hex = suffix.bytes().all(|b| b.is_ascii_hexdigit());
    if all_hex {
        match suffix.len() {
            6 => return None,
            8 => {
                let val = u32::from_str_radix(suffix, 16).ok()?;
                return if val <= 0x7FFF_FFFF {
                    None
                } else {
                    Some(hex_rgba_to_float_str(suffix))
                };
            }
            3 => {
                if matches!(suffix.as_bytes()[0], b'0'..=b'7') {
                    return None;
                }
                let b = suffix.as_bytes();
                let r = b[0] as char;
                let g = b[1] as char;
                let bl = b[2] as char;
                return Some(format!("#{r}{r}{g}{g}{bl}{bl}"));
            }
            4 => {
                if matches!(suffix.as_bytes()[0], b'0'..=b'7') {
                    return None;
                }
                let b = suffix.as_bytes();
                let r = b[0] as char;
                let g = b[1] as char;
                let bl = b[2] as char;
                let a = b[3] as char;
                let expanded = format!("{r}{r}{g}{g}{bl}{bl}{a}{a}");
                return Some(hex_rgba_to_float_str(&expanded));
            }
            _ => {}
        }
    }
    let mut fixed: String = suffix
        .chars()
        .map(|c| if c.is_ascii_hexdigit() { c } else { '0' })
        .collect();
    if fixed.len() <= 6 {
        while fixed.len() < 6 {
            fixed.push('0');
        }
        Some(format!("#{fixed}"))
    } else {
        if fixed.len() == 7 {
            fixed.push('0');
        } else {
            fixed.truncate(8);
        }
        let val = u32::from_str_radix(&fixed, 16).unwrap_or(0);
        if val <= 0x7FFF_FFFF {
            Some(format!("#{fixed}"))
        } else {
            Some(hex_rgba_to_float_str(&fixed))
        }
    }
}

fn mirror_dir_hardlink(
    src: &Path,
    dst: &Path,
    skip_root_project_json: bool,
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip_root_project_json && name == "project.json" {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let src_meta = fs::metadata(&src_path)?;
        if src_meta.is_dir() {
            if let Ok(dst_sym) = fs::symlink_metadata(&dst_path) {
                if dst_sym.file_type().is_symlink() || dst_sym.is_file() {
                    fs::remove_file(&dst_path)?;
                }
            }
            mirror_dir_hardlink(&src_path, &dst_path, false)?;
        } else if src_meta.is_file() {
            let already_synced = fs::symlink_metadata(&dst_path)
                .ok()
                .filter(|m| !m.file_type().is_symlink() && m.is_file())
                .map(|dst_meta| {
                    (dst_meta.ino() == src_meta.ino() && dst_meta.dev() == src_meta.dev())
                        || (dst_meta.len() == src_meta.len()
                            && dst_meta.modified().ok() == src_meta.modified().ok())
                })
                .unwrap_or(false);
            if already_synced {
                continue;
            }
            if let Ok(dst_sym) = fs::symlink_metadata(&dst_path) {
                if dst_sym.file_type().is_symlink() || !dst_sym.is_dir() {
                    let _ = fs::remove_file(&dst_path);
                } else {
                    let _ = fs::remove_dir_all(&dst_path);
                }
            }
            if fs::hard_link(&src_path, &dst_path).is_err() {
                fs::copy(&src_path, &dst_path)?;
            }
        }
    }
    Ok(())
}

pub fn prepare_lwe_target_dir(dir: &Path) -> PathBuf {
    let proj_path = dir.join("project.json");
    let Ok(raw) = fs::read_to_string(&proj_path) else {
        return dir.to_path_buf();
    };
    let Ok(mut root) = serde_json::from_str::<Value>(&raw) else {
        return dir.to_path_buf();
    };
    let mut changed = false;
    if let Some(props) = root
        .get_mut("general")
        .and_then(|g| g.get_mut("properties"))
        .and_then(Value::as_object_mut)
    {
        for val in props.values_mut() {
            let Some(obj) = val.as_object_mut() else {
                continue;
            };
            let is_color = obj
                .get("type")
                .and_then(Value::as_str)
                .map(|t| t.eq_ignore_ascii_case("color"))
                .unwrap_or(false);
            if !is_color {
                continue;
            }
            if let Some(color_str) = obj.get("value").and_then(Value::as_str) {
                if let Some(fixed) = sanitize_css_hex_color(color_str) {
                    obj.insert("value".to_string(), Value::String(fixed));
                    changed = true;
                }
            }
        }
    }
    if !changed {
        return dir.to_path_buf();
    }
    let Some(dir_name) = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
    else {
        return dir.to_path_buf();
    };
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    let shadow = cache_base
        .join("strawhat")
        .join("wpe_patched")
        .join(dir_name);
    if mirror_dir_hardlink(dir, &shadow, true).is_err() {
        return dir.to_path_buf();
    }
    let Ok(serialized) = serde_json::to_vec_pretty(&root) else {
        return dir.to_path_buf();
    };
    if fs::write(shadow.join("project.json"), serialized).is_err() {
        return dir.to_path_buf();
    }
    shadow
}

fn resolve_lwe_target(bg: &str) -> String {
    find_item(bg)
        .map(|it| {
            prepare_lwe_target_dir(&it.dir)
                .to_string_lossy()
                .to_string()
        })
        .unwrap_or_else(|| bg.to_string())
}

fn has_explicit_gpu_flag(extra_args: &[String]) -> bool {
    extra_args.iter().any(|arg| {
        let t = arg.trim();
        t == "--disable-gpu"
            || t == "--enable-gpu"
            || t == "--use-gl"
            || t.starts_with("--use-gl=")
            || t == "--use-angle"
            || t.starts_with("--use-angle=")
    })
}

pub fn hd_cache_path(id: &str) -> PathBuf {
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    let sanitized: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    cache_base
        .join("strawhat")
        .join(format!("wpe_hd_{sanitized}.png"))
}

pub fn resolve_preview_for_item(item: &WpeItem) -> Option<PathBuf> {
    let hd = hd_cache_path(&item.id);
    if hd.is_file() {
        return Some(hd);
    }
    if let Some(fp) = &item.file_path {
        if is_supported_image(fp) && fp.is_file() {
            return Some(fp.clone());
        }
    }
    item.preview_path.clone().filter(|p| p.is_file())
}

pub fn extract_hd_frame_if_video(item: &WpeItem) -> Option<PathBuf> {
    let src = item.file_path.as_ref()?;
    if !(item.kind == "video" || is_supported_video(src)) || !src.is_file() {
        return None;
    }
    let out = hd_cache_path(&item.id);
    let src_mtime = fs::metadata(src).ok().and_then(|m| m.modified().ok());
    let out_mtime = fs::metadata(&out).ok().and_then(|m| m.modified().ok());
    if let (Some(sm), Some(om)) = (src_mtime, out_mtime) {
        if om >= sm && out.is_file() {
            return Some(out);
        }
    }
    find_in_path("ffmpeg")?;
    if let Some(parent) = out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-ss",
            "0.5",
            "-i",
            &src.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            "scale=960:-2",
            &out.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if status.success() && out.is_file() {
        Some(out)
    } else {
        None
    }
}

fn parse_proc_stat_is_zombie(stat: &str) -> bool {
    let Some(close_idx) = stat.rfind(')') else {
        return false;
    };
    let rest = stat.get(close_idx + 1..).unwrap_or("");
    matches!(rest.trim_start().as_bytes().first(), Some(b'Z' | b'X'))
}

fn is_proc_zombie(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|s| parse_proc_stat_is_zombie(&s))
        .unwrap_or(false)
}

fn find_running_lwe_pids_filtered(main_only: bool) -> Vec<i32> {
    let my_pid = std::process::id() as i32;
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = pid_str.parse::<i32>() else {
            continue;
        };
        if pid <= 0 || pid == my_pid || is_proc_zombie(pid) {
            continue;
        }
        let mut matched = false;
        let mut is_sub = false;
        if let Ok(bytes) = fs::read(entry.path().join("cmdline")) {
            is_sub = is_lwe_subprocess_cmdline(&bytes);
            if let Some(first) = bytes.split(|&b| b == 0).find(|s| !s.is_empty()) {
                let argv0 = String::from_utf8_lossy(first);
                let name = Path::new(argv0.as_ref())
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(argv0.as_ref());
                if name == "linux-wallpaperengine" {
                    matched = true;
                }
            }
        }
        if !matched {
            if let Ok(exe) = fs::read_link(entry.path().join("exe")) {
                if exe.file_name().and_then(|s| s.to_str()) == Some("linux-wallpaperengine") {
                    matched = true;
                }
            }
        }
        if matched && (!main_only || !is_sub) {
            pids.push(pid);
        }
    }
    pids
}

pub fn find_running_lwe_pids() -> Vec<i32> {
    find_running_lwe_pids_filtered(false)
}

pub fn find_running_lwe_main_pids() -> Vec<i32> {
    find_running_lwe_pids_filtered(true)
}

pub fn is_pid_alive(pid: u32) -> bool {
    if is_proc_zombie(pid as i32) {
        return false;
    }
    let Some(p) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    rustix::process::test_kill_process(p).is_ok()
}

pub fn is_running() -> bool {
    !find_running_lwe_pids().is_empty()
}

pub fn pause_process_group(pid: u32) -> bool {
    use rustix::process::{kill_process, kill_process_group, Pid, Signal};
    let Some(p) = Pid::from_raw(pid as i32) else {
        return false;
    };
    if kill_process_group(p, Signal::STOP).is_ok() {
        return true;
    }
    kill_process(p, Signal::STOP).is_ok()
}

pub fn resume_process_group(pid: u32) -> bool {
    use rustix::process::{kill_process, kill_process_group, Pid, Signal};
    let Some(p) = Pid::from_raw(pid as i32) else {
        return false;
    };
    let ok = kill_process_group(p, Signal::CONT).is_ok();
    kill_process(p, Signal::CONT).is_ok() || ok
}

pub fn stop_wallpaper() -> Result<(), String> {
    use rustix::process::{kill_process, kill_process_group, Pid, Signal};
    let all_pids = find_running_lwe_pids();
    if all_pids.is_empty() {
        return Ok(());
    }
    // Resume paused processes first so SIGTERM is delivered immediately.
    for &raw_pid in &all_pids {
        if let Some(pid) = Pid::from_raw(raw_pid) {
            let _ = kill_process_group(pid, Signal::CONT);
            let _ = kill_process(pid, Signal::CONT);
        }
    }
    // Signal only main PIDs so CEF subprocesses stay alive while CefShutdown() flushes storage.
    let main_pids = find_running_lwe_main_pids();
    let targets = if main_pids.is_empty() {
        &all_pids
    } else {
        &main_pids
    };
    for &raw_pid in targets {
        if let Some(pid) = Pid::from_raw(raw_pid) {
            let _ = kill_process(pid, Signal::TERM);
        }
    }
    for _ in 0..36 {
        std::thread::sleep(Duration::from_millis(50));
        if find_running_lwe_pids().is_empty() {
            return Ok(());
        }
    }
    for raw_pid in find_running_lwe_pids() {
        if let Some(pid) = Pid::from_raw(raw_pid) {
            let _ = kill_process_group(pid, Signal::KILL);
            let _ = kill_process(pid, Signal::KILL);
        }
    }
    Ok(())
}

fn normalize_wpe_scaling(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "contain" | "fit" | "center" => "fit",
        "stretch" => "stretch",
        _ => "fill",
    }
}

fn bg_for_monitor<'a>(
    default_bg: &'a str,
    monitor_name: &str,
    monitor_idx: usize,
    monitor_bgs: &'a BTreeMap<String, String>,
) -> &'a str {
    if let Some(exact) = monitor_bgs.get(monitor_name).filter(|s| !s.is_empty()) {
        return exact.as_str();
    }
    if let Some((_, val)) = monitor_bgs.iter().nth(monitor_idx) {
        if !val.is_empty() {
            return val.as_str();
        }
    }
    default_bg
}

#[allow(clippy::too_many_arguments)]
pub fn build_lwe_args_with_gpu(
    bg: &str,
    monitors: &[String],
    monitor_bgs: &BTreeMap<String, String>,
    fps: u32,
    volume: u32,
    silent: bool,
    scaling: &str,
    props: &BTreeMap<String, String>,
    extra_args: &[String],
    assets_dir: Option<&Path>,
    has_gpu: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(assets) = assets_dir {
        args.push("--assets-dir".to_string());
        args.push(assets.to_string_lossy().to_string());
    }
    if fps > 0 {
        args.push("--fps".to_string());
        args.push(fps.to_string());
    }
    if silent || volume == 0 {
        args.push("--silent".to_string());
    } else {
        args.push("--volume".to_string());
        args.push(volume.clamp(0, 100).to_string());
    }
    let norm_scaling = normalize_wpe_scaling(scaling);
    // Strawhat natively enforces fullscreen/maximized/focused/battery rules uniformly across scene/video/web.
    args.push("--no-fullscreen-pause".to_string());
    for (k, v) in props {
        if !k.trim().is_empty() && !is_internal_we_prop_key(k) {
            args.push("--set-property".to_string());
            args.push(format!("{k}={v}"));
        }
    }
    let target = resolve_lwe_target(bg);
    if monitors.is_empty() {
        args.push("--bg".to_string());
        args.push(target);
        args.push("--scaling".to_string());
        args.push(norm_scaling.to_string());
    } else {
        for (idx, mon) in monitors.iter().enumerate() {
            if !mon.is_empty() {
                let mon_bg = bg_for_monitor(bg, mon, idx, monitor_bgs);
                let mon_target = if mon_bg == bg {
                    target.clone()
                } else {
                    resolve_lwe_target(mon_bg)
                };
                args.push("--screen-root".to_string());
                args.push(mon.clone());
                args.push("--bg".to_string());
                args.push(mon_target);
                args.push("--scaling".to_string());
                args.push(norm_scaling.to_string());
            }
        }
    }
    // Only disable CEF GPU on software-only environments (no /dev/dri/renderD* node).
    if plan_uses_web(bg, monitors, monitor_bgs) && !has_gpu && !has_explicit_gpu_flag(extra_args) {
        args.push("--disable-gpu".to_string());
        args.push("--disable-gpu-compositing".to_string());
        args.push("--disable-software-rasterizer".to_string());
    }
    for arg in extra_args {
        if !arg.trim().is_empty() {
            args.push(arg.clone());
        }
    }
    args
}

#[allow(clippy::too_many_arguments)]
pub fn apply_wallpaper_plan(
    bg: &str,
    monitors: &[String],
    monitor_bgs: &BTreeMap<String, String>,
    fps: u32,
    volume: u32,
    silent: bool,
    scaling: &str,
    props: &BTreeMap<String, String>,
    extra_args: &[String],
) -> Result<u32, String> {
    let _ = stop_wallpaper();
    std::thread::sleep(Duration::from_millis(60));

    if !is_installed() {
        return Err(
            "linux-wallpaperengine not found in PATH (install via `strawhat wallpaper install-engine`)"
                .to_string(),
        );
    }

    let uses_web = plan_uses_web(bg, monitors, monitor_bgs);
    let all_web = plan_all_web(bg, monitors, monitor_bgs);
    let uses_scene = plan_uses_scene(bg, monitors, monitor_bgs);
    let has_gpu = has_hardware_gpu();
    let no_msaa = !has_gpu || !uses_scene;

    let assets = find_steam_wpe_assets_dir();
    let args = build_lwe_args_with_gpu(
        bg,
        monitors,
        monitor_bgs,
        fps,
        volume,
        silent,
        scaling,
        props,
        extra_args,
        assets.as_deref(),
        has_gpu,
    );
    let log_path = lwe_log_path();
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let stdout_file = fs::File::create(&log_path).ok();
    let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

    let mut cmd = Command::new("linux-wallpaperengine");
    cmd.args(&args)
        .env("XDG_SESSION_TYPE", "wayland")
        .stdin(Stdio::null());

    let shim_path = if uses_web || no_msaa {
        ensure_wpe_shim_path()
    } else {
        None
    };
    let libcef_path = if uses_web {
        find_lwe_libcef_path()
    } else {
        None
    };
    let mut prepend: Vec<&Path> = Vec::new();
    if let Some(ref s) = shim_path {
        prepend.push(s.as_path());
    }
    if let Some(ref l) = libcef_path {
        prepend.push(l.as_path());
    }
    if !prepend.is_empty() {
        let preload = build_ld_preload_list(&prepend, env::var("LD_PRELOAD").ok().as_deref());
        cmd.env("LD_PRELOAD", preload);
    }
    if uses_web {
        let profile = cef_profile_dir();
        let _ = fs::create_dir_all(&profile);
        clean_stale_cef_locks(&profile);
        cmd.env("STRAWHAT_CEF_PROFILE", &profile);
        let eff_fps = if fps > 0 { fps.clamp(1, 60) } else { 30 };
        cmd.env("STRAWHAT_WPE_FPS", eff_fps.to_string());
    }
    if all_web {
        cmd.env("STRAWHAT_WPE_WEB_OPTIMIZE", "1");
    }
    if no_msaa {
        cmd.env("STRAWHAT_WPE_NO_MSAA", "1");
    }
    if let Some(wd) = detect_wayland_display() {
        cmd.env("WAYLAND_DISPLAY", wd);
    }
    if let Some(disp) = detect_x11_display() {
        cmd.env("DISPLAY", disp);
    }
    if let Some(f) = stdout_file {
        cmd.stdout(Stdio::from(f));
    } else {
        cmd.stdout(Stdio::null());
    }
    if let Some(f) = stderr_file {
        cmd.stderr(Stdio::from(f));
    } else {
        cmd.stderr(Stdio::null());
    }
    unsafe {
        cmd.pre_exec(|| {
            let _ = rustix::process::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch linux-wallpaperengine: {e}"))?;
    for _ in 0..7 {
        std::thread::sleep(Duration::from_millis(50));
        if let Ok(Some(status)) = child.try_wait() {
            let detail = fs::read_to_string(&log_path)
                .ok()
                .and_then(|s| {
                    let lines: Vec<&str> = s
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with("Running with:"))
                        .collect();
                    lines
                        .last()
                        .map(|l| l.chars().take(180).collect::<String>())
                })
                .unwrap_or_default();
            if detail.is_empty() {
                return Err(format!(
                    "linux-wallpaperengine exited immediately ({status}); see {}",
                    log_path.display()
                ));
            }
            return Err(format!(
                "linux-wallpaperengine exited immediately ({status}): {detail}"
            ));
        }
    }
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_library_folders_vdf_with_escapes() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path" "/home/user/.local/share/Steam"
    }
    "1"
    {
        "path" "/mnt/games/Steam\\Library"
    }
}
"#;
        let libs = parse_library_folders_vdf(vdf);
        assert_eq!(libs.len(), 2);
        assert_eq!(libs[0], PathBuf::from("/home/user/.local/share/Steam"));
        assert_eq!(libs[1], PathBuf::from("/mnt/games/Steam\\Library"));
    }

    #[test]
    fn parses_wpe_cmdline_variants() {
        let a = vec![
            "linux-wallpaperengine".into(),
            "--fps".into(),
            "30".into(),
            "--screen-root".into(),
            "DP-1".into(),
            "--bg".into(),
            "123456789".into(),
            "--screen-root".into(),
            "HDMI-A-1".into(),
            "--bg".into(),
            "987654321".into(),
        ];
        assert_eq!(parse_wpe_cmdline(&a, None), Some("123456789".into()));
        assert_eq!(
            parse_wpe_cmdline(&a, Some("HDMI-A-1")),
            Some("987654321".into())
        );

        let b = vec![
            "linux-wallpaperengine".into(),
            "--silent".into(),
            "--dir=/tmp/wall".into(),
        ];
        assert_eq!(parse_wpe_cmdline(&b, None), Some("/tmp/wall".into()));

        let c = vec![
            "linux-wallpaperengine".into(),
            "--fps".into(),
            "60".into(),
            "55555".into(),
        ];
        assert_eq!(parse_wpe_cmdline(&c, None), Some("55555".into()));
    }

    #[test]
    fn parses_workshop_project_dir_and_properties() {
        let dir = env::temp_dir().join(format!("strawhat-wpe-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("project.json"),
            r#"{
                "title": "Cyber Rain",
                "type": "video",
                "preview": "preview.jpg",
                "file": "scene.mp4",
                "general": {
                    "properties": {
                        "rain": { "type": "bool", "text": "<b>Rain</b>", "value": true, "order": 2 },
                        "speed": { "type": "slider", "text": "Speed", "value": 1.5, "min": 0.5, "max": 3.0, "step": 0.5, "order": 1 },
                        "theme": { "type": "combo", "text": "Theme", "value": "dark", "order": 3, "options": [{"label":"<span>Dark</span>","value":"dark"},{"label":"Neon","value":"neon"}] },
                        "schemecolor": { "type": "color", "text": "ui_browse_properties_scheme_color", "value": "0 0 0", "order": 4 },
                        "header": { "type": "group", "text": "Section" },
                        "divider": { "type": "text", "text": "<p>____</p>" },
                        "bg_img": { "type": "image" },
                        "tex": { "type": "scenetexture", "value": "" },
                        "custom_file": { "type": "file", "value": "" },
                        "custom_dir": { "type": "directory", "value": "" },
                        "note": { "type": "text", "text": "Caption", "value": "hi", "order": 5 }
                    }
                }
            }"#,
        )
        .unwrap();
        fs::write(dir.join("preview.jpg"), b"jpg").unwrap();
        fs::write(dir.join("scene.mp4"), b"mp4").unwrap();

        let item = parse_project_dir(&dir, WpeItemSource::Workshop).unwrap();
        assert_eq!(item.title, "Cyber Rain");
        assert_eq!(item.kind, "video");
        assert_eq!(item.preview_path, Some(dir.join("preview.jpg")));
        assert_eq!(item.file_path, Some(dir.join("scene.mp4")));
        assert_eq!(item.properties.len(), 5);
        assert_eq!(item.properties[0].key, "speed");
        assert_eq!(item.properties[0].kind, WpePropertyKind::Slider);
        assert_eq!(item.properties[0].min, Some(0.5));
        assert_eq!(item.properties[0].max, Some(3.0));
        assert_eq!(item.properties[0].step, Some(0.5));
        assert_eq!(item.properties[1].key, "rain");
        assert_eq!(item.properties[1].kind, WpePropertyKind::Bool);
        assert_eq!(item.properties[1].label, "Rain");
        assert_eq!(item.properties[2].key, "theme");
        assert_eq!(item.properties[2].kind, WpePropertyKind::Combo);
        assert_eq!(
            item.properties[2].options,
            vec![
                ("Dark".to_string(), "dark".to_string()),
                ("Neon".to_string(), "neon".to_string())
            ]
        );
        assert_eq!(item.properties[3].key, "schemecolor");
        assert_eq!(item.properties[3].label, "Scheme Color");
        assert_eq!(item.properties[4].key, "note");

        assert_eq!(parse_color_rgb("1.0 0.5 0.0"), Some((255, 128, 0)));
        assert_eq!(parse_color_rgb("0 0 1 0.5"), Some((0, 0, 255)));
        assert_eq!(parse_color_rgb("#ff8000"), Some((255, 128, 0)));
        assert_eq!(parse_color_rgb("#0f8"), Some((0, 255, 136)));
        assert_eq!(parse_color_rgb("invalid"), None);
        assert_eq!(format_color_float(255, 0, 128), "1.0000 0.0000 0.5020");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_linux_wallpaperengine_args() {
        let mut mon_bgs = BTreeMap::new();
        mon_bgs.insert("DP-1".to_string(), "111".to_string());
        mon_bgs.insert("HDMI-A-1".to_string(), "222".to_string());
        let mut props = BTreeMap::new();
        props.insert("rain".to_string(), "1".to_string());
        let extra = vec![
            "--clamping".to_string(),
            "clamp".to_string(),
            "".to_string(),
        ];

        let args = build_lwe_args_with_gpu(
            "111",
            &["DP-1".to_string(), "HDMI-A-1".to_string()],
            &mon_bgs,
            60,
            40,
            false,
            "contain",
            &props,
            &extra,
            Some(Path::new("/steam/wpe/assets")),
            false,
        );
        assert_eq!(
            args,
            vec![
                "--assets-dir",
                "/steam/wpe/assets",
                "--fps",
                "60",
                "--volume",
                "40",
                "--no-fullscreen-pause",
                "--set-property",
                "rain=1",
                "--screen-root",
                "DP-1",
                "--bg",
                "111",
                "--scaling",
                "fit",
                "--screen-root",
                "HDMI-A-1",
                "--bg",
                "222",
                "--scaling",
                "fit",
                "--clamping",
                "clamp",
            ]
        );

        let silent_args = build_lwe_args_with_gpu(
            "333",
            &[],
            &BTreeMap::new(),
            30,
            50,
            true,
            "fill",
            &BTreeMap::new(),
            &[],
            None,
            false,
        );
        assert_eq!(
            silent_args,
            vec![
                "--fps",
                "30",
                "--silent",
                "--no-fullscreen-pause",
                "--bg",
                "333",
                "--scaling",
                "fill",
            ]
        );
    }

    #[test]
    fn translates_proton_paths_and_parses_steam_config() {
        let install = PathBuf::from("/home/u/.local/share/Steam/steamapps/common/wallpaper_engine");
        assert_eq!(
            map_proton_path_to_linux(
                r"Z:\home\u\.local\share\Steam\steamapps\workshop\content\431960\2918273645\scene.pkg",
                &install
            ),
            Some("2918273645".to_string())
        );
        assert_eq!(
            map_proton_path_to_linux(
                r"C:\Program Files (x86)\Steam\steamapps\workshop\content\431960\111222333\project.json",
                &install
            ),
            Some("111222333".to_string())
        );

        let tmp = env::temp_dir().join(format!("strawhat-wpe-cfg-{}", std::process::id()));
        fs::write(
            &tmp,
            r#"{
                "?installdirectory": "S:/steamapps/common/wallpaper_engine",
                "steamuser": {
                    "version": 6,
                    "general": {
                        "user": {
                            "fps": 60,
                            "volume": 35,
                            "audiooutput": false,
                            "audiomute": false,
                            "playbackfullscreen": "run",
                            "alignment": "contain"
                        }
                    },
                    "wallpaperconfig": {
                        "selectedwallpapers": {
                            "Monitor0": { "file": "Z:/home/u/.local/share/Steam/steamapps/workshop/content/431960/2918273645/project.json" },
                            "Monitor1": { "file": "Z:/home/u/.local/share/Steam/steamapps/workshop/content/431960/111222333/project.json" }
                        }
                    },
                    "wproperties": {
                        "Z:/home/u/.local/share/Steam/steamapps/workshop/content/431960/2918273645/project.json": {
                            "rain": true,
                            "speed": 2.0
                        },
                        "Z:/home/u/.local/share/Steam/steamapps/workshop/content/431960/111222333/project.json": {
                            "theme": "dark"
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let st = parse_steam_wpe_config(&tmp, &install).unwrap();
        assert_eq!(st.selected_bg.as_deref(), Some("2918273645"));
        assert_eq!(
            st.monitors.get("Monitor0").map(String::as_str),
            Some("2918273645")
        );
        assert_eq!(
            st.monitors.get("Monitor1").map(String::as_str),
            Some("111222333")
        );
        assert_eq!(st.fps, Some(60));
        assert_eq!(st.volume, Some(35));
        assert_eq!(st.silent, Some(true));
        assert_eq!(st.pause_on_fullscreen, Some(false));
        assert_eq!(st.scaling.as_deref(), Some("fit"));
        assert_eq!(
            st.properties
                .get("2918273645")
                .and_then(|m| m.get("rain"))
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(
            st.properties
                .get("111222333")
                .and_then(|m| m.get("theme"))
                .map(String::as_str),
            Some("dark")
        );
        let _ = fs::remove_file(&tmp);

        let proj_dir = env::temp_dir().join(format!("strawhat-wpe-proj-{}", std::process::id()));
        let _ = fs::remove_dir_all(&proj_dir);
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join("project.json"), "{}").unwrap();
        let scene_file = proj_dir.join("scene.json").to_string_lossy().to_string();
        assert_eq!(
            map_proton_path_to_linux(&scene_file, &install),
            Some(proj_dir.to_string_lossy().to_string())
        );
        let _ = fs::remove_dir_all(&proj_dir);
    }

    #[test]
    fn parses_wpe_v6_top_level_wallpaperconfig_monitormap_and_nested_wproperties() {
        let install = PathBuf::from("/home/u/.local/share/Steam/steamapps/common/wallpaper_engine");
        let raw_v6 = r#"{
            "?installdirectory": "S:/steamapps/common/wallpaper_engine",
            "admin": {
                "version": 6,
                "general": { "user": { "fps": 10 } }
            },
            "steamuser": {
                "version": 6,
                "general": {
                    "user": {
                        "fps": 30,
                        "monitormap": {
                            "//?/DISPLAY#Default_Monitor#0000&0000#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}": {
                                "location": 0,
                                "timestamp": 1798322014
                            },
                            "//?/DISPLAY#Second_Monitor#0000&0000#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}": {
                                "location": 1,
                                "timestamp": 1798322010
                            }
                        }
                    }
                },
                "wallpaperconfig": {
                    "layout": 0,
                    "selectedwallpapers": {
                        "//?/DISPLAY#Second_Monitor#0000&0000#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}": {
                            "file": "S:/steamapps/workshop/content/431960/222222222/project.json"
                        },
                        "//?/DISPLAY#Default_Monitor#0000&0000#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}": {
                            "file": "S:/steamapps/workshop/content/431960/3235505289/project.json"
                        }
                    }
                },
                "wproperties": {
                    "S:/steamapps/workshop/content/431960/3235505289/project.json": {
                        "Monitor0": {
                            "alignment": "contain",
                            "volume": 25,
                            "rate": 120,
                            "spin": true
                        }
                    }
                }
            }
        }"#;
        let st = parse_steam_wpe_config_str(raw_v6, &install).unwrap();
        assert!(st.has_wallpaperconfig);
        assert_eq!(st.selected_bg.as_deref(), Some("3235505289"));
        assert_eq!(
            st.monitors.get("Monitor0").map(String::as_str),
            Some("3235505289")
        );
        assert_eq!(
            st.monitors.get("Monitor1").map(String::as_str),
            Some("222222222")
        );
        assert_eq!(st.fps, Some(30));
        assert_eq!(st.scaling.as_deref(), Some("fit"));
        assert_eq!(st.volume, Some(25));
        assert_eq!(st.silent, Some(false));
        let props = st.properties.get("3235505289").unwrap();
        assert_eq!(props.get("spin").map(String::as_str), Some("true"));
        assert!(!props.contains_key("alignment"));
        assert!(!props.contains_key("volume"));
        assert!(!props.contains_key("rate"));

        // First-run config without wallpaperconfig leaves has_wallpaperconfig = false
        let raw_empty = r#"{
            "?installdirectory": "S:/steamapps/common/wallpaper_engine",
            "steamuser": {
                "version": 6,
                "general": { "user": { "fps": 15 } }
            }
        }"#;
        let st_empty = parse_steam_wpe_config_str(raw_empty, &install).unwrap();
        assert!(!st_empty.has_wallpaperconfig);
        assert_eq!(st_empty.selected_bg, None);
        assert_eq!(st_empty.fps, Some(15));

        // Internal keys are never emitted as --set-property
        let mut mixed_props = BTreeMap::new();
        mixed_props.insert("alignment".to_string(), "fill".to_string());
        mixed_props.insert("volume".to_string(), "50".to_string());
        mixed_props.insert("rate".to_string(), "100".to_string());
        mixed_props.insert("spin".to_string(), "1".to_string());
        let args = build_lwe_args_with_gpu(
            "999999",
            &[],
            &BTreeMap::new(),
            30,
            50,
            false,
            "fill",
            &mixed_props,
            &[],
            None,
            false,
        );
        assert!(args.contains(&"spin=1".to_string()));
        assert!(!args.iter().any(|a| a.starts_with("alignment=")));
        assert!(!args.iter().any(|a| a.starts_with("volume=")));
        assert!(!args.iter().any(|a| a.starts_with("rate=")));
    }

    #[test]
    fn sanitizes_malformed_css_hex_colors_and_patches_shadow_dir() {
        assert_eq!(sanitize_css_hex_color("#fff"), Some("#ffffff".to_string()));
        assert_eq!(sanitize_css_hex_color("#777"), None);
        assert_eq!(
            sanitize_css_hex_color("#ffff"),
            Some("1.0000 1.0000 1.0000 1.0000".to_string())
        );
        assert_eq!(
            sanitize_css_hex_color("#ff8040ff"),
            Some("1.0000 0.5020 0.2510 1.0000".to_string())
        );
        assert_eq!(sanitize_css_hex_color("#101318"), None);
        assert_eq!(sanitize_css_hex_color("#12345678"), None);
        assert_eq!(
            sanitize_css_hex_color("#00000"),
            Some("#000000".to_string())
        );
        assert_eq!(
            sanitize_css_hex_color("#1234567"),
            Some("#12345670".to_string())
        );
        assert_eq!(sanitize_css_hex_color("0.5 0.5 0.5"), None);

        let dir = env::temp_dir().join(format!("strawhat-wpe-patch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let orig_json = r##"{
            "title": "Broken Color",
            "type": "web",
            "file": "index.html",
            "general": {
                "properties": {
                    "bad": { "type": "color", "value": "#00000" },
                    "good": { "type": "color", "value": "#101318" }
                }
            }
        }"##;
        fs::write(dir.join("project.json"), orig_json).unwrap();
        fs::write(dir.join("index.html"), "<html></html>").unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/asset.js"), "console.log(1);").unwrap();

        let patched = prepare_lwe_target_dir(&dir);
        assert_ne!(patched, dir);
        assert!(patched.join("index.html").is_file());
        assert!(!patched.join("index.html").is_symlink());
        assert!(patched.join("sub/asset.js").is_file());
        assert!(!patched.join("sub/asset.js").is_symlink());
        let patched_json: Value =
            serde_json::from_str(&fs::read_to_string(patched.join("project.json")).unwrap())
                .unwrap();
        assert_eq!(
            patched_json["general"]["properties"]["bad"]["value"],
            "#000000"
        );
        assert_eq!(
            patched_json["general"]["properties"]["good"]["value"],
            "#101318"
        );
        // Original project.json stays untouched
        assert_eq!(
            fs::read_to_string(dir.join("project.json")).unwrap(),
            orig_json
        );

        // Valid project.json returns original dir unchanged
        let clean_dir = env::temp_dir().join(format!("strawhat-wpe-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&clean_dir);
        fs::create_dir_all(&clean_dir).unwrap();
        fs::write(
            clean_dir.join("project.json"),
            r##"{"title":"OK","type":"web","file":"index.html","general":{"properties":{"c":{"type":"color","value":"#101318"}}}}"##,
        )
        .unwrap();
        assert_eq!(prepare_lwe_target_dir(&clean_dir), clean_dir);

        let _ = fs::remove_dir_all(&patched);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&clean_dir);
    }

    #[test]
    fn builds_ld_preload_and_web_gpu_flags() {
        let shim = Path::new("/home/u/.cache/strawhat/libstrawhat_wpe_shim_0123.so");
        let lib = Path::new("/opt/linux-wallpaperengine/libcef.so");
        assert_eq!(
            build_ld_preload_list(&[shim, lib], None),
            "/home/u/.cache/strawhat/libstrawhat_wpe_shim_0123.so:/opt/linux-wallpaperengine/libcef.so"
        );
        assert_eq!(
            build_ld_preload_list(
                &[shim, lib],
                Some("/usr/lib/foo.so:/opt/linux-wallpaperengine/libcef.so:/usr/lib/bar.so"),
            ),
            "/home/u/.cache/strawhat/libstrawhat_wpe_shim_0123.so:/opt/linux-wallpaperengine/libcef.so:/usr/lib/foo.so:/usr/lib/bar.so"
        );

        let web_dir = env::temp_dir().join(format!("strawhat-wpe-web-{}", std::process::id()));
        let _ = fs::remove_dir_all(&web_dir);
        fs::create_dir_all(&web_dir).unwrap();
        fs::write(
            web_dir.join("project.json"),
            r#"{"title":"Web Test","type":"web","file":"index.html"}"#,
        )
        .unwrap();
        fs::write(web_dir.join("index.html"), "<html></html>").unwrap();

        let web_path = web_dir.to_string_lossy().to_string();
        // Software-only host (has_gpu = false) disables CEF GPU for web wallpapers.
        let web_args_sw = build_lwe_args_with_gpu(
            &web_path,
            &[],
            &BTreeMap::new(),
            15,
            50,
            true,
            "fill",
            &BTreeMap::new(),
            &[],
            None,
            false,
        );
        assert!(web_args_sw.contains(&"--disable-gpu".to_string()));
        assert!(web_args_sw.contains(&"--disable-gpu-compositing".to_string()));
        assert!(web_args_sw.contains(&"--disable-software-rasterizer".to_string()));

        // Hardware GPU host (has_gpu = true) preserves WebGL2 & GPU compositing.
        let web_args_hw = build_lwe_args_with_gpu(
            &web_path,
            &[],
            &BTreeMap::new(),
            60,
            50,
            true,
            "fill",
            &BTreeMap::new(),
            &[],
            None,
            true,
        );
        assert!(!web_args_hw.contains(&"--disable-gpu".to_string()));
        assert!(!web_args_hw.contains(&"--disable-gpu-compositing".to_string()));
        assert!(!web_args_hw.contains(&"--disable-software-rasterizer".to_string()));

        // Explicit user GPU override suppresses auto-added flags even on software hosts.
        let custom_args = build_lwe_args_with_gpu(
            &web_path,
            &[],
            &BTreeMap::new(),
            15,
            50,
            true,
            "fill",
            &BTreeMap::new(),
            &["--enable-gpu".to_string()],
            None,
            false,
        );
        assert!(!custom_args.contains(&"--disable-gpu".to_string()));
        assert!(custom_args.contains(&"--enable-gpu".to_string()));

        // Non-web (video) wallpaper does NOT get GPU disable flags.
        let vid_dir = env::temp_dir().join(format!("strawhat-wpe-vid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&vid_dir);
        fs::create_dir_all(&vid_dir).unwrap();
        fs::write(
            vid_dir.join("project.json"),
            r#"{"title":"Vid Test","type":"video","file":"loop.mp4"}"#,
        )
        .unwrap();
        fs::write(vid_dir.join("loop.mp4"), b"mp4").unwrap();
        let vid_args = build_lwe_args_with_gpu(
            &vid_dir.to_string_lossy(),
            &[],
            &BTreeMap::new(),
            30,
            50,
            true,
            "fill",
            &BTreeMap::new(),
            &[],
            None,
            false,
        );
        assert!(!vid_args.contains(&"--disable-gpu".to_string()));

        assert!(!is_lwe_subprocess_cmdline(
            b"./linux-wallpaperengine\0--fps\x0030\0"
        ));
        assert!(is_lwe_subprocess_cmdline(
            b"/opt/linux-wallpaperengine/linux-wallpaperengine\0--type=renderer\0"
        ));
        assert!(is_lwe_subprocess_cmdline(
            b"/opt/linux-wallpaperengine/linux-wallpaperengine\0--type=zygote\0"
        ));

        let prof = env::temp_dir().join(format!("strawhat-cef-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&prof);
        fs::create_dir_all(prof.join("Default")).unwrap();
        fs::write(prof.join("SingletonLock"), b"1").unwrap();
        fs::write(prof.join("SingletonSocket"), b"2").unwrap();
        fs::write(prof.join("SingletonCookie"), b"3").unwrap();
        fs::write(prof.join("Default").join("Preferences"), b"{}").unwrap();
        clean_stale_cef_locks(&prof);
        assert!(!prof.join("SingletonLock").exists());
        assert!(!prof.join("SingletonSocket").exists());
        assert!(!prof.join("SingletonCookie").exists());
        assert!(prof.join("Default").join("Preferences").is_file());

        assert!(!parse_proc_stat_is_zombie("123 (linux-wallpaper) S 1 123"));
        assert!(!parse_proc_stat_is_zombie("123 (a)b) R 1 123"));
        assert!(parse_proc_stat_is_zombie("123 (linux-wallpaper) Z 1 123"));
        assert!(parse_proc_stat_is_zombie("123 (weird (name)) X 1 123"));

        let _ = fs::remove_dir_all(&prof);
        let _ = fs::remove_dir_all(&web_dir);
        let _ = fs::remove_dir_all(&vid_dir);
    }

    #[test]
    fn imports_and_deletes_custom_and_hides_builtin_wallpaper() {
        let root = env::temp_dir().join(format!("strawhat-wpe-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let custom_root = root.join("custom");
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let img = src_dir.join("My Cool Wall.png");
        fs::write(&img, b"fake-png").unwrap();

        let imported = import_local_wallpaper_into(&img, &custom_root).unwrap();
        assert_eq!(imported.source, WpeItemSource::Custom);
        assert_eq!(imported.kind, "image");
        assert!(imported.dir.join("project.json").is_file());
        assert!(imported.dir.join("My Cool Wall.png").is_file());

        let deleted =
            delete_wallpaper_item_checked(&imported, std::slice::from_ref(&custom_root)).unwrap();
        assert!(deleted);
        assert!(!imported.dir.exists());

        // Builtin item is never deleted from disk
        let builtin_dir = root.join("builtin_item");
        fs::create_dir_all(&builtin_dir).unwrap();
        fs::write(
            builtin_dir.join("project.json"),
            r#"{"title":"Default","type":"scene"}"#,
        )
        .unwrap();
        let builtin = parse_project_dir(&builtin_dir, WpeItemSource::Builtin).unwrap();
        let b_del = delete_wallpaper_item_checked(&builtin, &[custom_root]).unwrap();
        assert!(!b_del);
        assert!(builtin_dir.exists());

        // Safety check rejects deleting directory outside allowed roots
        let outside = WpeItem {
            source: WpeItemSource::Custom,
            ..builtin
        };
        assert!(delete_wallpaper_item_checked(&outside, &[root.join("other")]).is_err());
        assert!(builtin_dir.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
