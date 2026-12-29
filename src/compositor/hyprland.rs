use super::{CompositorBackend, MonitorInfo, WindowInfo, WorkspaceInfo};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct HyprlandBackend {
    socket_path: PathBuf,
    monitors_cache: RefCell<Option<(Instant, Vec<HyprMonitor>)>>,
}

#[derive(Debug, Clone, Deserialize)]
struct HyprMonitor {
    #[serde(default)]
    id: i64,
    name: String,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
    #[serde(default = "default_scale")]
    scale: f64,
    #[serde(default)]
    reserved: [i32; 4],
    #[serde(default)]
    focused: bool,
    #[serde(default, rename = "activeWorkspace")]
    active_workspace: Option<HyprWsRef>,
}

#[derive(Debug, Clone, Deserialize)]
struct HyprWsRef {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct HyprWorkspace {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default, rename = "type")]
    ws_type: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct HyprClient {
    #[serde(default)]
    address: String,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    xwayland: bool,
    #[serde(default)]
    at: [i32; 2],
    #[serde(default)]
    size: [i32; 2],
    #[serde(default)]
    workspace: Option<HyprWsRef>,
    #[serde(default)]
    monitor: i64,
    #[serde(default)]
    floating: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    fullscreen: i64,
    #[serde(default, rename = "allowedOverFullscreen")]
    allowed_over_fullscreen: bool,
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "focusHistoryID")]
    focus_history_id: i64,
    #[serde(default, rename = "stableId")]
    stable_id: String,
}

#[derive(Debug, Deserialize)]
struct HyprOption {
    #[serde(default)]
    float: f64,
}

#[derive(Debug, Deserialize)]
struct HyprCursorPos {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
}

fn default_scale() -> f64 {
    1.0
}

impl HyprlandBackend {
    pub fn fallback_unconnected() -> Self {
        Self {
            socket_path: PathBuf::new(),
            monitors_cache: RefCell::new(None),
        }
    }

    pub fn detect() -> Option<Self> {
        let runtime = env::var("XDG_RUNTIME_DIR").ok()?;
        let hypr_dir = PathBuf::from(&runtime).join("hypr");
        if let Ok(sig) = env::var("HYPRLAND_INSTANCE_SIGNATURE") {
            if !sig.is_empty() {
                let candidate = hypr_dir.join(&sig).join(".socket.sock");
                if candidate.exists() {
                    return Some(Self {
                        socket_path: candidate,
                        monitors_cache: RefCell::new(None),
                    });
                }
            }
        }
        // Fallback: pick the most recently modified instance socket if env var was omitted
        let entries = fs::read_dir(&hypr_dir).ok()?;
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for entry in entries.flatten() {
            let sock = entry.path().join(".socket.sock");
            if sock.exists() {
                if let Ok(meta) = entry.metadata() {
                    let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                        best = Some((mtime, sock));
                    }
                }
            }
        }
        best.map(|(_, socket_path)| Self {
            socket_path,
            monitors_cache: RefCell::new(None),
        })
    }

    fn hypr_cmd(&self, cmd: &str) -> Result<String, String> {
        let mut stream = UnixStream::connect(&self.socket_path).map_err(|e| {
            format!(
                "connect Hyprland socket {}: {e}",
                self.socket_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(150)));
        stream
            .write_all(cmd.as_bytes())
            .map_err(|e| format!("write Hyprland cmd: {e}"))?;
        let _ = stream.shutdown(Shutdown::Write);
        let mut out = String::new();
        stream
            .read_to_string(&mut out)
            .map_err(|e| format!("read Hyprland response: {e}"))?;
        Ok(out)
    }

    fn exec_lua(&self, lua_code: &str) -> Result<(), String> {
        let res = self.hypr_cmd(&format!("eval {lua_code}"))?;
        let trimmed = res.trim();
        if trimmed == "ok" || trimmed.is_empty() {
            Ok(())
        } else {
            Err(trimmed.to_string())
        }
    }

    fn cached_monitors_raw(&self) -> Vec<HyprMonitor> {
        if let Some((when, ref cached)) = *self.monitors_cache.borrow() {
            if when.elapsed() < Duration::from_millis(150) {
                return cached.clone();
            }
        }
        let Ok(raw) = self.hypr_cmd("j/monitors") else {
            return Vec::new();
        };
        let Ok(list) = serde_json::from_str::<Vec<HyprMonitor>>(&raw) else {
            return Vec::new();
        };
        *self.monitors_cache.borrow_mut() = Some((Instant::now(), list.clone()));
        list
    }

    fn monitor_names_by_id(&self) -> HashMap<i64, String> {
        self.cached_monitors_raw()
            .into_iter()
            .map(|m| (m.id, m.name))
            .collect()
    }

    fn clients_raw(&self) -> Vec<HyprClient> {
        let Ok(raw) = self.hypr_cmd("j/clients") else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<HyprClient>>(&raw).unwrap_or_default()
    }
}

