pub mod hyprland;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub reserved: [i32; 4], // [left, top, right, bottom]
    pub scale: f64,
    pub focused: bool,
}

impl MonitorInfo {
    pub fn work_area(&self) -> (i32, i32, i32, i32) {
        let [l, t, r, b] = self.reserved;
        let wx = self.x + l.max(0);
        let wy = self.y + t.max(0);
        let ww = (self.width - l.max(0) - r.max(0)).max(200);
        let wh = (self.height - t.max(0) - b.max(0)).max(150);
        (wx, wy, ww, wh)
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
    pub monitor: String,
    pub active: bool,
    pub window_count: usize,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct WindowInfo {
    pub id: String,
    pub stable_id: Option<String>,
    pub title: String,
    pub app_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub monitor: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub floating: bool,
    pub focused: bool,
    pub minimized: bool,
    pub fullscreen: bool,
    pub pid: i32,
}

pub trait CompositorBackend {
    fn name(&self) -> &'static str;
    fn titlebar_inset_for_window(&self, _win: &WindowInfo) -> i32 {
        0
    }
    fn hide_special_minimized(&self) {}
    fn monitors(&self) -> Vec<MonitorInfo>;
    fn workspaces(&self) -> Vec<WorkspaceInfo>;
    fn windows(&self) -> Vec<WindowInfo>;
    fn active_window(&self) -> Option<WindowInfo> {
        self.windows()
            .into_iter()
            .find(|w| w.focused && !w.minimized)
    }
    fn cursor_pos(&self) -> Option<(i32, i32)> {
        None
    }
    fn focus_window(&self, id: &str) -> Result<(), String>;
    fn close_window(&self, id: &str) -> Result<(), String>;
    fn switch_workspace(&self, id: &str) -> Result<(), String>;
    fn move_window_to_workspace(
        &self,
        _id: &str,
        _workspace: &str,
        _silent: bool,
    ) -> Result<(), String> {
        Err("moving windows between workspaces is not supported on this backend".to_string())
    }
    fn set_window_floating(&self, _id: &str, _floating: bool) -> Result<(), String> {
        Err("setting floating state is not supported on this backend".to_string())
    }
    fn set_window_geometry(
        &self,
        _id: &str,
        _x: i32,
        _y: i32,
        _w: i32,
        _h: i32,
    ) -> Result<(), String> {
        Err("setting window geometry is not supported on this backend".to_string())
    }
    fn bring_window_to_top(&self, id: &str) -> Result<(), String> {
        self.focus_window(id)
    }
    fn lower_windows_over_fullscreen(&self, _fs_window_id: &str) {}
    fn restore_minimized_window(&self, id: &str, target_workspace: &str) -> Result<(), String> {
        self.move_window_to_workspace(id, target_workspace, true)?;
        self.focus_window(id)?;
        let _ = self.bring_window_to_top(id);
        Ok(())
    }
    fn get_zoom(&self) -> Option<f64>;
    /// Returns `Ok(true)` if zoom was applied natively by the compositor,
    /// or `Ok(false)` if the caller should use the built-in Wayland magnifier fallback.
    fn set_zoom(&self, factor: f64) -> Result<bool, String>;
}

pub fn detect_backend() -> Box<dyn CompositorBackend> {
    Box::new(
        hyprland::HyprlandBackend::detect()
            .unwrap_or_else(hyprland::HyprlandBackend::fallback_unconnected),
    )
}