/// Modifier keysyms released on an active XWayland client before Strawhat takes
/// exclusive keyboard focus so remote-desktop apps like Citrix do not keep modifiers stuck.
const XWAYLAND_MODIFIER_KEYS: [&str; 8] = [
    "Super_L",
    "Super_R",
    "Alt_L",
    "Alt_R",
    "Control_L",
    "Control_R",
    "Shift_L",
    "Shift_R",
];

fn active_xwayland_window_address(raw_json: &str) -> Option<String> {
    let c: HyprClient = serde_json::from_str(raw_json).ok()?;
    if c.mapped && !c.hidden && c.xwayland && !c.address.is_empty() {
        Some(c.address)
    } else {
        None
    }
}

fn build_release_modifiers_lua(window_addr: &str) -> String {
    let esc = escape_lua_single(window_addr);
    let keys = XWAYLAND_MODIFIER_KEYS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "for _, k in ipairs({{{keys}}}) do hl.dispatch(hl.dsp.send_key_state({{ mods = '', key = k, state = 'up', window = 'address:{esc}' }})) end"
    )
}

/// Returns client addresses (in reverse stack order so relative z-order is preserved)
/// that should be lowered behind the fullscreen target window.
fn select_windows_over_fullscreen(clients: &[HyprClient], fs_window_id: &str) -> Vec<String> {
    let Some(target) = clients
        .iter()
        .find(|c| c.address.eq_ignore_ascii_case(fs_window_id) && c.fullscreen != 0)
    else {
        return Vec::new();
    };
    let target_ws_id = target.workspace.as_ref().and_then(|w| w.id);
    let target_ws_name = target
        .workspace
        .as_ref()
        .map(|w| w.name.as_str())
        .unwrap_or("");
    let target_mon = target.monitor;

    let mut out = Vec::new();
    for c in clients.iter().rev() {
        if !c.mapped || c.hidden || c.address.is_empty() {
            continue;
        }
        if c.address.eq_ignore_ascii_case(fs_window_id) {
            continue;
        }
        if c.fullscreen != 0 || c.pinned {
            continue;
        }
        if !(c.floating || c.allowed_over_fullscreen) {
            continue;
        }
        let same_ws = match (target_ws_id, c.workspace.as_ref().and_then(|w| w.id)) {
            (Some(a), Some(b)) => a == b,
            _ => {
                let c_name = c.workspace.as_ref().map(|w| w.name.as_str()).unwrap_or("");
                if !target_ws_name.is_empty() && !c_name.is_empty() {
                    target_ws_name == c_name
                } else {
                    c.monitor == target_mon
                }
            }
        };
        if same_ws {
            out.push(c.address.clone());
        }
    }
    out
}

impl HyprlandBackend {
    fn lower_windows_over_fullscreen_in(&self, clients: &[HyprClient], fs_window_id: &str) {
        let to_lower = select_windows_over_fullscreen(clients, fs_window_id);
        if to_lower.is_empty() {
            return;
        }
        let lua = to_lower
            .iter()
            .map(|addr| {
                let esc = escape_lua_single(addr);
                format!("hl.dispatch(hl.dsp.window.alter_zorder({{ mode = 'bottom', window = 'address:{esc}' }}))")
            })
            .collect::<Vec<_>>()
            .join("; ");
        let _ = self.exec_lua(&lua);
    }

    fn has_hyprbars_loaded(&self) -> bool {
        self.hypr_cmd("j/plugins")
            .map(|raw| raw.to_ascii_lowercase().contains("hyprbars"))
            .unwrap_or(false)
    }
}

impl CompositorBackend for HyprlandBackend {
    fn name(&self) -> &'static str {
        "hyprland"
    }

    fn titlebar_inset_for_window(&self, _win: &WindowInfo) -> i32 {
        if !self.has_hyprbars_loaded() {
            return 0;
        }
        if let Ok(raw) = self.hypr_cmd("j/getoption plugin:hyprbars:bar_height") {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(h) = val.get("int").and_then(serde_json::Value::as_i64) {
                    if h > 0 {
                        return h as i32;
                    }
                }
            }
        }
        28
    }

    fn hide_special_minimized(&self) {
        let lua = "local sp = hl.get_active_special_workspace(); if sp and sp.name == 'special:minimized' then hl.dispatch(hl.dsp.workspace.toggle_special('minimized')) end";
        let _ = self.exec_lua(lua);
    }

    fn restore_minimized_window(&self, id: &str, target_workspace: &str) -> Result<(), String> {
        self.move_window_to_workspace(id, target_workspace, true)?;
        let _ = self.switch_workspace(target_workspace);
        self.hide_special_minimized();
        self.focus_window(id)?;
        Ok(())
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        self.cached_monitors_raw()
            .into_iter()
            .map(|m| MonitorInfo {
                name: m.name,
                x: m.x,
                y: m.y,
                width: m.width,
                height: m.height,
                scale: m.scale,
                reserved: m.reserved,
                focused: m.focused,
            })
            .collect()
    }

    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        let active_ids: Vec<i64> = self
            .cached_monitors_raw()
            .into_iter()
            .filter_map(|m| m.active_workspace.and_then(|w| w.id))
            .collect();

        let Ok(raw) = self.hypr_cmd("j/workspaces") else {
            return Vec::new();
        };
        let Ok(mut list) = serde_json::from_str::<Vec<HyprWorkspace>>(&raw) else {
            return Vec::new();
        };
        list.retain(|w| {
            w.ws_type != "special"
                && !w.name.starts_with("special:")
                && w.id.map(|id| id >= 0).unwrap_or(false)
        });
        list.sort_by_key(|w| (w.id.unwrap_or(i64::MAX), w.name.clone()));
        list.into_iter()
            .map(|w| {
                let id_num = w.id.unwrap_or(0);
                WorkspaceInfo {
                    id: id_num.to_string(),
                    name: w.name,
                    active: active_ids.contains(&id_num),
                }
            })
            .collect()
    }

    fn windows(&self) -> Vec<WindowInfo> {
        let mon_map = self.monitor_names_by_id();
        let Ok(raw) = self.hypr_cmd("j/clients") else {
            return Vec::new();
        };
        let Ok(mut list) = serde_json::from_str::<Vec<HyprClient>>(&raw) else {
            return Vec::new();
        };
        list.retain(|c| {
            if !c.mapped || c.hidden || c.address.is_empty() {
                return false;
            }
            if let Some(ws) = &c.workspace {
                if ws.name.starts_with("special:") && !ws.name.contains("minimized") {
                    return false;
                }
                if ws.id.map(|id| id < 0).unwrap_or(false) && !ws.name.contains("minimized") {
                    return false;
                }
            }
            true
        });
        // Sort by focus history so most recently used windows appear first.
        list.sort_by_key(|c| c.focus_history_id);
        list.into_iter()
            .map(|c| {
                let (ws_id, minimized) = match c.workspace {
                    Some(w) => {
                        let is_min = w.name.contains("minimized");
                        let id_str =
                            w.id.map(|id| id.to_string())
                                .unwrap_or_else(|| w.name.clone());
                        (id_str, is_min)
                    }
                    None => (String::new(), false),
                };
                let monitor = mon_map.get(&c.monitor).cloned().unwrap_or_default();
                let stable_id = if c.stable_id.is_empty() {
                    None
                } else {
                    Some(c.stable_id)
                };
                WindowInfo {
                    id: c.address,
                    stable_id,
                    title: if c.title.is_empty() {
                        c.class.clone()
                    } else {
                        c.title
                    },
                    app_id: c.class,
                    workspace_id: ws_id,
                    monitor,
                    x: c.at[0],
                    y: c.at[1],
                    width: c.size[0],
                    height: c.size[1],
                    floating: c.floating,
                    focused: c.focus_history_id == 0 && !minimized,
                    minimized,
                    fullscreen: c.fullscreen != 0,
                }
            })
            .collect()
    }

    fn focus_window(&self, id: &str) -> Result<(), String> {
        let esc = escape_lua_single(id);
        let clients = self.clients_raw();
        let is_fs = clients
            .iter()
            .any(|c| c.address.eq_ignore_ascii_case(id) && c.fullscreen != 0);
        if is_fs {
            self.lower_windows_over_fullscreen_in(&clients, id);
            let lua = format!("hl.dispatch(hl.dsp.focus({{ window = 'address:{esc}' }}))");
            return self.exec_lua(&lua);
        }
        let lua = format!(
            "hl.dispatch(hl.dsp.focus({{ window = 'address:{esc}' }})); hl.dispatch(hl.dsp.window.alter_zorder({{ mode = 'top', window = 'address:{esc}' }})); hl.dispatch(hl.dsp.window.bring_to_top())"
        );
        self.exec_lua(&lua)
    }

    fn lower_windows_over_fullscreen(&self, fs_window_id: &str) {
        let clients = self.clients_raw();
        self.lower_windows_over_fullscreen_in(&clients, fs_window_id);
    }

    fn release_active_xwayland_modifiers(&self) {
        let Ok(raw) = self.hypr_cmd("j/activewindow") else {
            return;
        };
        let Some(addr) = active_xwayland_window_address(&raw) else {
            return;
        };
        let _ = self.exec_lua(&build_release_modifiers_lua(&addr));
    }

    fn close_window(&self, id: &str) -> Result<(), String> {
        let esc = escape_lua_single(id);
        let lua = format!("hl.dispatch(hl.dsp.window.close({{ window = 'address:{esc}' }}))");
        self.exec_lua(&lua)
    }

    fn switch_workspace(&self, id: &str) -> Result<(), String> {
        let target =
            if id.parse::<i64>().is_ok() || id.starts_with("name:") || id.starts_with("special") {
                id.to_string()
            } else {
                format!("name:{id}")
            };
        let esc = escape_lua_single(&target);
        let lua = format!("hl.dispatch(hl.dsp.focus({{ workspace = '{esc}' }}))");
        self.exec_lua(&lua)
    }

    fn move_window_to_workspace(
        &self,
        id: &str,
        workspace: &str,
        silent: bool,
    ) -> Result<(), String> {
        let esc_id = escape_lua_single(id);
        let target = if workspace.parse::<i64>().is_ok()
            || workspace.starts_with("name:")
            || workspace.starts_with("special")
        {
            workspace.to_string()
        } else {
            format!("name:{workspace}")
        };
        let esc_ws = escape_lua_single(&target);
        let follow = if silent { "false" } else { "true" };
        let lua = format!(
            "hl.dispatch(hl.dsp.window.move({{ workspace = '{esc_ws}', follow = {follow}, window = 'address:{esc_id}' }}))"
        );
        self.exec_lua(&lua)
    }

    fn set_window_floating(&self, id: &str, floating: bool) -> Result<(), String> {
        let esc_id = escape_lua_single(id);
        let action = if floating { "enable" } else { "disable" };
        let lua = format!(
            "hl.dispatch(hl.dsp.window.float({{ action = '{action}', window = 'address:{esc_id}' }}))"
        );
        self.exec_lua(&lua)
    }

    fn set_window_geometry(&self, id: &str, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
        let esc_id = escape_lua_single(id);
        let cw = w.max(120);
        let ch = h.max(80);
        let lua_resize = format!(
            "hl.dispatch(hl.dsp.window.resize({{ x = {cw}, y = {ch}, relative = false, window = 'address:{esc_id}' }}))"
        );
        self.exec_lua(&lua_resize)?;

        let lua_move = format!(
            "hl.dispatch(hl.dsp.window.move({{ x = {x}, y = {y}, relative = false, window = 'address:{esc_id}' }}))"
        );
        self.exec_lua(&lua_move)
    }

    fn bring_window_to_top(&self, id: &str) -> Result<(), String> {
        let esc = escape_lua_single(id);
        let lua = format!(
            "hl.dispatch(hl.dsp.window.alter_zorder({{ mode = 'top', window = 'address:{esc}' }})); hl.dispatch(hl.dsp.window.bring_to_top())"
        );
        self.exec_lua(&lua)
    }

    fn cursor_pos(&self) -> Option<(i32, i32)> {
        let raw = self.hypr_cmd("j/cursorpos").ok()?;
        let pos: HyprCursorPos = serde_json::from_str(&raw).ok()?;
        Some((pos.x, pos.y))
    }

    fn get_zoom(&self) -> Option<f64> {
        let raw = self.hypr_cmd("j/getoption cursor:zoom_factor").ok()?;
        let opt: HyprOption = serde_json::from_str(&raw).ok()?;
        if opt.float.is_finite() && opt.float >= 1.0 {
            Some(opt.float)
        } else {
            None
        }
    }

    fn set_zoom(&self, factor: f64) -> Result<(), String> {
        let clamped = factor.max(1.0);
        let lua = format!("hl.config({{ cursor = {{ zoom_factor = {clamped:.4} }} }})");
        self.exec_lua(&lua)
    }
}

fn escape_lua_single(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_floating_windows_over_fullscreen_in_reverse_order() {
        let raw = r#"[
            {"address":"0xfs","mapped":true,"hidden":false,"floating":true,"pinned":false,"fullscreen":2,"allowedOverFullscreen":true,"monitor":0,"workspace":{"id":1,"name":"1"}},
            {"address":"0xbot","mapped":true,"hidden":false,"floating":true,"pinned":false,"fullscreen":0,"allowedOverFullscreen":false,"monitor":0,"workspace":{"id":1,"name":"1"}},
            {"address":"0xtop","mapped":true,"hidden":false,"floating":false,"pinned":false,"fullscreen":0,"allowedOverFullscreen":true,"monitor":0,"workspace":{"id":1,"name":"1"}},
            {"address":"0xpin","mapped":true,"hidden":false,"floating":true,"pinned":true,"fullscreen":0,"allowedOverFullscreen":true,"monitor":0,"workspace":{"id":1,"name":"1"}},
            {"address":"0xws2","mapped":true,"hidden":false,"floating":true,"pinned":false,"fullscreen":0,"allowedOverFullscreen":true,"monitor":0,"workspace":{"id":2,"name":"2"}}
        ]"#;
        let clients: Vec<HyprClient> = serde_json::from_str(raw).unwrap();
        assert_eq!(
            select_windows_over_fullscreen(&clients, "0xFS"),
            vec!["0xtop".to_string(), "0xbot".to_string()]
        );
        assert!(select_windows_over_fullscreen(&clients, "0xbot").is_empty());
    }

    #[test]
    fn extracts_active_xwayland_window_address_and_ignores_wayland_or_empty() {
        assert_eq!(
            active_xwayland_window_address(
                r#"{"address":"0x123","mapped":true,"hidden":false,"xwayland":true}"#
            )
            .as_deref(),
            Some("0x123")
        );
        assert_eq!(
            active_xwayland_window_address(
                r#"{"address":"0x123","mapped":true,"hidden":false,"xwayland":false}"#
            ),
            None
        );
        assert_eq!(
            active_xwayland_window_address(
                r#"{"address":"0x123","mapped":true,"hidden":true,"xwayland":true}"#
            ),
            None
        );
        assert_eq!(
            active_xwayland_window_address(
                r#"{"address":"0x123","mapped":false,"hidden":false,"xwayland":true}"#
            ),
            None
        );
        assert_eq!(active_xwayland_window_address("{}"), None);
    }

    #[test]
    fn builds_release_modifiers_lua_in_safe_order() {
        let lua = build_release_modifiers_lua("0xabc");
        assert!(lua.contains("hl.dsp.send_key_state"));
        assert!(lua.contains("mods = ''"));
        assert!(lua.contains("state = 'up'"));
        assert!(lua.contains("window = 'address:0xabc'"));
        for key in XWAYLAND_MODIFIER_KEYS {
            assert!(lua.contains(&format!("'{key}'")), "missing {key} in {lua}");
        }
        let super_pos = lua.find("'Super_L'").unwrap();
        let shift_pos = lua.find("'Shift_L'").unwrap();
        assert!(super_pos < shift_pos);
    }
}
