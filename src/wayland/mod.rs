pub mod capture;
pub mod clipboard;
pub mod keyboard;
pub mod shm;

mod capture_ctrl;
mod dispatch;
mod dock_ctrl;
mod surface;
mod wpe_ctrl;

use surface::{
    ActiveMode, CallbackKind, ExtCapJob, ExtToplevelEntry, FracScaleTarget, LayerSurfaceBuf,
    OutputEntry, PointerSurface,
};

use crate::apps::icons::{IconCache, PrewarmedIcons};
use crate::apps::{launch_app, AppRegistry, DesktopApp};
use crate::compositor::{
    detect_backend, CompositorBackend, MonitorInfo, WindowInfo, WorkspaceInfo,
};
use crate::config::{Config, SwitcherHoldMod};
use crate::ipc::{
    bind_listener, read_command, write_response, IpcCommand, IpcResponse, WindowAction,
};
use crate::ocr::{notify_ocr, run_ocr};
use crate::ui::dock::{DockHit, DockItem, DockState};
use crate::ui::draw::{render_snap_preview, TextRenderer};
use crate::ui::overview::{
    build_overview_bg_pixmap, ease_out_cubic, ease_out_quart, ease_out_quint, DraggedWindow,
    HitTarget, OpenFolderKind, OverlayViewMode, OverviewState, OverviewWindow, RectF, RootGridItem,
};
use crate::ui::screenshot::{ScreenshotState, ScreenshotTool, ToolbarHit};
use crate::ui::settings::{
    format_slider_val, slider_value_at_x, SettingsHit, SettingsState, SettingsTab, WpeSliderDrag,
    WpeSubView,
};
use crate::ui::switcher::{SwitcherHit, SwitcherState, SwitcherWindow};
use crate::ui::wallpaper::{PrewarmedWallpaper, WallpaperCache};
use crate::wayland::capture::{
    convert_shm_to_pixmap, convert_shm_to_pixmap_scaled, crop_pixmap, encode_png_opaque,
    notify_screenshot, pick_preferred_shm_format, save_screenshot_file,
};
use crate::wayland::clipboard::ClipboardData;
use crate::wayland::keyboard::{KeyAction, KeyboardState};
use crate::wayland::shm::{BufferSlot, DamageRect, DoubleBuffer, ShmBuffer};
use crate::windows::{
    compute_target_geom, detect_edge_snap_zone, work_area_for_window, SnapState, WindowManagerState,
};
use crate::zoom::ZoomController;

use rustix::event::{poll, PollFd, PollFlags};
use rustix::fd::BorrowedFd;
use serde_json::json;
use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};
use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};

use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region,
    wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
    ext_data_control_source_v1,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1,
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
    ext_output_image_capture_source_manager_v1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1,
    ext_image_copy_capture_session_v1,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

type CachedOverviewBg = (u32, u32, crate::ui::theme::SystemPalette, u64, Pixmap);

struct PrewarmResult {
    wallpaper: Option<PrewarmedWallpaper>,
    icons: PrewarmedIcons,
}

struct AppState {
    config: Config,
    compositor_backend: Box<dyn CompositorBackend>,
    wm: WindowManagerState,
    zoom: ZoomController,
    apps: AppRegistry,
    icons: IconCache,
    wallpaper_cache: WallpaperCache,
    text: TextRenderer,

    // Wayland globals
    conn: Option<Connection>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard_obj: Option<wl_keyboard::WlKeyboard>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    cursor_shape_mgr: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_shape_dev: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    frac_scale_mgr: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,

    ext_toplevel_list: Option<ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1>,

    ext_copy_mgr: Option<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1>,
    ext_out_src_mgr:
        Option<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1>,
    ext_top_src_mgr: Option<
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    >,

    ext_data_mgr: Option<ext_data_control_manager_v1::ExtDataControlManagerV1>,
    ext_data_dev: Option<ext_data_control_device_v1::ExtDataControlDeviceV1>,

    // Tracked protocol state
    outputs: Vec<OutputEntry>,
    ext_toplevels: Vec<ExtToplevelEntry>,
    ext_caps: HashMap<u64, ExtCapJob>,
    next_cap_id: u64,
    thumb_cache: HashMap<String, Pixmap>,
    async_cap_map: HashMap<u64, String>,
    async_cap_deadline: Option<Instant>,

    // Input & clipboard
    kb: KeyboardState,
    pointer_x: f32,
    pointer_y: f32,
    pointer_enter_serial: u32,
    pointer_active: bool,
    clipboard: ClipboardData,
    clip_source: Option<ext_data_control_source_v1::ExtDataControlSourceV1>,

    // Active overlay & animation state
    overlay: Option<LayerSurfaceBuf>,
    active_mode: ActiveMode,
    pointer_surface: PointerSurface,
    snap_preview: Option<LayerSurfaceBuf>,
    dock_surf: Option<LayerSurfaceBuf>,
    dock_state: DockState,
    dock_dirty: bool,
    dock_cycle_idx: HashMap<String, usize>,
    dock_progress: f32,
    dock_anim_from: f32,
    dock_target: f32,
    dock_anim_start: Option<Instant>,
    dock_hide_at: Option<Instant>,
    dock_hovered: bool,
    dock_over_fullscreen: bool,
    dock_needs_render: bool,
    dock_drag_suppressed: bool,
    dock_anim_cache: Option<Pixmap>,
    dock_last_sig: u64,
    external_drag_zone: Option<SnapState>,
    pending_open_apps: bool,
    pending_open_settings: bool,
    hypr_events: Option<UnixStream>,
    hypr_event_buf: String,
    last_active_hypr_addr: Option<String>,
    reusable_overlay_buffers: Option<DoubleBuffer>,
    reusable_overlay_scratch: Option<Pixmap>,
    reusable_overview_bg: Option<CachedOverviewBg>,
    reusable_overview_stage: Option<Pixmap>,
    prewarm_rx: Option<std::sync::mpsc::Receiver<PrewarmResult>>,
    needs_redraw: bool,
    overlay_full_damage: bool,
    caret_only_redraw: bool,
    pending_stage_refresh: bool,
    last_stage_flush: Option<Instant>,
    last_overlay_panel_rect: Option<RectF>,
    anim_start: Option<Instant>,
    ws_anim_start: Option<Instant>,
    last_ws_wheel: Option<Instant>,
    last_caret_toggle: Instant,
    last_super_dedup: Option<Instant>,
    last_switcher_commit: Option<Instant>,
    pending_activate: Option<(WindowInfo, String)>,
    pending_actions: Vec<KeyAction>,
    wpe_steam_config_path: Option<std::path::PathBuf>,
    wpe_cfg_sig: Option<(std::time::SystemTime, u64, u64)>,
    last_wpe_check: Option<Instant>,
    wpe_worker_tx: Option<std::sync::mpsc::Sender<wpe_ctrl::WpeWorkerCmd>>,
    wpe_worker_ev_tx: Option<std::sync::mpsc::Sender<wpe_ctrl::WpeWorkerEvent>>,
    wpe_worker_rx: Option<std::sync::mpsc::Receiver<wpe_ctrl::WpeWorkerEvent>>,
    wpe_apply_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    wpe_child_pid: Option<u32>,
    wpe_busy: bool,
    wpe_scanning: bool,
    wpe_pending_apply_at: Option<Instant>,
    wpe_engine_installed: bool,
    wpe_policy_state: crate::config::WpePlaybackAction,
    wpe_policy_reason: Option<&'static str>,
    wpe_policy_dirty: bool,
    wpe_policy_pending: Option<(crate::config::WpePlaybackAction, Option<&'static str>, Instant)>,
    wpe_last_battery_check: Option<(Instant, bool)>,
    wpe_workshop_sig: u64,
    last_workshop_check: Option<Instant>,
    wpe_items_cache: Vec<crate::wallpaper_engine::WpeItem>,
    wpe_thumbs: HashMap<String, Pixmap>,
    quit_requested: bool,
}

impl AppState {
    fn new(mut config: Config) -> Self {
        crate::i18n::set_language(&config.language);
        let compositor_backend = detect_backend();
        let wm = WindowManagerState::new(config.snap_gap);
        let mut zoom = ZoomController::new(config.zoom_step, config.zoom_max);
        zoom.sync_from(compositor_backend.as_ref());
        let apps = AppRegistry::new();
        if !config.dock_pinned_initialized && config.pinned_apps.is_empty() {
            let candidates = [
                "Alacritty",
                "kitty",
                "foot",
                "konsole",
                "org.kde.dolphin",
                "thunar",
                "nautilus",
                "firefox",
                "brave-browser",
                "chromium",
                "org.cachyos.hello",
            ];
            for cand in candidates {
                if config.pinned_apps.len() >= 4 {
                    break;
                }
                if let Some(app) = apps.find_by_id(cand) {
                    if !config.is_pinned(&app.desktop_id) {
                        config.pinned_apps.push(app.desktop_id.clone());
                    }
                }
            }
        }
        let initial_dock = if config.dock_autohide { 0.0 } else { 1.0 };
        let wallpaper_cache = WallpaperCache::new(config.wallpaper_path.clone());
        Self {
            config,
            compositor_backend,
            wm,
            zoom,
            apps,
            icons: IconCache::new(),
            wallpaper_cache,
            text: TextRenderer::new(),
            conn: None,
            compositor: None,
            shm: None,
            seat: None,
            pointer: None,
            keyboard_obj: None,
            layer_shell: None,
            cursor_shape_mgr: None,
            cursor_shape_dev: None,
            viewporter: None,
            frac_scale_mgr: None,
            ext_toplevel_list: None,
            ext_copy_mgr: None,
            ext_out_src_mgr: None,
            ext_top_src_mgr: None,
            ext_data_mgr: None,
            ext_data_dev: None,
            outputs: Vec::new(),
            ext_toplevels: Vec::new(),
            ext_caps: HashMap::new(),
            next_cap_id: 1,
            thumb_cache: HashMap::new(),
            async_cap_map: HashMap::new(),
            async_cap_deadline: None,
            kb: KeyboardState::new(),
            pointer_x: 0.0,
            pointer_y: 0.0,
            pointer_enter_serial: 0,
            pointer_active: false,
            clipboard: ClipboardData::default(),
            clip_source: None,
            overlay: None,
            active_mode: ActiveMode::None,
            pointer_surface: PointerSurface::None,
            snap_preview: None,
            dock_surf: None,
            dock_state: DockState::new(),
            dock_dirty: true,
            dock_cycle_idx: HashMap::new(),
            dock_progress: initial_dock,
            dock_anim_from: initial_dock,
            dock_target: initial_dock,
            dock_anim_start: None,
            dock_hide_at: None,
            dock_hovered: false,
            dock_over_fullscreen: false,
            dock_needs_render: false,
            dock_drag_suppressed: false,
            dock_anim_cache: None,
            dock_last_sig: 0,
            external_drag_zone: None,
            pending_open_apps: false,
            pending_open_settings: false,
            hypr_events: open_hypr_socket2(),
            hypr_event_buf: String::new(),
            last_active_hypr_addr: None,
            reusable_overlay_buffers: None,
            reusable_overlay_scratch: None,
            reusable_overview_bg: None,
            reusable_overview_stage: None,
            prewarm_rx: None,
            needs_redraw: false,
            overlay_full_damage: true,
            caret_only_redraw: false,
            pending_stage_refresh: false,
            last_stage_flush: None,
            last_overlay_panel_rect: None,
            anim_start: None,
            ws_anim_start: None,
            last_ws_wheel: None,
            last_caret_toggle: Instant::now(),
            last_super_dedup: None,
            last_switcher_commit: None,
            pending_activate: None,
            pending_actions: Vec::new(),
            wpe_steam_config_path: crate::wallpaper_engine::steam_wpe_config_path(),
            wpe_cfg_sig: None,
            last_wpe_check: None,
            wpe_worker_tx: None,
            wpe_worker_ev_tx: None,
            wpe_worker_rx: None,
            wpe_apply_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            wpe_child_pid: None,
            wpe_busy: false,
            wpe_scanning: false,
            wpe_pending_apply_at: None,
            wpe_engine_installed: false,
            wpe_policy_state: crate::config::WpePlaybackAction::KeepRunning,
            wpe_policy_reason: None,
            wpe_policy_dirty: true,
            wpe_policy_pending: None,
            wpe_last_battery_check: None,
            wpe_workshop_sig: 0,
            last_workshop_check: None,
            wpe_items_cache: Vec::new(),
            wpe_thumbs: HashMap::new(),
            quit_requested: false,
        }
    }

    fn mode_name(&self) -> &'static str {
        match &self.active_mode {
            ActiveMode::None => "idle",
            ActiveMode::Overview(o) => match o.mode {
                OverlayViewMode::Overview => "overview",
                OverlayViewMode::AppGrid => "apps",
            },
            ActiveMode::Switcher(_) => "switcher",
            ActiveMode::Settings(_) => "settings",
            ActiveMode::Screenshot(_) => "screenshot",
        }
    }

    fn ensure_data_devices(&mut self, qh: &QueueHandle<Self>) {
        if let (Some(mgr), Some(seat)) = (&self.ext_data_mgr, &self.seat) {
            if self.ext_data_dev.is_none() {
                self.ext_data_dev = Some(mgr.get_data_device(seat, qh, ()));
            }
        }
    }

    fn active_output_index(&self) -> Option<usize> {
        if self.outputs.is_empty() {
            return None;
        }
        if self.outputs.len() == 1 {
            return Some(0);
        }
        let monitors = self.compositor_backend.monitors();
        if let Some(focused) = monitors.iter().find(|m| m.focused) {
            if let Some(idx) = self.outputs.iter().position(|o| o.name == focused.name) {
                return Some(idx);
            }
        }
        Some(0)
    }

    fn current_windows(&self) -> Vec<WindowInfo> {
        self.compositor_backend.windows()
    }

    fn current_workspaces(&self, _windows: &[WindowInfo]) -> Vec<WorkspaceInfo> {
        self.compositor_backend.workspaces()
    }

    fn focus_window(&self, win: &WindowInfo) -> Result<(), String> {
        self.compositor_backend.focus_window(&win.id)
    }

    fn close_window(&self, win: &WindowInfo) -> Result<(), String> {
        self.compositor_backend.close_window(&win.id)
    }

    fn switch_workspace(&self, ws_id: &str) -> Result<(), String> {
        self.compositor_backend.switch_workspace(ws_id)
    }

    fn set_cursor_shape(&self, shape: wp_cursor_shape_device_v1::Shape) {
        if self.pointer_active {
            if let Some(dev) = &self.cursor_shape_dev {
                dev.set_shape(self.pointer_enter_serial, shape);
            }
        }
    }

    fn close_overlay(&mut self) {
        self.cancel_async_toplevel_captures();
        self.kb.clear_held();
        let prev_mode = std::mem::replace(&mut self.active_mode, ActiveMode::None);
        if let ActiveMode::Overview(mut ov) = prev_mode {
            let (bg, stage) = ov.take_reusable_caches();
            if let Some(bg_pm) = bg {
                self.reusable_overview_bg = Some((
                    bg_pm.width(),
                    bg_pm.height(),
                    crate::ui::theme::current(),
                    self.wallpaper_cache.generation(),
                    bg_pm,
                ));
            }
            if stage.is_some() {
                self.reusable_overview_stage = stage;
            }
        }
        self.anim_start = None;
        self.ws_anim_start = None;
        self.needs_redraw = false;
        self.overlay_full_damage = true;
        self.caret_only_redraw = false;
        self.pending_stage_refresh = false;
        self.last_overlay_panel_rect = None;
        if let Some(ov) = self.overlay.take() {
            let (bufs, scratch) = ov.into_reusable();
            self.reusable_overlay_buffers = Some(bufs);
            self.reusable_overlay_scratch = scratch;
        }
        self.pointer_surface = PointerSurface::None;
        self.dock_dirty = true;
        self.wpe_policy_dirty = true;
    }

    fn poll_hypr_events(&mut self) {
        let Some(stream) = self.hypr_events.as_mut() else {
            return;
        };
        let mut buf = [0u8; 4096];
        let mut closed_ids: Vec<String> = Vec::new();
        let mut urgent_addrs: Vec<String> = Vec::new();
        let mut activated_addr: Option<Option<String>> = None;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    self.hypr_events = None;
                    break;
                }
                Ok(n) => {
                    self.hypr_event_buf
                        .push_str(&String::from_utf8_lossy(&buf[..n]));
                    while let Some(pos) = self.hypr_event_buf.find('\n') {
                        let line = self.hypr_event_buf[..pos].to_string();
                        self.hypr_event_buf.drain(..=pos);
                        if let Some(raw_addr) = line.strip_prefix("closewindow>>") {
                            let addr = raw_addr.trim();
                            if !addr.is_empty() {
                                let norm = if addr.starts_with("0x") {
                                    addr.to_string()
                                } else {
                                    format!("0x{addr}")
                                };
                                closed_ids.push(norm);
                            }
                        }
                        if let Some(raw_addr) = line.strip_prefix("urgent>>") {
                            let addr = raw_addr.trim();
                            if !addr.is_empty() {
                                let norm = if addr.starts_with("0x") {
                                    addr.to_string()
                                } else {
                                    format!("0x{addr}")
                                };
                                urgent_addrs.push(norm);
                            }
                        }
                        if let Some(raw_addr) = line.strip_prefix("activewindowv2>>") {
                            let addr = raw_addr.trim();
                            if addr.is_empty() {
                                activated_addr = Some(None);
                            } else {
                                let norm = if addr.starts_with("0x") {
                                    addr.to_string()
                                } else {
                                    format!("0x{addr}")
                                };
                                activated_addr = Some(Some(norm));
                            }
                        }
                        if line.starts_with("configreloaded>>") {
                            crate::ui::theme::invalidate_theme_cache();
                        }
                        if is_dock_sync_event(&line) {
                            self.dock_dirty = true;
                            self.wpe_policy_dirty = true;
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.hypr_events = None;
                    break;
                }
            }
        }
        for id in closed_ids {
            self.on_window_closed_external(&id);
        }
        if self.config.focus_on_activate
            && !urgent_addrs.is_empty()
            && matches!(self.active_mode, ActiveMode::None)
        {
            let wins = self.current_windows();
            let active_ws = self
                .current_workspaces(&wins)
                .into_iter()
                .find(|w| w.active)
                .map(|w| w.id)
                .unwrap_or_else(|| "1".to_string());
            for addr in urgent_addrs {
                if let Some(win) = wins.iter().find(|w| w.id.eq_ignore_ascii_case(&addr)) {
                    if win.minimized {
                        let fallback_ws = self
                            .wm
                            .origin_workspace(&win.id)
                            .map(String::from)
                            .unwrap_or_else(|| active_ws.clone());
                        let _ = self.wm.restore_if_minimized(
                            self.compositor_backend.as_ref(),
                            win,
                            &fallback_ws,
                        );
                    } else {
                        let _ = self.compositor_backend.focus_window(&win.id);
                    }
                    self.last_active_hypr_addr = Some(win.id.clone());
                }
            }
        }
        match activated_addr {
            Some(Some(addr)) => {
                let changed = self.last_active_hypr_addr.as_deref() != Some(addr.as_str());
                self.last_active_hypr_addr = Some(addr.clone());
                if changed
                    && self.config.window_mode == "floating"
                    && matches!(self.active_mode, ActiveMode::None)
                {
                    if let Some(w) = self
                        .compositor_backend
                        .windows()
                        .into_iter()
                        .find(|w| w.id.eq_ignore_ascii_case(&addr))
                    {
                        if w.focused && w.fullscreen {
                            self.compositor_backend.lower_windows_over_fullscreen(&addr);
                        } else if self.config.focus_on_activate
                            && w.focused
                            && w.floating
                            && !w.fullscreen
                        {
                            let _ = self.compositor_backend.bring_window_to_top(&addr);
                        }
                    }
                }
            }
            Some(None) => {
                self.last_active_hypr_addr = None;
            }
            None => {}
        }
    }

    fn open_overlay_surface(
        &mut self,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
        namespace: &str,
        interactivity: zwlr_layer_surface_v1::KeyboardInteractivity,
    ) -> Result<(), String> {
        let had_overlay = self.overlay.is_some();
        if let Some(ov) = self.overlay.take() {
            ov.destroy();
        }
        if !had_overlay && interactivity == zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
        {
            self.compositor_backend.release_active_xwayland_modifiers();
        }
        let compositor = self
            .compositor
            .as_ref()
            .ok_or("wl_compositor unavailable")?
            .clone();
        let layer_shell = self
            .layer_shell
            .as_ref()
            .ok_or("zwlr_layer_shell_v1 unavailable on this compositor")?
            .clone();
        let out_idx = self.active_output_index();
        let wl_out = out_idx.map(|i| self.outputs[i].output.clone());
        let initial_scale = self.effective_output_scale(out_idx);
        let (fallback_w, fallback_h) = out_idx
            .map(|i| {
                let o = &self.outputs[i];
                let sc = o.scale.max(1);
                (
                    (o.width / sc).max(320) as u32,
                    (o.height / sc).max(200) as u32,
                )
            })
            .unwrap_or((1280, 800));
        use zwlr_layer_surface_v1::Anchor;
        let mut surf = LayerSurfaceBuf::create(
            &compositor,
            &layer_shell,
            self.viewporter.as_ref(),
            self.frac_scale_mgr.as_ref(),
            Some(FracScaleTarget::Overlay),
            wl_out.as_ref(),
            zwlr_layer_shell_v1::Layer::Overlay,
            namespace,
            Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            -1,
            interactivity,
            (0, 0),
            None,
            false,
            fallback_w,
            fallback_h,
            initial_scale,
            qh,
        );
        if let Some(bufs) = self.reusable_overlay_buffers.take() {
            surf.attach_reusable(bufs, self.reusable_overlay_scratch.take());
        } else if self.reusable_overlay_scratch.is_some() {
            surf.scratch = self.reusable_overlay_scratch.take();
        }
        self.overlay = Some(surf);
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            let _ = eq.roundtrip(self);
            if self
                .overlay
                .as_ref()
                .map(|o| o.configured || o.closed_by_compositor)
                .unwrap_or(true)
            {
                break;
            }
        }
        Ok(())
    }

    fn open_overview_or_apps(
        &mut self,
        mode: OverlayViewMode,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Result<(), String> {
        crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        self.apps.refresh_if_needed();

        if let ActiveMode::Overview(ov) = &mut self.active_mode {
            if ov.mode != mode {
                ov.mode = mode;
                ov.selected_index = 0;
                ov.scroll_y = 0.0;
                ov.anim_progress = 0.35;
                self.anim_start = Some(
                    Instant::now() - Duration::from_millis((self.config.animation_ms / 3).max(1)),
                );
                self.needs_redraw = true;
            }
            return Ok(());
        }

        let monitor_aspect = if self.outputs.len() == 1 {
            let o = &self.outputs[0];
            o.width.max(1) as f32 / o.height.max(1) as f32
        } else {
            self.compositor_backend
                .monitors()
                .into_iter()
                .find(|m| m.focused)
                .or_else(|| self.compositor_backend.monitors().into_iter().next())
                .map(|m| m.width.max(1) as f32 / m.height.max(1) as f32)
                .or_else(|| {
                    self.active_output_index().map(|i| {
                        let o = &self.outputs[i];
                        o.width.max(1) as f32 / o.height.max(1) as f32
                    })
                })
                .unwrap_or(16.0 / 10.0)
        };

        let raw_windows = self.current_windows();
        let workspaces = self.current_workspaces(&raw_windows);
        let fallback_ws_id = workspaces
            .iter()
            .find(|w| w.active)
            .or_else(|| workspaces.first())
            .map(|w| w.id.clone())
            .unwrap_or_else(|| "1".to_string());
        let has_async_ext = self.ext_copy_mgr.is_some() && self.ext_top_src_mgr.is_some();
        let (overview_windows, blurred_bg, wall_center, wall_dim) = if has_async_ext {
            let (blur, wc, wd) = self.wallpaper_cache.get_overview_assets(monitor_aspect);
            let wins: Vec<OverviewWindow> = raw_windows
                .into_iter()
                .map(|win| {
                    let thumb = win
                        .stable_id
                        .as_deref()
                        .and_then(|sid| self.thumb_cache.get(sid).cloned())
                        .or_else(|| self.thumb_cache.get(&win.id).cloned());
                    let display_ws_id = if win.minimized {
                        self.wm
                            .origin_workspace(&win.id)
                            .map(String::from)
                            .unwrap_or_else(|| fallback_ws_id.clone())
                    } else if !win.workspace_id.is_empty() {
                        win.workspace_id.clone()
                    } else {
                        fallback_ws_id.clone()
                    };
                    let icon_name = self
                        .apps
                        .icon_name_for_window(&win.app_id)
                        .map(String::from);
                    OverviewWindow {
                        info: win,
                        thumbnail: thumb,
                        icon_name,
                        display_ws_id,
                    }
                })
                .collect();
            (wins, blur, wc, wd)
        } else {
            let backdrop = self.capture_active_output(qh, eq, 300);
            let snapshots = self.collect_window_snapshots(
                mode == OverlayViewMode::Overview,
                backdrop.as_ref(),
                &workspaces,
                raw_windows,
                qh,
                eq,
            );
            let wins: Vec<OverviewWindow> = snapshots
                .into_iter()
                .map(|s| OverviewWindow {
                    info: s.info,
                    thumbnail: s.thumbnail,
                    icon_name: s.icon_name,
                    display_ws_id: s.display_ws_id,
                })
                .collect();
            let (blur, wc, wd) = self.wallpaper_cache.get_overview_assets(monitor_aspect);
            (
                wins,
                blur.or_else(|| {
                    backdrop.and_then(|bg| crate::ui::draw::downscale_blur_pixmap(&bg, 14))
                }),
                wc,
                wd,
            )
        };

        self.hide_snap_preview();
        self.hide_dock();
        self.open_overlay_surface(
            qh,
            eq,
            "strawhat-overview",
            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
        )?;
        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Default);
        let mut ov_state = OverviewState::new_with_precomputed(
            mode,
            blurred_bg,
            wall_center,
            wall_dim,
            overview_windows,
            workspaces,
            monitor_aspect,
        );
        let (ov_pw, ov_ph) = self
            .overlay
            .as_ref()
            .map(|o| o.physical_size())
            .unwrap_or((0, 0));
        let cur_pal = crate::ui::theme::current();
        let cur_wgen = self.wallpaper_cache.generation();
        let reusable_bg = self.reusable_overview_bg.take().and_then(|entry| {
            if entry.0 == ov_pw && entry.1 == ov_ph && entry.2 == cur_pal && entry.3 == cur_wgen {
                Some(entry.4)
            } else {
                None
            }
        });
        let reusable_stage = self.reusable_overview_stage.take();
        ov_state.install_reusable_caches(reusable_bg, reusable_stage);
        ov_state.hidden_apps = self.config.hidden_apps.clone();
        ov_state.app_folders = self.config.app_folders.clone();
        let raw_wins_for_dock: Vec<WindowInfo> =
            ov_state.windows.iter().map(|w| w.info.clone()).collect();
        ov_state
            .dock
            .rebuild(&self.config.pinned_apps, &raw_wins_for_dock, &self.apps);
        self.active_mode = ActiveMode::Overview(ov_state);
        self.anim_start = Some(Instant::now());
        self.ws_anim_start = None;
        self.last_caret_toggle = Instant::now();
        self.overlay_full_damage = true;
        self.caret_only_redraw = false;
        self.last_overlay_panel_rect = None;
        self.needs_redraw = true;
        if has_async_ext && mode == OverlayViewMode::Overview {
            self.start_async_toplevel_captures(qh);
        }
        Ok(())
    }

    fn open_settings(
        &mut self,
        tab: Option<&str>,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Result<(), String> {
        crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        self.hide_snap_preview();
        self.hide_dock();
        self.cancel_async_toplevel_captures();
        self.open_overlay_surface(
            qh,
            eq,
            "strawhat-settings",
            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
        )?;
        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Default);
        let mut st = SettingsState::new();
        self.sync_wpe_into_settings(&mut st);
        let mut need_scan = self.wpe_items_cache.is_empty();
        if let Some(t) = tab {
            let target = match t.trim().to_ascii_lowercase().as_str() {
                "shortcuts" | "keys" | "hotkeys" => SettingsTab::Shortcuts,
                "wallpapers" | "wallpaper" | "we" | "wpe" => {
                    need_scan = true;
                    SettingsTab::Wallpapers
                }
                _ => SettingsTab::General,
            };
            st.set_tab(target);
        }
        self.active_mode = ActiveMode::Settings(st);
        self.anim_start = Some(Instant::now());
        self.ws_anim_start = None;
        self.overlay_full_damage = true;
        self.caret_only_redraw = false;
        self.last_overlay_panel_rect = None;
        self.needs_redraw = true;
        if need_scan {
            self.request_wpe_scan(false);
        }
        Ok(())
    }

    pub(super) fn apply_recorded_shortcut(&mut self, id: &str, binding: String) {
        if self.config.shortcuts.set_by_id(id, binding.clone()) {
            let save_res = self.config.save();
            let apply_res = crate::setup::apply_and_reload_config(&self.config);
            if let ActiveMode::Settings(st) = &mut self.active_mode {
                st.cancel_recording();
                match (save_res, apply_res) {
                    (Ok(()), Ok(())) => st.set_status(
                        format!("{}: {binding}", crate::i18n::tr("Сохранено", "Saved")),
                        false,
                    ),
                    (Err(e), _) | (_, Err(e)) => {
                        st.set_status(format!("{}: {e}", crate::i18n::tr("Ошибка", "Error")), true)
                    }
                }
            }
            self.needs_redraw = true;
        }
    }

    fn apply_toggle_setting(&mut self, id: &str) {
        let Some(new_val) = self.config.toggle_by_id(id) else {
            return;
        };
        let save_res = self.config.save();
        let mut apply_res: Result<(), String> = Ok(());
        match id {
            "floating_mode" | "window_titlebar" | "opaque_windows" | "focus_on_activate" => {
                apply_res = crate::setup::apply_and_reload_config(&self.config);
                self.dock_dirty = true;
            }
            "dock_enabled" => {
                self.dock_dirty = true;
            }
            "dock_autohide" => {
                let target = if new_val { 0.0 } else { 1.0 };
                self.dock_anim_start = None;
                self.dock_progress = target;
                self.dock_target = target;
                self.dock_hide_at = None;
                self.dock_dirty = true;
                self.dock_needs_render = true;
            }
            "follow_system_theme" => {
                crate::ui::theme::invalidate_theme_cache();
                crate::ui::theme::refresh_system_theme(new_val);
                self.reusable_overview_bg = None;
                self.dock_dirty = true;
                apply_res = crate::setup::apply_and_reload_config(&self.config);
            }
            "show_notifications" => {}
            _ => {}
        }
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            match (save_res, apply_res) {
                (Ok(()), Ok(())) => {
                    st.set_status(crate::i18n::tr("Сохранено", "Saved"), false);
                }
                (Err(e), _) | (_, Err(e)) => {
                    st.set_status(format!("{}: {e}", crate::i18n::tr("Ошибка", "Error")), true);
                }
            }
        }
        self.needs_redraw = true;
    }

    fn reset_general_to_default(&mut self) {
        self.config.reset_general_defaults();
        crate::i18n::set_language(&self.config.language);
        self.apps.set_lang(crate::i18n::app_lang_code());
        crate::ui::theme::invalidate_theme_cache();
        crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        self.reusable_overview_bg = None;
        let target = if self.config.dock_autohide { 0.0 } else { 1.0 };
        self.dock_anim_start = None;
        self.dock_progress = target;
        self.dock_target = target;
        self.dock_hide_at = None;
        self.dock_dirty = true;
        let save_res = self.config.save();
        let apply_res = crate::setup::apply_and_reload_config(&self.config);
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            match (save_res, apply_res) {
                (Ok(()), Ok(())) => st.set_status(
                    crate::i18n::tr("Сброшено по умолчанию", "Reset to defaults"),
                    false,
                ),
                (Err(e), _) | (_, Err(e)) => {
                    st.set_status(format!("{}: {e}", crate::i18n::tr("Ошибка", "Error")), true)
                }
            }
        }
        self.needs_redraw = true;
    }

    fn stop_wpe_wallpaper(&mut self) {
        self.config.wallpaper_engine.enabled = false;
        let _ = self.config.save();
        self.wallpaper_cache.set_wpe_bg(None);
        self.wallpaper_cache.invalidate();
        self.reusable_overview_bg = None;
        self.request_wpe_stop();
    }

    fn reset_shortcuts_to_default(&mut self) {
        self.config.shortcuts = crate::config::ShortcutsConfig::default();
        let save_res = self.config.save();
        let apply_res = crate::setup::apply_and_reload_config(&self.config);
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.cancel_recording();
            match (save_res, apply_res) {
                (Ok(()), Ok(())) => st.set_status(
                    crate::i18n::tr("Сброшено по умолчанию", "Reset to defaults"),
                    false,
                ),
                (Err(e), _) | (_, Err(e)) => {
                    st.set_status(format!("{}: {e}", crate::i18n::tr("Ошибка", "Error")), true)
                }
            }
        }
        self.needs_redraw = true;
    }

    fn close_selected_in_overlay(&mut self) -> Option<&'static str> {
        match &mut self.active_mode {
            ActiveMode::Switcher(sw) => {
                let win = sw.selected_window()?.info.clone();
                sw.remove_window_by_id(&win.id);
                let empty = sw.windows.is_empty();
                let _ = self.close_window(&win);
                if empty {
                    self.close_overlay();
                } else {
                    self.needs_redraw = true;
                }
                self.dock_dirty = true;
                Some("switcher-closed")
            }
            ActiveMode::Overview(ov)
                if ov.mode == OverlayViewMode::Overview && ov.search_query.trim().is_empty() =>
            {
                let indices = ov.windows_in_workspace(ov.selected_ws_idx);
                if indices.is_empty() {
                    return None;
                }
                let sel = ov.selected_index.min(indices.len() - 1);
                let win = ov.windows[indices[sel]].info.clone();
                ov.remove_window_by_id(&win.id);
                let _ = self.close_window(&win);
                self.needs_redraw = true;
                self.dock_dirty = true;
                Some("overview-closed")
            }
            _ => None,
        }
    }

    pub(super) fn on_window_closed_external(&mut self, id: &str) {
        self.thumb_cache.remove(id);
        let mut close_empty_sw = false;
        match &mut self.active_mode {
            ActiveMode::Switcher(sw) => {
                if sw.remove_window_by_id(id) {
                    if sw.windows.is_empty() {
                        close_empty_sw = true;
                    } else {
                        self.needs_redraw = true;
                    }
                }
            }
            ActiveMode::Overview(ov) => {
                let before = ov.windows.len();
                ov.remove_window_by_id(id);
                if ov.windows.len() != before {
                    self.needs_redraw = true;
                }
            }
            _ => {}
        }
        if close_empty_sw {
            self.close_overlay();
        }
    }

    fn activate_or_launch_app(&mut self, app: &DesktopApp, force_new: bool) {
        if !force_new {
            let did_low = app.desktop_id.to_ascii_lowercase();
            let name_low = app.name.to_ascii_lowercase();
            let bin_low = app.exec_bin.to_ascii_lowercase();
            let all_wins = self.current_windows();
            let mut matches: Vec<WindowInfo> = all_wins
                .into_iter()
                .filter(|w| {
                    if let Some(matched) = self.apps.find_for_window(&w.app_id) {
                        if matched.desktop_id.eq_ignore_ascii_case(&app.desktop_id) {
                            return true;
                        }
                    }
                    let aid = w.app_id.to_ascii_lowercase();
                    !aid.is_empty()
                        && (aid == did_low
                            || aid == name_low
                            || (!bin_low.is_empty() && aid == bin_low))
                })
                .collect();
            if !matches.is_empty() {
                matches.sort_by_key(|w| (w.minimized, !w.focused));
                let win = matches.remove(0);
                let fallback_ws = if win.minimized {
                    self.wm
                        .origin_workspace(&win.id)
                        .map(String::from)
                        .unwrap_or_else(|| "1".to_string())
                } else if !win.workspace_id.is_empty() {
                    win.workspace_id.clone()
                } else {
                    "1".to_string()
                };
                self.close_overlay();
                self.pending_activate = Some((win, fallback_ws));
                return;
            }
        }
        self.close_overlay();
        let _ = launch_app(app);
    }

    fn open_switcher(
        &mut self,
        reverse: bool,
        hold: bool,
        same_app: bool,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Result<(), String> {
        crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        self.apps.refresh_if_needed();

        if let ActiveMode::Switcher(sw) = &mut self.active_mode {
            if sw.same_app == same_app {
                sw.step(reverse);
                self.needs_redraw = true;
                return Ok(());
            }
            self.close_overlay();
        }

        let mut raw_windows = self.current_windows();
        if raw_windows.is_empty() {
            return Ok(());
        }
        if same_app {
            let active = raw_windows
                .iter()
                .find(|w| w.focused && !w.minimized)
                .unwrap_or(&raw_windows[0]);
            let target_desktop = self
                .apps
                .find_for_window(&active.app_id)
                .map(|a| a.desktop_id.to_ascii_lowercase());
            let target_class = active.app_id.to_ascii_lowercase();
            raw_windows.retain(|w| {
                if let Some(ref td) = target_desktop {
                    if let Some(app) = self.apps.find_for_window(&w.app_id) {
                        return app.desktop_id.eq_ignore_ascii_case(td);
                    }
                }
                !target_class.is_empty() && w.app_id.eq_ignore_ascii_case(&target_class)
            });
            if raw_windows.len() <= 1 {
                return Ok(());
            }
        }
        let workspaces = self.current_workspaces(&raw_windows);
        let fallback_ws_id = workspaces
            .iter()
            .find(|w| w.active)
            .or_else(|| workspaces.first())
            .map(|w| w.id.clone())
            .unwrap_or_else(|| "1".to_string());
        let has_async_ext = self.ext_copy_mgr.is_some() && self.ext_top_src_mgr.is_some();
        let sw_windows: Vec<SwitcherWindow> = if has_async_ext {
            raw_windows
                .into_iter()
                .map(|win| {
                    let thumb = win
                        .stable_id
                        .as_deref()
                        .and_then(|sid| self.thumb_cache.get(sid).cloned())
                        .or_else(|| self.thumb_cache.get(&win.id).cloned());
                    let display_ws_id = if win.minimized {
                        self.wm
                            .origin_workspace(&win.id)
                            .map(String::from)
                            .unwrap_or_else(|| fallback_ws_id.clone())
                    } else if !win.workspace_id.is_empty() {
                        win.workspace_id.clone()
                    } else {
                        fallback_ws_id.clone()
                    };
                    let icon_name = self
                        .apps
                        .icon_name_for_window(&win.app_id)
                        .map(String::from);
                    SwitcherWindow {
                        info: win,
                        thumbnail: thumb,
                        icon_name,
                        display_ws_id,
                    }
                })
                .collect()
        } else {
            let backdrop = self.capture_active_output(qh, eq, 220);
            let snapshots = self.collect_window_snapshots(
                true,
                backdrop.as_ref(),
                &workspaces,
                raw_windows,
                qh,
                eq,
            );
            snapshots
                .into_iter()
                .map(|s| SwitcherWindow {
                    info: s.info,
                    thumbnail: s.thumbnail,
                    icon_name: s.icon_name,
                    display_ws_id: s.display_ws_id,
                })
                .collect()
        };

        let hold_mod = if same_app {
            self.config.shortcuts.app_switcher_hold_mod()
        } else {
            self.config.shortcuts.switcher_hold_mod()
        };
        self.hide_snap_preview();
        self.hide_dock();
        self.open_overlay_surface(
            qh,
            eq,
            "strawhat-switcher",
            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
        )?;
        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Default);
        let sw_state = SwitcherState::new(sw_windows, reverse, hold, hold_mod, same_app);
        self.active_mode = ActiveMode::Switcher(sw_state);
        self.anim_start = Some(Instant::now());
        self.ws_anim_start = None;
        self.overlay_full_damage = true;
        self.caret_only_redraw = false;
        self.last_overlay_panel_rect = None;
        self.needs_redraw = true;
        if has_async_ext {
            self.start_async_toplevel_captures(qh);
        }
        Ok(())
    }

    fn close_switcher_window_at(&mut self, idx: usize) {
        let win = {
            let ActiveMode::Switcher(sw) = &mut self.active_mode else {
                return;
            };
            let Some(w) = sw.windows.get(idx).map(|w| w.info.clone()) else {
                return;
            };
            sw.remove_window_by_id(&w.id);
            w
        };
        let empty = matches!(&self.active_mode, ActiveMode::Switcher(sw) if sw.windows.is_empty());
        let _ = self.close_window(&win);
        if empty {
            self.last_switcher_commit = Some(Instant::now());
            self.close_overlay();
        } else {
            self.needs_redraw = true;
        }
        self.dock_dirty = true;
    }

    fn handle_switcher_click(&mut self) -> bool {
        let ActiveMode::Switcher(sw) = &self.active_mode else {
            return false;
        };
        let buf_scale = self.overlay.as_ref().map(|o| o.scale_num).unwrap_or(1.0);
        let pos = if self.pointer_surface == PointerSurface::Overlay {
            Some((self.pointer_x * buf_scale, self.pointer_y * buf_scale))
        } else if let Some((cx, cy)) = self.compositor_backend.cursor_pos() {
            let mons = self.compositor_backend.monitors();
            let mon = self
                .active_output_index()
                .and_then(|i| {
                    let name = &self.outputs[i].name;
                    mons.iter().find(|m| !name.is_empty() && m.name == *name)
                })
                .or_else(|| mons.iter().find(|m| m.focused))
                .or_else(|| mons.first());
            let (ox, oy) = mon.map(|m| (m.x, m.y)).unwrap_or((0, 0));
            Some(((cx - ox) as f32 * buf_scale, (cy - oy) as f32 * buf_scale))
        } else {
            None
        };
        let hit = pos.and_then(|(px, py)| sw.hit_test(px, py)).or(sw.hover);
        let panel_rect = sw.panel_rect;
        match hit {
            Some(SwitcherHit::Close(idx)) => {
                self.close_switcher_window_at(idx);
                return true;
            }
            Some(SwitcherHit::Card(idx)) => {
                if let ActiveMode::Switcher(sw) = &mut self.active_mode {
                    sw.selected = idx;
                }
                self.commit_switcher();
                return true;
            }
            None => {}
        }
        if let (Some((px, py)), Some(panel)) = (pos, panel_rect) {
            if !panel.contains(px, py) {
                self.last_switcher_commit = Some(Instant::now());
                self.close_overlay();
                return true;
            }
        }
        false
    }

    fn commit_switcher(&mut self) {
        let target = if let ActiveMode::Switcher(sw) = &self.active_mode {
            sw.selected_window()
                .map(|w| (w.info.clone(), w.display_ws_id.clone()))
        } else {
            None
        };
        self.last_switcher_commit = Some(Instant::now());
        self.close_overlay();
        if let Some((win, fallback_ws)) = target {
            self.pending_activate = Some((win, fallback_ws));
        }
    }

    fn open_screenshot_with_tool(
        &mut self,
        initial_tool: ScreenshotTool,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Result<(), String> {
        crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        // Only hide an existing screenshot overlay; when launched from Overview/AppGrid,
        // capture the active output FIRST so the screenshot captures Overview itself!
        if matches!(self.active_mode, ActiveMode::Screenshot(_)) {
            self.close_overlay();
            let _ = eq.roundtrip(self);
        }
        self.hide_snap_preview();

        let frozen = self
            .capture_active_output(qh, eq, 650)
            .ok_or("failed to capture screen for screenshot")?;
        self.hide_dock();
        self.anim_start = None;
        self.ws_anim_start = None;
        self.open_overlay_surface(
            qh,
            eq,
            "strawhat-screenshot",
            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
        )?;
        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Crosshair);
        self.active_mode = ActiveMode::Screenshot(ScreenshotState::new(frozen, initial_tool));
        self.needs_redraw = true;
        Ok(())
    }

    fn handle_super_tap(
        &mut self,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Result<&'static str, String> {
        let now = Instant::now();
        if matches!(self.active_mode, ActiveMode::Switcher(_)) {
            self.commit_switcher();
            return Ok(self.mode_name());
        }
        if let Some(prev_sw) = self.last_switcher_commit {
            if now.duration_since(prev_sw) < Duration::from_millis(450) {
                return Ok(self.mode_name());
            }
        }
        if let Some(prev) = self.last_super_dedup {
            if now.duration_since(prev) < Duration::from_millis(80) {
                return Ok(self.mode_name());
            }
        }
        self.last_super_dedup = Some(now);

        match &self.active_mode {
            ActiveMode::None => {
                self.open_overview_or_apps(OverlayViewMode::Overview, qh, eq)?;
            }
            ActiveMode::Overview(ov) => {
                if ov.mode == OverlayViewMode::Overview {
                    self.open_overview_or_apps(OverlayViewMode::AppGrid, qh, eq)?;
                } else {
                    self.close_overlay();
                }
            }
            ActiveMode::Screenshot(_) | ActiveMode::Switcher(_) | ActiveMode::Settings(_) => {
                self.close_overlay();
            }
        }
        Ok(self.mode_name())
    }

    fn apply_zoom(&mut self, factor: f64) -> Result<(), String> {
        self.compositor_backend.set_zoom(factor)
    }

    fn handle_key_action(
        &mut self,
        action: KeyAction,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) {
        if action == KeyAction::SuperTap {
            let _ = self.handle_super_tap(qh, eq);
            return;
        }
        if action == KeyAction::ScreenshotRegion {
            let _ = self.open_screenshot_with_tool(ScreenshotTool::Select, qh, eq);
            return;
        }
        if action == KeyAction::ScreenshotOcr {
            let _ = self.open_screenshot_with_tool(ScreenshotTool::Ocr, qh, eq);
            return;
        }

        match &mut self.active_mode {
            ActiveMode::None => {}
            ActiveMode::Switcher(sw) => match action {
                KeyAction::Tab | KeyAction::Right | KeyAction::Grave => {
                    sw.step(false);
                    self.needs_redraw = true;
                }
                KeyAction::ShiftTab | KeyAction::Left | KeyAction::ShiftGrave => {
                    sw.step(true);
                    self.needs_redraw = true;
                }
                KeyAction::Down => {
                    sw.step_row(true);
                    self.needs_redraw = true;
                }
                KeyAction::Up => {
                    sw.step_row(false);
                    self.needs_redraw = true;
                }
                KeyAction::SuperReleased => {
                    if sw.hold_mod == SwitcherHoldMod::Super {
                        self.commit_switcher();
                    }
                }
                KeyAction::AltReleased => {
                    if sw.hold_mod == SwitcherHoldMod::Alt {
                        self.commit_switcher();
                    }
                }
                KeyAction::CtrlReleased => {
                    if sw.hold_mod == SwitcherHoldMod::Ctrl {
                        self.commit_switcher();
                    }
                }
                KeyAction::Enter | KeyAction::SuperTap => {
                    self.commit_switcher();
                }
                KeyAction::CloseSelected => {
                    let _ = self.close_selected_in_overlay();
                }
                KeyAction::Char(s) if matches!(s.as_str(), "q" | "Q" | "й" | "Й") => {
                    let _ = self.close_selected_in_overlay();
                }
                KeyAction::Escape => {
                    self.last_switcher_commit = Some(Instant::now());
                    self.close_overlay();
                }
                _ => {}
            },
            ActiveMode::Settings(st) => {
                if st.is_text_input_active() {
                    if let Some((prop_key, mut draft)) = st.wpe_editing_prop.take() {
                        match action {
                            KeyAction::Escape => {
                                self.needs_redraw = true;
                            }
                            KeyAction::Enter => {
                                let bg = st.current_bg_for_target(&self.config).to_string();
                                if !bg.is_empty() {
                                    self.config
                                        .wallpaper_engine
                                        .properties
                                        .entry(bg)
                                        .or_default()
                                        .insert(prop_key, draft);

                                    let _ = self.config.save();
                                    self.request_wpe_apply();
                                }
                                self.needs_redraw = true;
                            }
                            KeyAction::Backspace => {
                                draft.pop();
                                st.wpe_editing_prop = Some((prop_key, draft));
                                self.needs_redraw = true;
                            }
                            KeyAction::ClearLine => {
                                draft.clear();
                                st.wpe_editing_prop = Some((prop_key, draft));
                                self.needs_redraw = true;
                            }
                            KeyAction::Paste => {
                                if let Some(p) = crate::wayland::clipboard::read_clipboard_text() {
                                    draft.push_str(&p);
                                }
                                st.wpe_editing_prop = Some((prop_key, draft));
                                self.needs_redraw = true;
                            }
                            KeyAction::Char(s) => {
                                draft.push_str(&s);
                                st.wpe_editing_prop = Some((prop_key, draft));
                                self.needs_redraw = true;
                            }
                            _ => {
                                st.wpe_editing_prop = Some((prop_key, draft));
                            }
                        }
                        return;
                    }
                    // Gallery / Property search input
                    let target_buf = if st.wpe_subview == WpeSubView::Gallery {
                        &mut st.wpe_search
                    } else {
                        &mut st.wpe_prop_search
                    };
                    match action {
                        KeyAction::Escape => {
                            if !target_buf.is_empty() {
                                target_buf.clear();
                            } else {
                                st.wpe_search_focused = false;
                            }
                            st.scroll_y = 0.0;
                            self.needs_redraw = true;
                        }
                        KeyAction::Enter => {
                            st.wpe_search_focused = false;
                            self.needs_redraw = true;
                        }
                        KeyAction::Backspace => {
                            target_buf.pop();
                            st.scroll_y = 0.0;
                            self.needs_redraw = true;
                        }
                        KeyAction::ClearLine => {
                            target_buf.clear();
                            st.scroll_y = 0.0;
                            self.needs_redraw = true;
                        }
                        KeyAction::Paste => {
                            if let Some(p) = crate::wayland::clipboard::read_clipboard_text() {
                                target_buf.push_str(&p);
                                st.scroll_y = 0.0;
                                self.needs_redraw = true;
                            }
                        }
                        KeyAction::Char(s) => {
                            target_buf.push_str(&s);
                            st.scroll_y = 0.0;
                            self.needs_redraw = true;
                        }
                        _ => {}
                    }
                    return;
                }
                match action {
                    KeyAction::Escape => {
                        if st.wpe_open_combo.take().is_some() {
                            self.needs_redraw = true;
                        } else if st.wpe_select_mode || !st.wpe_selected_ids.is_empty() {
                            st.clear_wpe_selection();
                            self.needs_redraw = true;
                        } else if !st.cancel_recording() {
                            self.close_overlay();
                        } else {
                            self.needs_redraw = true;
                        }
                    }
                    KeyAction::Tab | KeyAction::ShiftTab => {
                        let forward = action == KeyAction::Tab;
                        let next = match (st.tab, forward) {
                            (SettingsTab::General, true) => SettingsTab::Shortcuts,
                            (SettingsTab::Shortcuts, true) => SettingsTab::Wallpapers,
                            (SettingsTab::Wallpapers, true) => SettingsTab::General,
                            (SettingsTab::General, false) => SettingsTab::Wallpapers,
                            (SettingsTab::Shortcuts, false) => SettingsTab::General,
                            (SettingsTab::Wallpapers, false) => SettingsTab::Shortcuts,
                        };
                        st.set_tab(next);
                        if next == SettingsTab::Wallpapers {
                            self.sync_wpe_into_active_settings();
                            self.request_wpe_scan(false);
                        }
                        self.overlay_full_damage = true;
                        self.needs_redraw = true;
                    }
                    KeyAction::Left | KeyAction::Right => {
                        if st.tab == SettingsTab::General && st.selected_idx == 0 {
                            let order = ["auto", "en", "ru"];
                            let cur =
                                match self.config.language.trim().to_ascii_lowercase().as_str() {
                                    "ru" | "rus" | "russian" => 2usize,
                                    "en" | "eng" | "english" => 1usize,
                                    _ => 0usize,
                                };
                            let next_idx = if action == KeyAction::Right {
                                (cur + 1) % order.len()
                            } else {
                                (cur + order.len() - 1) % order.len()
                            };
                            self.config.language = order[next_idx].to_string();
                            let _ = self.config.save();
                            crate::i18n::set_language(&self.config.language);
                            self.apps.set_lang(crate::i18n::app_lang_code());
                            st.set_status(
                                crate::i18n::tr("Язык обновлён", "Language updated"),
                                false,
                            );
                            self.dock_dirty = true;
                        } else {
                            let forward = action == KeyAction::Right;
                            let next = match (st.tab, forward) {
                                (SettingsTab::General, true) => SettingsTab::Shortcuts,
                                (SettingsTab::Shortcuts, true) => SettingsTab::Wallpapers,
                                (SettingsTab::Wallpapers, true) => SettingsTab::General,
                                (SettingsTab::General, false) => SettingsTab::Wallpapers,
                                (SettingsTab::Shortcuts, false) => SettingsTab::General,
                                (SettingsTab::Wallpapers, false) => SettingsTab::Shortcuts,
                            };
                            st.set_tab(next);
                            if next == SettingsTab::Wallpapers {
                                self.sync_wpe_into_active_settings();
                                self.request_wpe_scan(false);
                            }
                            self.overlay_full_damage = true;
                        }
                        self.needs_redraw = true;
                    }
                    KeyAction::Down => {
                        let count = match st.tab {
                            SettingsTab::General => 1 + self.config.toggle_items().len(),
                            SettingsTab::Shortcuts => self.config.shortcuts.entries().len(),
                            SettingsTab::Wallpapers => 0,
                        };
                        if count > 0 {
                            st.selected_idx = (st.selected_idx + 1).min(count - 1);
                            self.needs_redraw = true;
                        }
                    }
                    KeyAction::Up => {
                        st.selected_idx = st.selected_idx.saturating_sub(1);
                        self.needs_redraw = true;
                    }
                    KeyAction::Enter => match st.tab {
                        SettingsTab::General => {
                            let sel = st.selected_idx;
                            if sel == 0 {
                                let order = ["auto", "en", "ru"];
                                let cur =
                                    match self.config.language.trim().to_ascii_lowercase().as_str()
                                    {
                                        "ru" | "rus" | "russian" => 2usize,
                                        "en" | "eng" | "english" => 1usize,
                                        _ => 0usize,
                                    };
                                self.config.language = order[(cur + 1) % order.len()].to_string();
                                let _ = self.config.save();
                                crate::i18n::set_language(&self.config.language);
                                self.apps.set_lang(crate::i18n::app_lang_code());
                                st.set_status(
                                    crate::i18n::tr("Язык обновлён", "Language updated"),
                                    false,
                                );
                                self.dock_dirty = true;
                                self.needs_redraw = true;
                            } else {
                                let items = self.config.toggle_items();
                                if let Some((id, _, _)) = items.get(sel - 1) {
                                    let id_owned = (*id).to_string();
                                    self.apply_toggle_setting(&id_owned);
                                }
                            }
                        }
                        SettingsTab::Shortcuts => {
                            let entries = self.config.shortcuts.entries();
                            if let Some((id, _, _)) = entries.get(st.selected_idx) {
                                st.start_recording((*id).to_string());
                                self.needs_redraw = true;
                            }
                        }
                        SettingsTab::Wallpapers => {}
                    },
                    _ => {}
                }
            }
            ActiveMode::Screenshot(ss) => match action {
                KeyAction::Escape => self.close_overlay(),
                KeyAction::Enter => {
                    if ss.tool == ScreenshotTool::Ocr {
                        let full = ss.frozen.clone();
                        self.close_overlay();
                        if let Some(c) = &self.conn {
                            let _ = c.flush();
                        }
                        let _ = self.run_ocr_on_pixmap(&full, qh);
                    } else {
                        let full = ss.composite_annotated();
                        self.close_overlay();
                        let _ = self.save_and_copy_screenshot(&full, qh);
                    }
                }
                KeyAction::Undo => {
                    ss.undo();
                    self.needs_redraw = true;
                }
                KeyAction::Char(s) => {
                    match s.to_lowercase().as_str() {
                        "1" => ss.tool = ScreenshotTool::Select,
                        "2" => ss.tool = ScreenshotTool::Pen,
                        "3" => ss.tool = ScreenshotTool::Arrow,
                        "4" => ss.tool = ScreenshotTool::Rect,
                        "5" => ss.tool = ScreenshotTool::Highlighter,
                        "t" | "е" => ss.tool = ScreenshotTool::Ocr,
                        _ => return,
                    }
                    ss.start = None;
                    ss.current = None;
                    ss.dragging = false;
                    self.needs_redraw = true;
                }
                _ => {}
            },
            ActiveMode::Overview(ov) => {
                if ov.is_renaming_folder() {
                    match action {
                        KeyAction::Escape => {
                            if let Some(ref mut f) = ov.open_folder {
                                f.renaming = false;
                                f.rename_all_selected = false;
                            }
                            self.needs_redraw = true;
                        }
                        KeyAction::Enter => {
                            if let Some(ref mut f) = ov.open_folder {
                                if let OpenFolderKind::User(fid) = &f.kind {
                                    self.config.rename_app_folder(fid, &f.rename_draft);
                                    ov.app_folders = self.config.app_folders.clone();
                                }
                                f.renaming = false;
                                f.rename_all_selected = false;
                            }
                            self.needs_redraw = true;
                        }
                        KeyAction::SelectAll => {
                            if let Some(ref mut f) = ov.open_folder {
                                f.rename_all_selected = true;
                            }
                            self.needs_redraw = true;
                        }
                        KeyAction::Backspace => {
                            if let Some(ref mut f) = ov.open_folder {
                                if f.rename_all_selected {
                                    f.rename_draft.clear();
                                    f.rename_all_selected = false;
                                } else {
                                    f.rename_draft.pop();
                                }
                            }
                            ov.caret_visible = true;
                            self.last_caret_toggle = Instant::now();
                            self.needs_redraw = true;
                        }
                        KeyAction::DeleteWord => {
                            if let Some(ref mut f) = ov.open_folder {
                                if f.rename_all_selected {
                                    f.rename_draft.clear();
                                    f.rename_all_selected = false;
                                } else {
                                    let trimmed = f.rename_draft.trim_end().to_string();
                                    if let Some(pos) = trimmed.rfind(char::is_whitespace) {
                                        f.rename_draft = trimmed[..pos].to_string();
                                    } else {
                                        f.rename_draft.clear();
                                    }
                                }
                            }
                            self.needs_redraw = true;
                        }
                        KeyAction::ClearLine => {
                            if let Some(ref mut f) = ov.open_folder {
                                f.rename_draft.clear();
                                f.rename_all_selected = false;
                            }
                            self.needs_redraw = true;
                        }
                        KeyAction::Paste => {
                            if let Some(pasted) = crate::wayland::clipboard::read_clipboard_text() {
                                if let Some(ref mut f) = ov.open_folder {
                                    if f.rename_all_selected {
                                        f.rename_draft.clear();
                                        f.rename_all_selected = false;
                                    }
                                    f.rename_draft.push_str(&pasted);
                                }
                                ov.caret_visible = true;
                                self.last_caret_toggle = Instant::now();
                                self.needs_redraw = true;
                            }
                        }
                        KeyAction::Char(s) => {
                            if let Some(ref mut f) = ov.open_folder {
                                if f.rename_all_selected {
                                    f.rename_draft.clear();
                                    f.rename_all_selected = false;
                                }
                                f.rename_draft.push_str(&s);
                            }
                            ov.caret_visible = true;
                            self.last_caret_toggle = Instant::now();
                            self.needs_redraw = true;
                        }
                        _ => {}
                    }
                    return;
                }
                match action {
                    KeyAction::Escape => {
                        if ov.close_app_menu() || ov.dock.close_context_menu() {
                            self.needs_redraw = true;
                        } else if !ov.search_query.is_empty() {
                            ov.search_query.clear();
                            ov.search_all_selected = false;
                            ov.selected_index = 0;
                            self.needs_redraw = true;
                        } else if ov.close_open_folder() {
                            self.needs_redraw = true;
                        } else {
                            self.close_overlay();
                        }
                    }
                    KeyAction::SelectAll => {
                        if !ov.search_query.is_empty() {
                            ov.search_all_selected = true;
                            self.needs_redraw = true;
                        }
                    }
                    KeyAction::Backspace => {
                        if ov.search_all_selected {
                            ov.search_query.clear();
                            ov.search_all_selected = false;
                        } else {
                            ov.search_query.pop();
                        }
                        ov.selected_index = 0;
                        ov.caret_visible = true;
                        self.last_caret_toggle = Instant::now();
                        self.needs_redraw = true;
                    }
                    KeyAction::DeleteWord => {
                        if ov.search_all_selected {
                            ov.search_query.clear();
                            ov.search_all_selected = false;
                        } else {
                            let trimmed = ov.search_query.trim_end().to_string();
                            if let Some(pos) = trimmed.rfind(char::is_whitespace) {
                                ov.search_query = trimmed[..pos + 1].to_string();
                            } else {
                                ov.search_query.clear();
                            }
                        }
                        ov.selected_index = 0;
                        self.needs_redraw = true;
                    }
                    KeyAction::ClearLine => {
                        ov.search_query.clear();
                        ov.search_all_selected = false;
                        ov.selected_index = 0;
                        self.needs_redraw = true;
                    }
                    KeyAction::Paste => {
                        if let Some(pasted) = crate::wayland::clipboard::read_clipboard_text() {
                            ov.close_open_folder();
                            if ov.search_all_selected {
                                ov.search_query.clear();
                                ov.search_all_selected = false;
                            }
                            ov.search_query.push_str(&pasted);
                            ov.selected_index = 0;
                            ov.caret_visible = true;
                            self.last_caret_toggle = Instant::now();
                            self.needs_redraw = true;
                        }
                    }
                    KeyAction::Char(s) => {
                        ov.close_open_folder();
                        if ov.search_all_selected {
                            ov.search_query.clear();
                            ov.search_all_selected = false;
                        }
                        ov.search_query.push_str(&s);
                        ov.selected_index = 0;
                        ov.caret_visible = true;
                        self.last_caret_toggle = Instant::now();
                        self.needs_redraw = true;
                    }
                    KeyAction::Tab => {
                        if ov.search_query.is_empty() {
                            ov.close_open_folder();
                            ov.mode = match ov.mode {
                                OverlayViewMode::Overview => OverlayViewMode::AppGrid,
                                OverlayViewMode::AppGrid => OverlayViewMode::Overview,
                            };
                            ov.selected_index = 0;
                            ov.scroll_y = 0.0;
                        } else {
                            let (win_hits, app_hits) = ov.search_results(&self.apps);
                            let total = win_hits.len().min(5) + app_hits.len();
                            if total > 0 {
                                ov.selected_index = (ov.selected_index + 1).min(total - 1);
                            }
                        }
                        self.needs_redraw = true;
                    }
                    _ => {
                        self.handle_overview_nav_key(action);
                    }
                }
            }
        }
    }

    fn handle_overview_nav_key(&mut self, action: KeyAction) {
        let ActiveMode::Overview(ov) = &mut self.active_mode else {
            return;
        };
        match action {
            KeyAction::ShiftTab => {
                if !ov.search_query.is_empty() {
                    ov.selected_index = ov.selected_index.saturating_sub(1);
                    self.needs_redraw = true;
                }
            }
            KeyAction::Right => {
                ov.search_all_selected = false;
                if !ov.search_query.is_empty() {
                    let (win_hits, app_hits) = ov.search_results(&self.apps);
                    let total = win_hits.len().min(5) + app_hits.len();
                    if total > 0 {
                        ov.selected_index = (ov.selected_index + 1).min(total - 1);
                    }
                } else if ov.mode == OverlayViewMode::AppGrid {
                    ov.move_app_grid_selection(1, 0, &self.apps);
                } else {
                    let count = ov.windows_in_workspace(ov.selected_ws_idx).len();
                    if count > 0 && ov.selected_index + 1 < count {
                        ov.selected_index += 1;
                    } else if ov.select_workspace(ov.selected_ws_idx.saturating_add(1)) {
                        self.ws_anim_start = Some(Instant::now());
                    }
                }
                self.needs_redraw = true;
            }
            KeyAction::Down => {
                ov.search_all_selected = false;
                if !ov.search_query.is_empty() {
                    let (win_hits, app_hits) = ov.search_results(&self.apps);
                    let total = win_hits.len().min(5) + app_hits.len();
                    if total > 0 {
                        ov.selected_index = (ov.selected_index + 1).min(total - 1);
                    }
                } else if ov.mode == OverlayViewMode::AppGrid {
                    ov.move_app_grid_selection(0, 1, &self.apps);
                } else {
                    let count = ov.windows_in_workspace(ov.selected_ws_idx).len();
                    let cols = match count {
                        1 => 1,
                        2 => 2,
                        3..=6 => 3,
                        7..=12 => 4,
                        _ => 5,
                    };
                    if count > 0 {
                        let cur = ov.selected_index.min(count - 1);
                        ov.selected_index = if cur + cols < count {
                            cur + cols
                        } else if cur / cols < (count - 1) / cols {
                            count - 1
                        } else {
                            cur
                        };
                    }
                }
                self.needs_redraw = true;
            }
            KeyAction::Left => {
                ov.search_all_selected = false;
                if !ov.search_query.is_empty() {
                    ov.selected_index = ov.selected_index.saturating_sub(1);
                } else if ov.mode == OverlayViewMode::AppGrid {
                    ov.move_app_grid_selection(-1, 0, &self.apps);
                } else if ov.selected_index > 0 {
                    ov.selected_index -= 1;
                } else if ov.selected_ws_idx > 0 && ov.select_workspace(ov.selected_ws_idx - 1) {
                    self.ws_anim_start = Some(Instant::now());
                }
                self.needs_redraw = true;
            }
            KeyAction::Up => {
                ov.search_all_selected = false;
                if !ov.search_query.is_empty() {
                    ov.selected_index = ov.selected_index.saturating_sub(1);
                } else if ov.mode == OverlayViewMode::AppGrid {
                    ov.move_app_grid_selection(0, -1, &self.apps);
                } else {
                    let count = ov.windows_in_workspace(ov.selected_ws_idx).len();
                    let cols = match count {
                        1 => 1,
                        2 => 2,
                        3..=6 => 3,
                        7..=12 => 4,
                        _ => 5,
                    };
                    if count > 0 {
                        let cur = ov.selected_index.min(count - 1);
                        if cur >= cols {
                            ov.selected_index = cur - cols;
                        }
                    }
                }
                self.needs_redraw = true;
            }
            KeyAction::PageDown => {
                if ov.mode == OverlayViewMode::AppGrid && ov.search_query.is_empty() {
                    let (vh, step) = ov
                        .open_folder
                        .as_ref()
                        .map(|f| (f.view_h, f.row_step))
                        .unwrap_or((ov.app_grid_view_h, ov.app_grid_row_step));
                    let page_rows = (vh / step.max(1.0)).floor().max(1.0) as isize;
                    ov.move_app_grid_selection(0, page_rows, &self.apps);
                } else if ov.select_workspace(ov.selected_ws_idx.saturating_add(1)) {
                    self.ws_anim_start = Some(Instant::now());
                }
                self.needs_redraw = true;
            }
            KeyAction::PageUp => {
                if ov.mode == OverlayViewMode::AppGrid && ov.search_query.is_empty() {
                    let (vh, step) = ov
                        .open_folder
                        .as_ref()
                        .map(|f| (f.view_h, f.row_step))
                        .unwrap_or((ov.app_grid_view_h, ov.app_grid_row_step));
                    let page_rows = (vh / step.max(1.0)).floor().max(1.0) as isize;
                    ov.move_app_grid_selection(0, -page_rows, &self.apps);
                } else if ov.selected_ws_idx > 0 && ov.select_workspace(ov.selected_ws_idx - 1) {
                    self.ws_anim_start = Some(Instant::now());
                }
                self.needs_redraw = true;
            }
            KeyAction::Home => {
                ov.search_all_selected = false;
                if let Some(ref mut f) = ov.open_folder {
                    f.selected_index = 0;
                    f.scroll_y = 0.0;
                } else {
                    ov.selected_index = 0;
                    ov.scroll_y = 0.0;
                }
                self.needs_redraw = true;
            }
            KeyAction::End => {
                ov.search_all_selected = false;
                if ov.mode == OverlayViewMode::AppGrid && ov.search_query.is_empty() {
                    ov.select_app_grid_end(&self.apps);
                } else {
                    ov.scroll_y = ov.max_scroll_y;
                }
                self.needs_redraw = true;
            }
            KeyAction::Enter => {
                self.activate_selected_overview_item();
            }
            KeyAction::CloseSelected => {
                let _ = self.close_selected_in_overlay();
            }
            _ => {}
        }
    }

    fn activate_selected_overview_item(&mut self) {
        let ActiveMode::Overview(ov) = &self.active_mode else {
            return;
        };
        if !ov.search_query.trim().is_empty() {
            let (win_hits, app_hits) = ov.search_results(&self.apps);
            let win_shown = win_hits.len().min(5);
            let total = win_shown + app_hits.len();
            if total == 0 {
                return;
            }
            let sel = ov.selected_index.min(total - 1);
            if sel < win_shown {
                let target_win = ov.windows[win_hits[sel]].clone();
                let fallback_ws = target_win.display_ws_id.clone();
                self.close_overlay();
                self.pending_activate = Some((target_win.info, fallback_ws));
            } else {
                let app = app_hits[sel - win_shown].clone();
                self.activate_or_launch_app(&app, false);
            }
            return;
        }
        match ov.mode {
            OverlayViewMode::Overview => {
                let indices = ov.windows_in_workspace(ov.selected_ws_idx);
                if indices.is_empty() {
                    if let Some(ws) = ov.selected_workspace().cloned() {
                        self.close_overlay();
                        let _ = self.switch_workspace(&ws.id);
                    }
                    return;
                }
                let sel = ov.selected_index.min(indices.len() - 1);
                let target_win = ov.windows[indices[sel]].clone();
                let fallback_ws = target_win.display_ws_id.clone();
                self.close_overlay();
                self.pending_activate = Some((target_win.info, fallback_ws));
            }
            OverlayViewMode::AppGrid => {
                let open_kind = ov
                    .open_folder
                    .as_ref()
                    .map(|f| (f.kind.clone(), f.selected_index));
                let sel_idx = ov.selected_index;
                match open_kind {
                    Some((OpenFolderKind::Hidden, f_sel)) => {
                        let list = ov.hidden_app_entries(&self.apps);
                        if list.is_empty() {
                            return;
                        }
                        let app = list[f_sel.min(list.len() - 1)].1.clone();
                        self.activate_or_launch_app(&app, false);
                    }
                    Some((OpenFolderKind::User(fid), f_sel)) => {
                        let list = ov.folder_app_entries(&fid, &self.apps);
                        if list.is_empty() {
                            return;
                        }
                        let app = list[f_sel.min(list.len() - 1)].1.clone();
                        self.activate_or_launch_app(&app, false);
                    }
                    None => {
                        let items = ov.root_app_grid_entries(&self.apps);
                        if items.is_empty() {
                            return;
                        }
                        let chosen = items[sel_idx.min(items.len() - 1)].clone();
                        match chosen {
                            RootGridItem::Folder(fi) => {
                                if let Some(fid) = ov.app_folders.get(fi).map(|f| f.id.clone()) {
                                    if let ActiveMode::Overview(ov_mut) = &mut self.active_mode {
                                        ov_mut.open_user_folder(fid, false);
                                    }
                                    self.needs_redraw = true;
                                }
                            }
                            RootGridItem::HiddenFolder => {
                                if let ActiveMode::Overview(ov_mut) = &mut self.active_mode {
                                    ov_mut.open_hidden_folder();
                                }
                                self.needs_redraw = true;
                            }
                            RootGridItem::App(idx) => {
                                if let Some(app) = self.apps.apps().get(idx).cloned() {
                                    self.activate_or_launch_app(&app, false);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn activate_window_info(&mut self, win: &WindowInfo, fallback_ws: &str) {
        if win.id.starts_with("wlr:") || win.id.starts_with("ext:") {
            let _ = self.focus_window(win);
        } else if win.minimized {
            let _ =
                self.wm
                    .restore_if_minimized(self.compositor_backend.as_ref(), win, fallback_ws);
        } else {
            if !win.workspace_id.is_empty() {
                let ws_list = self.compositor_backend.workspaces();
                if ws_list
                    .iter()
                    .any(|w| w.id == win.workspace_id && !w.active)
                {
                    let _ = self.compositor_backend.switch_workspace(&win.workspace_id);
                }
            }
            let _ = self.compositor_backend.focus_window(&win.id);
        }
        self.dock_dirty = true;
    }

    fn handle_pointer_click(&mut self, button: u32, pressed: bool, qh: &QueueHandle<Self>) {
        const BTN_LEFT: u32 = 272;
        const BTN_RIGHT: u32 = 273;

        if button == BTN_RIGHT && pressed {
            if matches!(
                self.active_mode,
                ActiveMode::Screenshot(_) | ActiveMode::Switcher(_)
            ) {
                if matches!(self.active_mode, ActiveMode::Switcher(_)) {
                    self.last_switcher_commit = Some(Instant::now());
                }
                self.close_overlay();
                return;
            }
            if let ActiveMode::Overview(ov) = &mut self.active_mode {
                let scale = self.overlay.as_ref().map(|o| o.scale_num).unwrap_or(1.0);
                let px = self.pointer_x * scale;
                let py = self.pointer_y * scale;
                match ov.hit_test(px, py) {
                    HitTarget::Dock(DockHit::App(idx)) => {
                        ov.dock.open_context_menu(idx);
                        self.needs_redraw = true;
                    }
                    HitTarget::AppTile(idx) => {
                        if let Some(app) = self.apps.apps().get(idx).cloned() {
                            let is_hidden = ov.is_app_hidden(&app.desktop_id);
                            ov.dock.close_context_menu();
                            ov.open_app_menu(app.desktop_id, is_hidden, None, px, py);
                            self.needs_redraw = true;
                        }
                    }
                    HitTarget::FolderAppTile(fid, idx) => {
                        if let Some(app) = self.apps.apps().get(idx).cloned() {
                            ov.dock.close_context_menu();
                            ov.open_app_menu(app.desktop_id, false, Some(fid), px, py);
                            self.needs_redraw = true;
                        }
                    }
                    HitTarget::HiddenAppTile(idx) => {
                        if let Some(app) = self.apps.apps().get(idx).cloned() {
                            ov.dock.close_context_menu();
                            ov.open_app_menu(app.desktop_id, true, None, px, py);
                            self.needs_redraw = true;
                        }
                    }
                    HitTarget::AppFolder(fid) => {
                        ov.dock.close_context_menu();
                        ov.open_folder_menu(fid, px, py);
                        self.needs_redraw = true;
                    }
                    _ => {
                        let c1 = ov.dock.close_context_menu();
                        let c2 = ov.close_app_menu();
                        if c1 || c2 {
                            self.needs_redraw = true;
                        }
                    }
                }
            }
            return;
        }

        if button != BTN_LEFT {
            return;
        }

        let scale = self.overlay.as_ref().map(|o| o.scale_num).unwrap_or(1.0);
        let px = self.pointer_x * scale;
        let py = self.pointer_y * scale;

        match &mut self.active_mode {
            ActiveMode::None => {}
            ActiveMode::Switcher(sw) => {
                if pressed {
                    match sw.hit_test(px, py) {
                        Some(SwitcherHit::Close(idx)) => {
                            self.close_switcher_window_at(idx);
                        }
                        Some(SwitcherHit::Card(idx)) => {
                            sw.selected = idx;
                            self.commit_switcher();
                        }
                        None => {
                            self.last_switcher_commit = Some(Instant::now());
                            self.close_overlay();
                        }
                    }
                }
            }
            ActiveMode::Settings(st) => {
                if !pressed {
                    if st.wpe_dragging_slider.take().is_some() {
                        let _ = self.config.save();
                        self.request_wpe_apply();
                        self.needs_redraw = true;
                    }
                    return;
                }
                let hit = st.hit_test(px, py);
                if !matches!(hit, Some(SettingsHit::WpeSearchBox))
                    && !matches!(hit, Some(SettingsHit::WpeSearchClear))
                {
                    st.wpe_search_focused = false;
                }
                if !matches!(hit, Some(SettingsHit::WpePropTextEdit(_))) {
                    st.wpe_editing_prop = None;
                }
                if !matches!(
                    hit,
                    Some(SettingsHit::WpeDeleteItem(_)) | Some(SettingsHit::WpeConfirmDelete(_))
                ) {
                    st.wpe_confirm_delete = None;
                }
                if !matches!(
                    hit,
                    Some(SettingsHit::WpeBatchDelete) | Some(SettingsHit::WpeConfirmBatchDelete)
                ) {
                    st.wpe_confirm_batch_delete = false;
                }
                if !matches!(
                    hit,
                    Some(SettingsHit::WpePropComboToggle(_))
                        | Some(SettingsHit::WpePropComboPick(_, _))
                ) {
                    st.wpe_open_combo = None;
                }
                match hit {
                    Some(SettingsHit::Close) | Some(SettingsHit::Done) => {
                        self.close_overlay();
                    }
                    Some(SettingsHit::Tab(tab)) => {
                        st.set_tab(tab);
                        if tab == SettingsTab::Wallpapers {
                            self.sync_wpe_into_active_settings();
                            self.request_wpe_scan(false);
                        }
                        self.overlay_full_damage = true;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::Language(code)) => {
                        st.selected_idx = 0;
                        self.config.language = code;
                        let _ = self.config.save();
                        crate::i18n::set_language(&self.config.language);
                        self.apps.set_lang(crate::i18n::app_lang_code());
                        st.set_status(crate::i18n::tr("Язык обновлён", "Language updated"), false);
                        self.dock_dirty = true;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::Toggle(id)) => {
                        if let Some(pos) = self
                            .config
                            .toggle_items()
                            .iter()
                            .position(|(eid, _, _)| *eid == id)
                        {
                            st.selected_idx = pos + 1;
                        }
                        self.apply_toggle_setting(&id);
                    }
                    Some(SettingsHit::ShortcutRow(id)) => {
                        if let Some(pos) = self
                            .config
                            .shortcuts
                            .entries()
                            .iter()
                            .position(|(eid, _, _)| *eid == id)
                        {
                            st.selected_idx = pos;
                        }
                        st.start_recording(id);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSubView(sub)) => {
                        st.set_wpe_subview(sub);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeFilter(f)) => {
                        st.wpe_filter = f;
                        st.scroll_y = 0.0;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSearchBox) => {
                        st.wpe_search_focused = true;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSearchClear) => {
                        if st.wpe_subview == WpeSubView::Gallery {
                            st.wpe_search.clear();
                        } else {
                            st.wpe_prop_search.clear();
                        }
                        st.scroll_y = 0.0;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSelectItem(id)) => {
                        if self.kb.is_ctrl_down() || self.kb.is_shift_down() {
                            st.toggle_wpe_select(&id, self.kb.is_shift_down());
                            self.needs_redraw = true;
                        } else {
                            if st.wpe_selected_monitor.is_empty() {
                                self.config.wallpaper_engine.bg = id;
                                self.config.wallpaper_engine.monitors.clear();
                            } else {
                                let mon = st.wpe_selected_monitor.clone();
                                self.config
                                    .wallpaper_engine
                                    .monitors
                                    .insert(mon, id.clone());
                                if self.config.wallpaper_engine.bg.is_empty() {
                                    self.config.wallpaper_engine.bg = id;
                                }
                            }
                            self.config.wallpaper_engine.enabled = true;

                            let _ = self.config.save();
                            self.request_wpe_apply();
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpeToggleRun) => {
                        if self.wpe_is_running() {
                            self.stop_wpe_wallpaper();
                        } else if !self.config.wallpaper_engine.bg.is_empty() {
                            self.config.wallpaper_engine.enabled = true;
                            let _ = self.config.save();
                            self.request_wpe_apply();
                            self.needs_redraw = true;
                        } else {
                            if let ActiveMode::Settings(s) = &mut self.active_mode {
                                s.set_status(
                                    crate::i18n::tr(
                                        "Выберите обои в галерее",
                                        "Select a wallpaper first",
                                    ),
                                    true,
                                );
                            }
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpeRefresh) => {
                        self.request_wpe_scan(true);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSetFps(fps)) => {
                        self.config.wallpaper_engine.fps = fps;

                        let _ = self.config.save();
                        if self.config.wallpaper_engine.enabled {
                            self.request_wpe_apply();
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSetScaling(sc)) => {
                        self.config.wallpaper_engine.scaling = sc;

                        let _ = self.config.save();
                        if self.config.wallpaper_engine.enabled {
                            self.request_wpe_apply();
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeToggleSilent) => {
                        self.config.wallpaper_engine.silent = !self.config.wallpaper_engine.silent;

                        let _ = self.config.save();
                        if self.config.wallpaper_engine.enabled {
                            self.request_wpe_apply();
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeVolumeTrack) => {
                        if let Some(rect) = st.wpe_volume_rect {
                            let pct = slider_value_at_x(px, rect, 0.0, 100.0, 1.0).round() as u32;
                            self.config.wallpaper_engine.volume = pct;
                            self.config.wallpaper_engine.silent = pct == 0;

                            st.wpe_dragging_slider = Some(WpeSliderDrag::Volume { rect });
                            self.schedule_wpe_apply_debounced(180);
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpeSetRule { rule, action }) => {
                        match rule.as_str() {
                            "fullscreen" => self.config.wallpaper_engine.on_fullscreen = action,
                            "maximized" => self.config.wallpaper_engine.on_maximized = action,
                            "focused" => self.config.wallpaper_engine.on_other_focused = action,
                            "battery" => self.config.wallpaper_engine.on_battery = action,
                            _ => {}
                        }
                        let _ = self.config.save();
                        self.wpe_policy_dirty = true;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSelectMonitor(m)) => {
                        st.wpe_selected_monitor = m;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpePropBool(key)) => {
                        let bg = st.current_bg_for_target(&self.config).to_string();
                        if let Some(item) = st.active_item(&self.config) {
                            let default_val = item
                                .properties
                                .iter()
                                .find(|p| p.key == key)
                                .map(|p| p.value.as_str())
                                .unwrap_or("false");
                            let cur_val = self
                                .config
                                .wallpaper_engine
                                .properties
                                .get(&bg)
                                .and_then(|m| m.get(&key))
                                .map(String::as_str)
                                .unwrap_or(default_val);
                            let is_on = matches!(
                                cur_val.trim().to_ascii_lowercase().as_str(),
                                "true" | "1" | "yes"
                            );
                            let next = if is_on { "false" } else { "true" }.to_string();
                            self.config
                                .wallpaper_engine
                                .properties
                                .entry(bg)
                                .or_default()
                                .insert(key, next);

                            let _ = self.config.save();
                            if self.config.wallpaper_engine.enabled {
                                self.request_wpe_apply();
                            }
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpePropComboToggle(key)) => {
                        if st.wpe_open_combo.as_deref() == Some(key.as_str()) {
                            st.wpe_open_combo = None;
                        } else {
                            st.wpe_open_combo = Some(key);
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpePropComboPick(key, val)) => {
                        let bg = st.current_bg_for_target(&self.config).to_string();
                        if !bg.is_empty() {
                            self.config
                                .wallpaper_engine
                                .properties
                                .entry(bg)
                                .or_default()
                                .insert(key, val);

                            st.wpe_open_combo = None;
                            let _ = self.config.save();
                            if self.config.wallpaper_engine.enabled {
                                self.request_wpe_apply();
                            }
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpePropSlider(key)) => {
                        if let Some((_, rect, min, max, step)) = st
                            .wpe_slider_rects
                            .iter()
                            .find(|(k, _, _, _, _)| k == &key)
                            .cloned()
                        {
                            let val = slider_value_at_x(px, rect, min, max, step);
                            let val_str = format_slider_val(val, step);
                            let bg = st.current_bg_for_target(&self.config).to_string();
                            if !bg.is_empty() {
                                self.config
                                    .wallpaper_engine
                                    .properties
                                    .entry(bg)
                                    .or_default()
                                    .insert(key.clone(), val_str);

                                st.wpe_dragging_slider = Some(WpeSliderDrag::Prop {
                                    key,
                                    rect,
                                    min,
                                    max,
                                    step,
                                });
                                self.schedule_wpe_apply_debounced(180);
                                self.needs_redraw = true;
                            }
                        }
                    }
                    Some(SettingsHit::WpePropColorPreset(key, val)) => {
                        let bg = st.current_bg_for_target(&self.config).to_string();
                        if !bg.is_empty() {
                            self.config
                                .wallpaper_engine
                                .properties
                                .entry(bg)
                                .or_default()
                                .insert(key, val);

                            let _ = self.config.save();
                            if self.config.wallpaper_engine.enabled {
                                self.request_wpe_apply();
                            }
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpePropTextEdit(key)) => {
                        let bg = st.current_bg_for_target(&self.config).to_string();
                        let default_val = st
                            .active_item(&self.config)
                            .and_then(|it| it.properties.iter().find(|p| p.key == key))
                            .map(|p| p.value.as_str())
                            .unwrap_or("");
                        let cur = self
                            .config
                            .wallpaper_engine
                            .properties
                            .get(&bg)
                            .and_then(|m| m.get(&key))
                            .map(String::as_str)
                            .unwrap_or(default_val)
                            .to_string();
                        st.wpe_editing_prop = Some((key, cur));
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpePropResetAll) => {
                        let bg = st.current_bg_for_target(&self.config).to_string();
                        if !bg.is_empty() {
                            self.config.wallpaper_engine.properties.remove(&bg);
                            let _ = self.config.save();
                            if self.config.wallpaper_engine.enabled {
                                self.request_wpe_apply();
                            }
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpeDeleteItem(id)) => {
                        st.wpe_confirm_delete = Some(id);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeConfirmDelete(id)) => {
                        st.wpe_confirm_delete = None;
                        self.request_wpe_delete(id);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeToggleSelectMode) => {
                        if st.wpe_select_mode || !st.wpe_selected_ids.is_empty() {
                            st.clear_wpe_selection();
                        } else {
                            st.wpe_select_mode = true;
                            st.wpe_confirm_delete = None;
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeToggleSelectItem(id)) => {
                        let range = self.kb.is_shift_down();
                        st.toggle_wpe_select(&id, range);
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeSelectAllFiltered) => {
                        let filtered_ids: Vec<String> = st
                            .filtered_items()
                            .into_iter()
                            .map(|it| it.id.clone())
                            .collect();
                        let all_selected = !filtered_ids.is_empty()
                            && filtered_ids
                                .iter()
                                .all(|id| st.wpe_selected_ids.contains(id));
                        if all_selected {
                            for id in filtered_ids {
                                st.wpe_selected_ids.remove(&id);
                            }
                        } else {
                            for id in filtered_ids {
                                st.wpe_selected_ids.insert(id);
                            }
                        }
                        st.wpe_select_mode = true;
                        st.wpe_confirm_batch_delete = false;
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeBatchDelete) => {
                        if !st.wpe_selected_ids.is_empty() {
                            st.wpe_confirm_batch_delete = true;
                            self.needs_redraw = true;
                        }
                    }
                    Some(SettingsHit::WpeConfirmBatchDelete) => {
                        let ids: Vec<String> = st.wpe_selected_ids.iter().cloned().collect();
                        st.wpe_confirm_batch_delete = false;
                        if !ids.is_empty() {
                            self.request_wpe_delete_batch(ids);
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeOpenWorkshop) => {
                        match crate::wallpaper_engine::open_steam_workshop(None) {
                            Ok(()) => {
                                st.set_status(
                                    crate::i18n::tr(
                                        "Мастерская Steam открыта",
                                        "Opened Steam Workshop",
                                    ),
                                    false,
                                );
                            }
                            Err(e) => st.set_status(e, true),
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeOpenItemWorkshop(id)) => {
                        match crate::wallpaper_engine::open_steam_workshop(Some(&id)) {
                            Ok(()) => {
                                st.set_status(
                                    crate::i18n::tr(
                                        "Страница в Мастерской открыта",
                                        "Opened item in Workshop",
                                    ),
                                    false,
                                );
                            }
                            Err(e) => st.set_status(e, true),
                        }
                        self.needs_redraw = true;
                    }
                    Some(SettingsHit::WpeImportLocal) => {
                        self.request_wpe_import_local();
                    }
                    Some(SettingsHit::ResetDefaults) => match st.tab {
                        SettingsTab::General => self.reset_general_to_default(),
                        SettingsTab::Shortcuts => self.reset_shortcuts_to_default(),
                        SettingsTab::Wallpapers => {
                            self.config.wallpaper_engine =
                                crate::config::WallpaperEngineConfig::default();
                            let _ = self.config.save();
                            self.wpe_cfg_sig = None;
                            self.wallpaper_cache.set_wpe_bg(None);
                            self.reusable_overview_bg = None;
                            self.request_wpe_stop();
                            self.overlay_full_damage = true;
                            let visible = self.visible_wpe_items();
                            if let ActiveMode::Settings(s) = &mut self.active_mode {
                                s.clear_wpe_selection();
                                s.wpe_items = visible;
                                s.set_status(
                                    crate::i18n::tr("Сброшено по умолчанию", "Reset to defaults"),
                                    false,
                                );
                            }
                            self.needs_redraw = true;
                        }
                    },
                    None => {}
                }
            }
            ActiveMode::Screenshot(ss) => {
                let (fw, fh) = (ss.frozen.width(), ss.frozen.height());
                let (ov_w, ov_h) = self
                    .overlay
                    .as_ref()
                    .map(|o| o.physical_size())
                    .unwrap_or((fw, fh));

                if pressed {
                    if let Some(hit) = ss.hit_test_toolbar(px, py) {
                        match hit {
                            ToolbarHit::DragHandle => {
                                ss.begin_toolbar_drag(px, py);
                                self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Grabbing);
                                self.needs_redraw = true;
                                return;
                            }
                            ToolbarHit::Tool(t) => {
                                ss.tool = t;
                                ss.start = None;
                                ss.current = None;
                                ss.dragging = false;
                            }
                            ToolbarHit::Color(idx) => {
                                ss.color_idx = idx;
                            }
                            ToolbarHit::Undo => ss.undo(),
                            ToolbarHit::Clear => ss.clear_annotations(),
                        }
                        self.needs_redraw = true;
                        return;
                    }
                    if ss.is_over_toolbar(px, py) {
                        ss.begin_toolbar_drag(px, py);
                        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Grabbing);
                        self.needs_redraw = true;
                        return;
                    }
                    match ss.tool {
                        ScreenshotTool::Select | ScreenshotTool::Ocr => {
                            ss.dragging = true;
                            ss.start = Some((px, py));
                            ss.current = Some((px, py));
                            self.needs_redraw = true;
                        }
                        ScreenshotTool::Pen
                        | ScreenshotTool::Arrow
                        | ScreenshotTool::Rect
                        | ScreenshotTool::Highlighter => {
                            ss.begin_draw(px, py, ov_w, ov_h);
                            self.needs_redraw = true;
                        }
                    }
                } else if ss.dragging_toolbar {
                    ss.finish_toolbar_drag();
                    self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Grab);
                    self.needs_redraw = true;
                } else if ss.dragging {
                    match ss.tool {
                        ScreenshotTool::Select | ScreenshotTool::Ocr => {
                            let is_ocr = ss.tool == ScreenshotTool::Ocr;
                            ss.dragging = false;
                            ss.current = Some((px, py));
                            if let Some((sx, sy, sw, sh)) = ss.selection_rect_px(ov_w, ov_h) {
                                if sw >= 4 && sh >= 4 {
                                    let rx = ((sx as f32) * fw as f32 / ov_w.max(1) as f32).round()
                                        as i32;
                                    let ry = ((sy as f32) * fh as f32 / ov_h.max(1) as f32).round()
                                        as i32;
                                    let rw = ((sw as f32) * fw as f32 / ov_w.max(1) as f32)
                                        .round()
                                        .max(1.0)
                                        as u32;
                                    let rh = ((sh as f32) * fh as f32 / ov_h.max(1) as f32)
                                        .round()
                                        .max(1.0)
                                        as u32;
                                    if is_ocr {
                                        if let Some(cropped) =
                                            crop_pixmap(&ss.frozen, rx, ry, rw, rh)
                                        {
                                            self.close_overlay();
                                            if let Some(c) = &self.conn {
                                                let _ = c.flush();
                                            }
                                            let _ = self.run_ocr_on_pixmap(&cropped, qh);
                                            return;
                                        }
                                    } else {
                                        let annotated = ss.composite_annotated();
                                        if let Some(cropped) =
                                            crop_pixmap(&annotated, rx, ry, rw, rh)
                                        {
                                            self.close_overlay();
                                            let _ = self.save_and_copy_screenshot(&cropped, qh);
                                            return;
                                        }
                                    }
                                    self.close_overlay();
                                    return;
                                }
                            }
                            ss.start = None;
                            ss.current = None;
                            self.needs_redraw = true;
                        }
                        ScreenshotTool::Pen
                        | ScreenshotTool::Arrow
                        | ScreenshotTool::Rect
                        | ScreenshotTool::Highlighter => {
                            ss.finish_draw();
                            self.needs_redraw = true;
                        }
                    }
                }
            }
            ActiveMode::Overview(ov) => {
                if !pressed {
                    if let Some((from_idx, to_idx, was_active)) = ov.dock.finish_drag() {
                        if was_active {
                            let items = ov.dock.items.clone();
                            let pinned_n = ov.dock.pinned_count();
                            let wins: Vec<WindowInfo> =
                                ov.windows.iter().map(|w| w.info.clone()).collect();
                            self.commit_dock_reorder(&items, from_idx, to_idx, pinned_n);
                            if let ActiveMode::Overview(ov) = &mut self.active_mode {
                                ov.dock.rebuild(&self.config.pinned_apps, &wins, &self.apps);
                            }
                            self.dock_dirty = true;
                            self.needs_redraw = true;
                        } else if let Some(item) = ov.dock.items.get(from_idx).cloned() {
                            self.close_overlay();
                            self.activate_dock_item(
                                &item.key,
                                item.desktop_id.as_deref(),
                                &item.window_ids,
                                false,
                            );
                        }
                        return;
                    }
                    if let Some(drag) = ov.drag_app.take() {
                        if drag.active {
                            if let Some(fid) = drag.from_folder_id {
                                let outside = ov
                                    .open_folder
                                    .as_ref()
                                    .and_then(|f| f.popup_rect)
                                    .map(|r| !r.contains(px, py))
                                    .unwrap_or(false);
                                if outside {
                                    self.config.remove_app_from_folder(&fid, &drag.desktop_id);
                                    ov.app_folders = self.config.app_folders.clone();
                                    if ov.folder_app_entries(&fid, &self.apps).is_empty() {
                                        ov.close_open_folder();
                                    }
                                }
                            } else if let Some(drop_target) =
                                ov.hit_test_app_drop_target(px, py, &drag.desktop_id, &self.apps)
                            {
                                match drop_target {
                                    HitTarget::AppFolder(fid) => {
                                        self.config.add_app_to_folder(&fid, &drag.desktop_id);
                                        ov.app_folders = self.config.app_folders.clone();
                                    }
                                    HitTarget::AppTile(target_idx) => {
                                        if let Some(target_app) =
                                            self.apps.apps().get(target_idx).cloned()
                                        {
                                            let fid = self.config.create_app_folder(
                                                crate::i18n::tr("Новая папка", "New Folder"),
                                                vec![target_app.desktop_id, drag.desktop_id],
                                            );
                                            ov.app_folders = self.config.app_folders.clone();
                                            ov.open_user_folder(fid, true);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            self.needs_redraw = true;
                        } else if let Some(app) = self.apps.apps().get(drag.app_idx).cloned() {
                            self.activate_or_launch_app(&app, false);
                        }
                        return;
                    }
                    if let Some(drag) = ov.drag_window.take() {
                        if drag.active {
                            if let Some(target_ws_idx) = ov.hit_test_workspace(px, py) {
                                if let (Some(win), Some(target_ws)) = (
                                    ov.windows.get(drag.win_idx).cloned(),
                                    ov.workspaces.get(target_ws_idx).cloned(),
                                ) {
                                    if target_ws.id != win.display_ws_id {
                                        if win.info.minimized {
                                            self.wm.record_minimized_origin(
                                                win.info.id.clone(),
                                                target_ws.id.clone(),
                                            );
                                        } else {
                                            let _ =
                                                self.compositor_backend.move_window_to_workspace(
                                                    &win.info.id,
                                                    &target_ws.id,
                                                    true,
                                                );
                                        }
                                        ov.move_window_local(drag.win_idx, target_ws_idx);
                                    }
                                }
                            }
                            self.needs_redraw = true;
                        } else if let Some(win) = ov.windows.get(drag.win_idx).cloned() {
                            let fallback_ws = win.display_ws_id.clone();
                            self.close_overlay();
                            self.pending_activate = Some((win.info, fallback_ws));
                        }
                    }
                    return;
                }
                let target = ov.hit_test(px, py);
                if !matches!(
                    target,
                    HitTarget::AppMenuPin(_)
                        | HitTarget::AppMenuNewWindow(_)
                        | HitTarget::AppMenuRemoveFromFolder(_, _)
                        | HitTarget::AppMenuToggleHide(_)
                        | HitTarget::FolderMenuOpen(_)
                        | HitTarget::FolderMenuRename(_)
                        | HitTarget::FolderMenuDelete(_)
                ) {
                    ov.close_app_menu();
                }
                match target {
                    HitTarget::HiddenFolder => {
                        ov.open_hidden_folder();
                        self.needs_redraw = true;
                    }
                    HitTarget::AppFolder(fid) => {
                        ov.open_user_folder(fid, false);
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderRenameStart => {
                        if let Some(ref mut f) = ov.open_folder {
                            if let OpenFolderKind::User(fid) = &f.kind {
                                f.rename_draft = ov
                                    .app_folders
                                    .iter()
                                    .find(|fl| &fl.id == fid)
                                    .map(|fl| fl.name.clone())
                                    .unwrap_or_default();
                                f.renaming = true;
                                f.rename_all_selected = true;
                                ov.caret_visible = true;
                                self.last_caret_toggle = Instant::now();
                                self.needs_redraw = true;
                            }
                        }
                    }
                    HitTarget::FolderRenameConfirm => {
                        if let Some(ref mut f) = ov.open_folder {
                            if let OpenFolderKind::User(fid) = &f.kind {
                                self.config.rename_app_folder(fid, &f.rename_draft);
                                ov.app_folders = self.config.app_folders.clone();
                            }
                            f.renaming = false;
                            f.rename_all_selected = false;
                        }
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderClose | HitTarget::FolderBackdrop => {
                        if let Some(ref f) = ov.open_folder {
                            if f.renaming {
                                if let OpenFolderKind::User(fid) = &f.kind {
                                    self.config.rename_app_folder(fid, &f.rename_draft);
                                    ov.app_folders = self.config.app_folders.clone();
                                }
                            }
                        }
                        ov.close_open_folder();
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderPopup => {
                        if let Some(ref mut f) = ov.open_folder {
                            if f.renaming {
                                if let OpenFolderKind::User(fid) = &f.kind {
                                    self.config.rename_app_folder(fid, &f.rename_draft);
                                    ov.app_folders = self.config.app_folders.clone();
                                }
                                f.renaming = false;
                                f.rename_all_selected = false;
                                self.needs_redraw = true;
                            }
                        }
                    }
                    HitTarget::AppMenuRemoveFromFolder(did, fid) => {
                        self.config.remove_app_from_folder(&fid, &did);
                        ov.app_folders = self.config.app_folders.clone();
                        ov.close_app_menu();
                        if ov.folder_app_entries(&fid, &self.apps).is_empty() {
                            ov.close_open_folder();
                        }
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderMenuOpen(fid) => {
                        ov.close_app_menu();
                        ov.open_user_folder(fid, false);
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderMenuRename(fid) => {
                        ov.close_app_menu();
                        ov.open_user_folder(fid, true);
                        self.needs_redraw = true;
                    }
                    HitTarget::FolderMenuDelete(fid) => {
                        self.config.delete_app_folder(&fid);
                        ov.app_folders = self.config.app_folders.clone();
                        ov.close_app_menu();
                        ov.close_open_folder();
                        self.needs_redraw = true;
                    }
                    HitTarget::AppMenuPin(did) => {
                        self.config.toggle_pin(&did);
                        ov.close_app_menu();
                        let wins: Vec<WindowInfo> =
                            ov.windows.iter().map(|w| w.info.clone()).collect();
                        ov.dock.rebuild(&self.config.pinned_apps, &wins, &self.apps);
                        self.dock_dirty = true;
                        self.needs_redraw = true;
                    }
                    HitTarget::AppMenuNewWindow(did) => {
                        if let Some(app) = self.apps.find_by_id(&did).cloned() {
                            self.activate_or_launch_app(&app, true);
                        }
                    }
                    HitTarget::AppMenuToggleHide(did) => {
                        self.config.toggle_hidden(&did);
                        ov.hidden_apps = self.config.hidden_apps.clone();
                        ov.close_app_menu();
                        ov.selected_index = 0;
                        self.needs_redraw = true;
                    }
                    HitTarget::WindowCard(idx) => {
                        ov.drag_window = Some(DraggedWindow {
                            win_idx: idx,
                            start_x: px,
                            start_y: py,
                            cur_x: px,
                            cur_y: py,
                            active: false,
                        });
                    }
                    HitTarget::WindowClose(idx) => {
                        if let Some(win) = ov.windows.get(idx).map(|w| w.info.clone()) {
                            ov.remove_window_by_id(&win.id);
                            self.needs_redraw = true;
                            let _ = self.close_window(&win);
                        }
                    }
                    HitTarget::WorkspaceThumb(ws_idx) | HitTarget::WorkspaceCard(ws_idx) => {
                        if ws_idx == ov.selected_ws_idx {
                            if let Some(ws) = ov.workspaces.get(ws_idx).cloned() {
                                self.close_overlay();
                                let _ = self.switch_workspace(&ws.id);
                            }
                        } else if ov.select_workspace(ws_idx) {
                            self.ws_anim_start = Some(Instant::now());
                            self.needs_redraw = true;
                        }
                    }
                    HitTarget::AppTile(idx) => {
                        if let Some(app) = self.apps.apps().get(idx) {
                            ov.drag_app = Some(crate::ui::overview::DraggedApp {
                                desktop_id: app.desktop_id.clone(),
                                app_idx: idx,
                                from_folder_id: None,
                                start_x: px,
                                start_y: py,
                                cur_x: px,
                                cur_y: py,
                                active: false,
                            });
                        }
                    }
                    HitTarget::FolderAppTile(fid, idx) => {
                        if let Some(app) = self.apps.apps().get(idx) {
                            ov.drag_app = Some(crate::ui::overview::DraggedApp {
                                desktop_id: app.desktop_id.clone(),
                                app_idx: idx,
                                from_folder_id: Some(fid),
                                start_x: px,
                                start_y: py,
                                cur_x: px,
                                cur_y: py,
                                active: false,
                            });
                        }
                    }
                    HitTarget::HiddenAppTile(idx) => {
                        if let Some(app) = self.apps.apps().get(idx).cloned() {
                            self.activate_or_launch_app(&app, false);
                        }
                    }
                    HitTarget::SearchWindowRow(rank) => {
                        let (win_hits, _) = ov.search_results(&self.apps);
                        if let Some(&widx) = win_hits.get(rank) {
                            let win = ov.windows[widx].clone();
                            let fallback_ws = win.display_ws_id.clone();
                            self.close_overlay();
                            self.pending_activate = Some((win.info, fallback_ws));
                        }
                    }
                    HitTarget::SearchAppRow(rank) => {
                        let (_, app_hits) = ov.search_results(&self.apps);
                        if let Some(app) = app_hits.get(rank).cloned() {
                            let owned = app.clone();
                            self.activate_or_launch_app(&owned, false);
                        }
                    }
                    HitTarget::SearchClear => {
                        ov.search_query.clear();
                        ov.search_all_selected = false;
                        ov.selected_index = 0;
                        self.needs_redraw = true;
                    }
                    HitTarget::SearchBar => {}
                    HitTarget::Dock(dhit) => match dhit {
                        DockHit::App(idx) => {
                            ov.dock.begin_drag(idx, px);
                        }
                        DockHit::AppsLauncher => {
                            ov.dock.close_context_menu();
                            if ov.mode == OverlayViewMode::AppGrid && ov.opened_directly_to_apps {
                                self.close_overlay();
                            } else {
                                ov.mode = match ov.mode {
                                    OverlayViewMode::Overview => OverlayViewMode::AppGrid,
                                    OverlayViewMode::AppGrid => OverlayViewMode::Overview,
                                };
                                ov.close_open_folder();
                                ov.search_query.clear();
                                ov.selected_index = 0;
                                ov.scroll_y = 0.0;
                                self.needs_redraw = true;
                            }
                        }
                        DockHit::Settings => {
                            self.pending_open_settings = true;
                        }
                        DockHit::MenuPin(idx) => {
                            if let Some(item) = ov.dock.items.get(idx).cloned() {
                                let pin_key = item.desktop_id.unwrap_or(item.key);
                                self.config.toggle_pin(&pin_key);
                            }
                            ov.dock.close_context_menu();
                            let wins: Vec<WindowInfo> =
                                ov.windows.iter().map(|w| w.info.clone()).collect();
                            ov.dock.rebuild(&self.config.pinned_apps, &wins, &self.apps);
                            self.dock_dirty = true;
                            self.needs_redraw = true;
                        }
                        DockHit::MenuNewWindow(idx) => {
                            if let Some(item) = ov.dock.items.get(idx).cloned() {
                                if let Some(did) = item.desktop_id {
                                    self.close_overlay();
                                    self.launch_desktop_id(&did);
                                }
                            }
                        }
                        DockHit::MenuClose(idx) => {
                            if let Some(item) = ov.dock.items.get(idx).cloned() {
                                for wid in &item.window_ids {
                                    ov.remove_window_by_id(wid);
                                    let _ = self.compositor_backend.close_window(wid);
                                }
                            }
                            ov.dock.close_context_menu();
                            let wins: Vec<WindowInfo> =
                                ov.windows.iter().map(|w| w.info.clone()).collect();
                            ov.dock.rebuild(&self.config.pinned_apps, &wins, &self.apps);
                            self.dock_dirty = true;
                            self.needs_redraw = true;
                        }
                    },
                    HitTarget::Background => {
                        let c1 = ov.dock.close_context_menu();
                        let c2 = ov.close_app_menu();
                        if c1 || c2 || ov.close_open_folder() {
                            self.needs_redraw = true;
                        } else {
                            self.close_overlay();
                        }
                    }
                }
            }
        }
    }

    fn render_if_needed(&mut self, qh: &QueueHandle<Self>) {
        if !self.needs_redraw {
            return;
        }
        let Some(shm) = self.shm.clone() else {
            return;
        };
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        if !ov.configured || ov.closed_by_compositor {
            return;
        }

        // Update animations (overview open + workspace carousel slide + switcher/settings pop-in)
        match &mut self.active_mode {
            ActiveMode::Overview(state) => {
                if let Some(start) = self.anim_start {
                    let dur = self.config.animation_ms.max(1) as f32;
                    let t = (start.elapsed().as_secs_f32() * 1000.0) / dur;
                    if t >= 1.0 {
                        state.anim_progress = 1.0;
                        self.anim_start = None;
                    } else {
                        state.anim_progress = t.clamp(0.0, 1.0);
                    }
                } else {
                    state.anim_progress = 1.0;
                }
                if let Some(ws_start) = self.ws_anim_start {
                    let dur = 135.0f32;
                    let t = (ws_start.elapsed().as_secs_f32() * 1000.0) / dur;
                    if t >= 1.0 {
                        state.carousel_pos = state.carousel_target;
                        self.ws_anim_start = None;
                    } else {
                        let e = ease_out_quint(t.clamp(0.0, 1.0));
                        state.carousel_pos =
                            state.carousel_from + (state.carousel_target - state.carousel_from) * e;
                    }
                } else {
                    state.carousel_pos = state.carousel_target;
                }
            }
            ActiveMode::Switcher(sw) => {
                if let Some(start) = self.anim_start {
                    let t = (start.elapsed().as_secs_f32() * 1000.0) / 90.0;
                    if t >= 1.0 {
                        sw.anim_progress = 1.0;
                        self.anim_start = None;
                    } else {
                        sw.anim_progress = t.clamp(0.0, 1.0);
                    }
                } else {
                    sw.anim_progress = 1.0;
                }
            }
            ActiveMode::Settings(st) => {
                if let Some(start) = self.anim_start {
                    let t = (start.elapsed().as_secs_f32() * 1000.0) / 90.0;
                    if t >= 1.0 {
                        st.anim_progress = 1.0;
                        self.anim_start = None;
                    } else {
                        st.anim_progress = t.clamp(0.0, 1.0);
                    }
                } else {
                    st.anim_progress = 1.0;
                }
            }
            _ => {}
        }

        let (pw, ph) = ov.physical_size();
        let buf_scale = ov.scale_num;
        let density = Self::compute_ui_density(ov.logical_h, self.config.ui_scale);
        let ui_scale = buf_scale * density;
        let Some(mut pixmap) = ov.take_scratch(pw, ph) else {
            return;
        };

        let mut damage: Option<DamageRect> = None;
        let force_full = self.overlay_full_damage;
        let want_caret_only = self.caret_only_redraw
            && !force_full
            && self.anim_start.is_none()
            && self.ws_anim_start.is_none();
        self.caret_only_redraw = false;

        match &mut self.active_mode {
            ActiveMode::None => {
                ov.scratch = Some(pixmap);
                return;
            }
            ActiveMode::Overview(state) => {
                if want_caret_only && state.anim_progress >= 0.999 {
                    if let Some(sr) =
                        state.render_search_bar_only(&mut pixmap, ui_scale, &mut self.text)
                    {
                        damage = Some(DamageRect {
                            x: sr.x.floor().max(0.0) as u32,
                            y: sr.y.floor().max(0.0) as u32,
                            w: sr.w.ceil().max(1.0) as u32,
                            h: sr.h.ceil().max(1.0) as u32,
                        });
                    } else {
                        state.render(
                            &mut pixmap,
                            ui_scale,
                            &mut self.text,
                            &mut self.icons,
                            &self.apps,
                        );
                    }
                } else {
                    state.render(
                        &mut pixmap,
                        ui_scale,
                        &mut self.text,
                        &mut self.icons,
                        &self.apps,
                    );
                }
                self.last_overlay_panel_rect = None;
            }
            ActiveMode::Switcher(state) => {
                state.render(&mut pixmap, ui_scale, &mut self.text, &mut self.icons);
                if !force_full && state.anim_progress >= 0.999 {
                    if let (Some(prev), Some(cur)) =
                        (self.last_overlay_panel_rect, state.panel_rect)
                    {
                        if (prev.x - cur.x).abs() < 1.0
                            && (prev.y - cur.y).abs() < 1.0
                            && (prev.w - cur.w).abs() < 1.0
                            && (prev.h - cur.h).abs() < 1.0
                        {
                            let pad = (22.0 * ui_scale).ceil();
                            damage = Some(DamageRect {
                                x: (cur.x - pad).floor().max(0.0) as u32,
                                y: (cur.y - pad).floor().max(0.0) as u32,
                                w: (cur.w + pad * 2.0).ceil().max(1.0) as u32,
                                h: (cur.h + pad * 2.0).ceil().max(1.0) as u32,
                            });
                        }
                    }
                }
                self.last_overlay_panel_rect = state.panel_rect;
            }
            ActiveMode::Settings(state) => {
                let (exp_x, exp_y, exp_w, exp_h) =
                    state.modal_bounds(pw as f32, ph as f32, ui_scale);
                let partial_ok = !force_full
                    && state.anim_progress >= 0.999
                    && self
                        .last_overlay_panel_rect
                        .map(|prev| {
                            (prev.x - exp_x).abs() < 1.0
                                && (prev.y - exp_y).abs() < 1.0
                                && (prev.w - exp_w).abs() < 1.0
                                && (prev.h - exp_h).abs() < 1.0
                        })
                        .unwrap_or(false);
                state.render(
                    &mut pixmap,
                    ui_scale,
                    &mut self.text,
                    &self.config,
                    &self.wpe_thumbs,
                    partial_ok,
                );
                if partial_ok {
                    if let Some(cur) = state.panel_rect {
                        let pad = (22.0 * ui_scale).ceil();
                        damage = Some(DamageRect {
                            x: (cur.x - pad).floor().max(0.0) as u32,
                            y: (cur.y - pad).floor().max(0.0) as u32,
                            w: (cur.w + pad * 2.0).ceil().max(1.0) as u32,
                            h: (cur.h + pad * 2.0).ceil().max(1.0) as u32,
                        });
                    }
                }
                self.last_overlay_panel_rect = state.panel_rect;
            }
            ActiveMode::Screenshot(state) => {
                state.render(&mut pixmap, ui_scale, &mut self.text);
                self.last_overlay_panel_rect = None;
            }
        }

        let ok = ov.commit_pixmap_damaged(
            &shm,
            qh,
            &pixmap,
            BufferSlot::Overlay,
            Some(CallbackKind::OverlayFrame),
            damage,
        );
        ov.scratch = Some(pixmap);
        if !ok {
            return;
        }
        self.overlay_full_damage = false;
        self.needs_redraw = false;
    }

    fn handle_ipc(
        &mut self,
        cmd: IpcCommand,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> IpcResponse {
        match cmd {
            IpcCommand::SuperTap => match self.handle_super_tap(qh, eq) {
                Ok(mode) => IpcResponse::ok_data(json!({ "mode": mode })),
                Err(e) => IpcResponse::err(e),
            },
            IpcCommand::OpenOverview => {
                match self.open_overview_or_apps(OverlayViewMode::Overview, qh, eq) {
                    Ok(()) => IpcResponse::ok_data(json!({ "mode": self.mode_name() })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::OverviewWorkspace { index } => {
                if !matches!(self.active_mode, ActiveMode::Overview(_)) {
                    if let Err(e) = self.open_overview_or_apps(OverlayViewMode::Overview, qh, eq) {
                        return IpcResponse::err(e);
                    }
                }
                if let ActiveMode::Overview(ov) = &mut self.active_mode {
                    ov.mode = OverlayViewMode::Overview;
                    ov.search_query.clear();
                    ov.select_workspace(index);
                    ov.carousel_pos = ov.carousel_target;
                    ov.carousel_from = ov.carousel_target;
                    ov.anim_progress = 1.0;
                    self.anim_start = None;
                    self.ws_anim_start = None;
                    self.needs_redraw = true;
                }
                IpcResponse::ok_data(json!({ "mode": self.mode_name(), "workspace_idx": index }))
            }
            IpcCommand::Window { action } => {
                if matches!(action, WindowAction::Close) {
                    if let Some(res) = self.close_selected_in_overlay() {
                        return IpcResponse::ok_data(json!({ "result": res }));
                    }
                }
                if matches!(action, WindowAction::SnapAtCursor) {
                    if matches!(self.active_mode, ActiveMode::Switcher(_)) {
                        self.handle_switcher_click();
                        return IpcResponse::ok_data(json!({ "result": "switcher-click" }));
                    }
                    if self
                        .last_switcher_commit
                        .map(|t| t.elapsed() < Duration::from_millis(400))
                        .unwrap_or(false)
                    {
                        return IpcResponse::ok_data(json!({ "result": "switcher-suppressed" }));
                    }
                }
                let res = self.wm.perform(self.compositor_backend.as_ref(), action);
                self.dock_dirty = true;
                match res {
                    Ok(result) => IpcResponse::ok_data(json!({ "result": result })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::DragUpdate { x, y } => {
                if matches!(self.active_mode, ActiveMode::Switcher(_))
                    || self
                        .last_switcher_commit
                        .map(|t| t.elapsed() < Duration::from_millis(400))
                        .unwrap_or(false)
                {
                    return IpcResponse::ok_data(json!({ "zone": serde_json::Value::Null }));
                }
                if !self.dock_drag_suppressed {
                    self.dock_drag_suppressed = true;
                    self.dock_hide_at = None;
                    self.dock_state.close_context_menu();
                    if self.dock_effective_autohide() {
                        self.dock_anim_start = None;
                        self.dock_progress = 0.0;
                        self.dock_target = 0.0;
                    }
                    self.render_dock(qh);
                }
                if let Some(win) = self.compositor_backend.active_window() {
                    if win.floating && !win.fullscreen && !win.minimized {
                        let wa = work_area_for_window(self.compositor_backend.as_ref(), &win);
                        let zone = detect_edge_snap_zone(x, y, wa, 20, 96);
                        if zone != self.external_drag_zone {
                            self.external_drag_zone = zone;
                            match zone {
                                Some(z) => self.show_or_update_snap_preview(qh, eq, z, wa),
                                None => self.hide_snap_preview(),
                            }
                            if let Some(c) = &self.conn {
                                let _ = c.flush();
                            }
                        }
                    }
                }
                IpcResponse::ok_data(json!({ "zone": self.external_drag_zone.map(|z| z.label()) }))
            }
            IpcCommand::DragEnd => {
                if matches!(self.active_mode, ActiveMode::Switcher(_))
                    || self
                        .last_switcher_commit
                        .map(|t| t.elapsed() < Duration::from_millis(400))
                        .unwrap_or(false)
                {
                    return IpcResponse::ok_data(json!({ "result": "switcher-suppressed" }));
                }
                if self.dock_drag_suppressed {
                    self.dock_drag_suppressed = false;
                    self.dock_needs_render = true;
                }
                let zone = self.external_drag_zone.take();
                self.hide_snap_preview();
                if let Some(c) = &self.conn {
                    let _ = c.flush();
                }
                let mut result = "none".to_string();
                if let Some(win) = self.compositor_backend.active_window() {
                    if win.floating && !win.fullscreen && !win.minimized {
                        let target = zone.or_else(|| {
                            let (cx, cy) = self.compositor_backend.cursor_pos()?;
                            let wa = work_area_for_window(self.compositor_backend.as_ref(), &win);
                            detect_edge_snap_zone(cx, cy, wa, 20, 96)
                        });
                        if let Some(z) = target {
                            if let Ok(lbl) = self.wm.snap_window_to_zone(
                                self.compositor_backend.as_ref(),
                                &win,
                                z,
                            ) {
                                result = lbl;
                            }
                        }
                    }
                }
                self.dock_dirty = true;
                IpcResponse::ok_data(json!({ "result": result }))
            }
            IpcCommand::OpenApps => {
                match self.open_overview_or_apps(OverlayViewMode::AppGrid, qh, eq) {
                    Ok(()) => IpcResponse::ok_data(json!({ "mode": self.mode_name() })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::OpenSettings { tab } => match self.open_settings(tab.as_deref(), qh, eq) {
                Ok(()) => IpcResponse::ok_data(json!({ "mode": self.mode_name() })),
                Err(e) => IpcResponse::err(e),
            },
            IpcCommand::Switcher {
                reverse,
                hold,
                same_app,
            } => match self.open_switcher(reverse, hold, same_app, qh, eq) {
                Ok(()) => IpcResponse::ok_data(json!({ "mode": self.mode_name() })),
                Err(e) => IpcResponse::err(e),
            },
            IpcCommand::SwitcherClick => {
                let handled = self.handle_switcher_click();
                IpcResponse::ok_data(json!({ "handled": handled, "mode": self.mode_name() }))
            }
            IpcCommand::Close => {
                self.close_overlay();
                IpcResponse::ok_data(json!({ "mode": "idle" }))
            }
            IpcCommand::Search { query } => {
                if !matches!(self.active_mode, ActiveMode::Overview(_)) {
                    if let Err(e) = self.open_overview_or_apps(OverlayViewMode::Overview, qh, eq) {
                        return IpcResponse::err(e);
                    }
                }
                if let ActiveMode::Overview(ov) = &mut self.active_mode {
                    ov.search_query = query;
                    ov.selected_index = 0;
                    ov.anim_progress = 1.0;
                    self.anim_start = None;
                    self.needs_redraw = true;
                }
                IpcResponse::ok_data(json!({ "mode": self.mode_name() }))
            }
            IpcCommand::ZoomIn => {
                self.zoom.sync_from(self.compositor_backend.as_ref());
                let next = self.zoom.next_in();
                match self.apply_zoom(next) {
                    Ok(()) => IpcResponse::ok_data(json!({ "zoom": next })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::ZoomOut => {
                self.zoom.sync_from(self.compositor_backend.as_ref());
                let next = self.zoom.next_out();
                match self.apply_zoom(next) {
                    Ok(()) => IpcResponse::ok_data(json!({ "zoom": next })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::ZoomReset => {
                let next = self.zoom.reset();
                match self.apply_zoom(next) {
                    Ok(()) => IpcResponse::ok_data(json!({ "zoom": next })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::ScreenshotRegion => {
                match self.open_screenshot_with_tool(ScreenshotTool::Select, qh, eq) {
                    Ok(()) => IpcResponse::ok_data(json!({ "mode": "screenshot" })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::ScreenshotOcr => {
                match self.open_screenshot_with_tool(ScreenshotTool::Ocr, qh, eq) {
                    Ok(()) => IpcResponse::ok_data(json!({ "mode": "screenshot-ocr" })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::OcrFull => {
                let was_open = !matches!(self.active_mode, ActiveMode::None);
                if was_open {
                    self.close_overlay();
                }
                self.hide_snap_preview();
                if was_open {
                    let _ = eq.roundtrip(self);
                }
                let Some(pm) = self.capture_active_output(qh, eq, 650) else {
                    return IpcResponse::err("failed to capture output");
                };
                match self.run_ocr_on_pixmap(&pm, qh) {
                    Ok((text, clip)) => IpcResponse::ok_data(json!({
                        "text": text,
                        "clipboard": clip
                    })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::ScreenshotFull => {
                let was_open = !matches!(self.active_mode, ActiveMode::None);
                if was_open {
                    self.close_overlay();
                }
                if was_open {
                    let _ = eq.roundtrip(self);
                }
                let Some(pm) = self.capture_active_output(qh, eq, 650) else {
                    return IpcResponse::err("failed to capture output");
                };
                match self.save_and_copy_screenshot(&pm, qh) {
                    Ok((path, bytes, clip)) => IpcResponse::ok_data(json!({
                        "path": path,
                        "bytes": bytes,
                        "clipboard": clip
                    })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            IpcCommand::WallpaperReload => {
                let fresh = Config::load();
                self.config.wallpaper_engine = fresh.wallpaper_engine;
                let hint = if self.config.wallpaper_engine.enabled
                    && !self.config.wallpaper_engine.bg.is_empty()
                {
                    Some(self.config.wallpaper_engine.bg.clone())
                } else {
                    None
                };
                self.wallpaper_cache.set_wpe_bg(hint);
                self.wallpaper_cache.invalidate();
                self.reusable_overview_bg = None;
                self.request_wpe_apply();
                IpcResponse::ok_msg("wallpaper reload scheduled")
            }
            IpcCommand::Status => {
                let win_count = self.current_windows().len();
                IpcResponse::ok_data(json!({
                    "compositor": self.compositor_backend.name(),
                    "mode": self.mode_name(),
                    "zoom": self.compositor_backend.get_zoom().unwrap_or_else(|| self.zoom.current()),
                    "windows": win_count,
                    "apps": self.apps.apps().len(),
                    "pid": std::process::id(),
                    "protocols": {
                        "layer_shell": self.layer_shell.is_some(),
                        "ext_image_copy_capture": self.ext_copy_mgr.is_some() && self.ext_out_src_mgr.is_some(),
                        "ext_toplevel_capture": self.ext_copy_mgr.is_some() && self.ext_top_src_mgr.is_some(),
                        "ext_data_control": self.ext_data_mgr.is_some(),
                        "ext_foreign_toplevel_list": self.ext_toplevel_list.is_some(),
                    }
                }))
            }
            IpcCommand::Quit => {
                self.close_overlay();
                self.quit_requested = true;
                IpcResponse::ok_msg("shutting down")
            }
        }
    }
}

pub fn run_daemon(config: Config) -> Result<(), String> {
    let (listener, sock_path) = bind_listener()?;
    let conn = Connection::connect_to_env()
        .map_err(|e| format!("failed to connect to Wayland display: {e}"))?;
    let display = conn.display();
    let mut eq: EventQueue<AppState> = conn.new_event_queue();
    let qh = eq.handle();

    let mut state = AppState::new(config);
    crate::ui::theme::refresh_system_theme(state.config.follow_system_theme);
    state.conn = Some(conn.clone());
    display.get_registry(&qh, ());
    // Two roundtrips ensure registry globals AND initial output/seat/toplevel events arrive.
    eq.roundtrip(&mut state)
        .map_err(|e| format!("wayland roundtrip 1 failed: {e}"))?;
    state.ensure_data_devices(&qh);
    eq.roundtrip(&mut state)
        .map_err(|e| format!("wayland roundtrip 2 failed: {e}"))?;

    // Prewarm overlay SHM buffer + scratch pixmap for the active output so first open has zero mmap stalls.
    let prewarm_aspect =
        if let (Some(shm), Some(out_idx)) = (state.shm.clone(), state.active_output_index()) {
            let o = &state.outputs[out_idx];
            let pw = o.width.max(320) as u32;
            let ph = o.height.max(200) as u32;
            let mut bufs = DoubleBuffer::new();
            bufs.prewarm_slot0(&shm, &qh, pw, ph, BufferSlot::Overlay(0));
            state.reusable_overlay_buffers = Some(bufs);
            state.reusable_overlay_scratch = Pixmap::new(pw, ph);
            pw as f32 / ph as f32
        } else {
            16.0 / 10.0
        };

    // Always-on conflict-free Wallpaper Engine initialization (preserves Strawhat's choice if set).
    state.init_wpe_on_startup();

    // Prewarm wallpaper derivatives and app icons on a background thread.
    let wall_cfg = state.config.wallpaper_path.clone();
    let wpe_hint =
        if state.config.wallpaper_engine.enabled && !state.config.wallpaper_engine.bg.is_empty() {
            Some(state.config.wallpaper_engine.bg.clone())
        } else {
            None
        };
    let icon_names: Vec<String> = state
        .apps
        .apps()
        .iter()
        .filter_map(|a| a.icon.clone().or_else(|| Some(a.name.clone())))
        .collect();
    let (tx, rx) = std::sync::mpsc::channel();
    state.prewarm_rx = Some(rx);
    std::thread::spawn(move || {
        let wallpaper = WallpaperCache::prewarm_assets(wall_cfg, wpe_hint, prewarm_aspect);
        let icons = IconCache::prewarm_for_icons(icon_names, 64);
        let _ = tx.send(PrewarmResult { wallpaper, icons });
    });

    eprintln!(
        "strawhat daemon ready: compositor={} outputs={} apps={} sock={}",
        state.compositor_backend.name(),
        state.outputs.len(),
        state.apps.apps().len(),
        sock_path.display()
    );

    let res = event_loop(&mut state, &conn, &mut eq, &qh, &listener);
    let _ = std::fs::remove_file(&sock_path);
    res
}

fn event_loop(
    state: &mut AppState,
    conn: &Connection,
    eq: &mut EventQueue<AppState>,
    qh: &QueueHandle<AppState>,
    listener: &UnixListener,
) -> Result<(), String> {
    while !state.quit_requested {
        eq.dispatch_pending(state)
            .map_err(|e| format!("wayland dispatch error: {e}"))?;

        // Process queued keyboard actions
        while !state.pending_actions.is_empty() {
            let acts = std::mem::take(&mut state.pending_actions);
            for act in acts {
                state.handle_key_action(act, qh, eq);
            }
        }

        // Check client-side key repeat
        if let Some(act) = state.kb.poll_repeat() {
            state.handle_key_action(act, qh, eq);
        }

        // Flush and roundtrip overlay destroy BEFORE focusing/raising the chosen window so
        // layer-unmap refocus never steals focus or resets z-order.
        if let Some((win, fallback_ws)) = state.pending_activate.take() {
            let _ = conn.flush();
            let _ = eq.roundtrip(state);
            state.activate_window_info(&win, &fallback_ws);
        }

        // Blink text caret gently for Overview search (uses partial SHM damage when settled!)
        if let ActiveMode::Overview(ov) = &mut state.active_mode {
            if state.last_caret_toggle.elapsed() >= Duration::from_millis(530) {
                ov.caret_visible = !ov.caret_visible;
                state.last_caret_toggle = Instant::now();
                if !state.needs_redraw
                    && state.anim_start.is_none()
                    && state.ws_anim_start.is_none()
                    && ov.drag_window.is_none()
                    && ov.drag_app.is_none()
                    && ov.open_folder.is_none()
                    && ov.app_menu.is_none()
                {
                    state.caret_only_redraw = true;
                }
                state.needs_redraw = true;
            }
        }

        // Close if compositor forcefully closed the layer surface
        if state
            .overlay
            .as_ref()
            .map(|o| o.closed_by_compositor)
            .unwrap_or(false)
        {
            state.close_overlay();
        }

        // Drain Hyprland socket2 events, poll async WPE worker, always-on Steam sync & playback policy
        state.poll_hypr_events();
        state.poll_wpe_worker();
        state.flush_debounced_wpe_apply();
        state.check_wpe_steam_sync();
        state.check_wpe_workshop_dirs_changed();
        state.evaluate_wpe_playback_policy();
        state.flush_wpe_playback_policy();

        // Collect background prewarm results non-blockingly when ready
        if let Some(rx) = state.prewarm_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    if let Some(wp) = res.wallpaper {
                        state.wallpaper_cache.apply_prewarmed(wp);
                    }
                    state.icons.merge_prewarmed(res.icons);
                    if state.reusable_overview_bg.is_none() {
                        if let Some(out_idx) = state.active_output_index() {
                            let o = &state.outputs[out_idx];
                            let pw = o.width.max(320) as u32;
                            let ph = o.height.max(200) as u32;
                            let ar = pw as f32 / ph as f32;
                            let (blur, _, _) = state.wallpaper_cache.get_overview_assets(ar);
                            if let Some(bg_pm) = build_overview_bg_pixmap(pw, ph, blur.as_ref()) {
                                state.reusable_overview_bg = Some((
                                    pw,
                                    ph,
                                    crate::ui::theme::current(),
                                    state.wallpaper_cache.generation(),
                                    bg_pm,
                                ));
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    state.prewarm_rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }

        if state.pending_open_apps {
            state.pending_open_apps = false;
            let _ = state.open_overview_or_apps(OverlayViewMode::AppGrid, qh, eq);
        }
        if state.pending_open_settings {
            state.pending_open_settings = false;
            let _ = state.open_settings(None, qh, eq);
        }
        state.poll_async_toplevel_captures(qh);

        // Sync desktop dock cleanly whenever compositor state changes
        if state.dock_dirty {
            state.dock_dirty = false;
            state.sync_dock(qh, eq);
        }

        // Advance dock auto-hide timer & animation
        if let Some(hide_at) = state.dock_hide_at {
            if Instant::now() >= hide_at {
                state.dock_hide_at = None;
                if !state.dock_hovered && state.dock_effective_autohide() {
                    state.dock_state.close_context_menu();
                    state.dock_state.set_hover(None);
                    state.dock_start_anim(0.0);
                }
            }
        }
        if let Some(start) = state.dock_anim_start {
            let dur_ms = if state.dock_target > 0.5 {
                105.0
            } else {
                110.0
            };
            let t = (start.elapsed().as_secs_f32() * 1000.0 / dur_ms).clamp(0.0, 1.0);
            let eased = if state.dock_target > 0.5 {
                ease_out_quart(t)
            } else {
                ease_out_cubic(t)
            };
            state.dock_progress =
                state.dock_anim_from + (state.dock_target - state.dock_anim_from) * eased;
            state.dock_needs_render = true;
            if t >= 1.0 {
                state.dock_progress = state.dock_target;
                state.dock_anim_start = None;
            }
        }
        let mut waiting_dock_frame = false;
        if state.dock_needs_render {
            let wait_dock_frame = state.dock_anim_start.is_some()
                && state
                    .dock_surf
                    .as_ref()
                    .map(|d| {
                        d.frame_pending && d.last_commit.elapsed() < Duration::from_millis(120)
                    })
                    .unwrap_or(false);
            if wait_dock_frame {
                waiting_dock_frame = true;
            } else {
                state.render_dock(qh);
            }
        }

        // Render if dirty, always paced to display vsync (with 120ms safety cap under heavy load)
        let mut waiting_overlay_frame = false;
        if state.needs_redraw {
            let wait_frame = state
                .overlay
                .as_ref()
                .map(|o| o.frame_pending && o.last_commit.elapsed() < Duration::from_millis(120))
                .unwrap_or(false);
            if wait_frame {
                waiting_overlay_frame = true;
            } else {
                state.render_if_needed(qh);
            }
        }

        let _ = conn.flush();

        // Compute minimal sleep deadline (None = infinite sleep at 0.0% CPU when idle!)
        let mut timeout_ms: Option<i64> = None;
        let mut bump = |ms: i64| {
            let clamped = ms.max(1);
            timeout_ms = Some(match timeout_ms {
                Some(cur) => cur.min(clamped),
                None => clamped,
            });
        };
        if let Some(rep) = state.kb.next_repeat_deadline() {
            let d = rep.saturating_duration_since(Instant::now());
            bump(d.as_millis() as i64);
        }
        if matches!(state.active_mode, ActiveMode::Overview(_)) {
            let next_caret =
                Duration::from_millis(530).saturating_sub(state.last_caret_toggle.elapsed());
            bump(next_caret.as_millis() as i64);
        }
        if state.wpe_steam_config_path.is_some()
            || matches!(
                &state.active_mode,
                ActiveMode::Settings(st) if st.tab == SettingsTab::Wallpapers
            )
        {
            bump(2000);
        }
        if let Some((_, _, deadline)) = state.wpe_policy_pending {
            let d = deadline.saturating_duration_since(Instant::now());
            bump(d.as_millis() as i64);
        }
        if state.config.wallpaper_engine.enabled
            && state.config.wallpaper_engine.on_battery
                != crate::config::WpePlaybackAction::KeepRunning
        {
            bump(5000);
        }
        if let Some(deadline) = state.wpe_pending_apply_at {
            let d = deadline.saturating_duration_since(Instant::now());
            bump(d.as_millis() as i64);
        }
        if state.wpe_busy || state.wpe_scanning {
            bump(50);
        }
        if waiting_overlay_frame {
            if let Some(ov) = &state.overlay {
                let rem = Duration::from_millis(120).saturating_sub(ov.last_commit.elapsed());
                bump(rem.as_millis() as i64);
            }
        } else if state.anim_start.is_some() || state.ws_anim_start.is_some() {
            bump(8);
        }
        if let Some(hide_at) = state.dock_hide_at {
            let d = hide_at.saturating_duration_since(Instant::now());
            bump(d.as_millis() as i64);
        }
        if waiting_dock_frame {
            if let Some(d) = &state.dock_surf {
                let rem = Duration::from_millis(120).saturating_sub(d.last_commit.elapsed());
                bump(rem.as_millis() as i64);
            }
        } else if state.dock_anim_start.is_some() {
            bump(8);
        }
        if !state.async_cap_map.is_empty() {
            bump(16);
        }
        if state.prewarm_rx.is_some() {
            bump(100);
        }

        let ipc_fd = unsafe { BorrowedFd::borrow_raw(listener.as_raw_fd()) };
        if let Some(guard) = eq.prepare_read() {
            let wl_fd = guard.connection_fd();
            let ts = timeout_ms.map(|ms| rustix::event::Timespec {
                tv_sec: ms / 1000,
                tv_nsec: (ms % 1000) * 1_000_000,
            });
            let (wl_ready, ipc_ready, hypr_ready) = if let Some(hstream) = &state.hypr_events {
                let hfd = unsafe { BorrowedFd::borrow_raw(hstream.as_raw_fd()) };
                let mut fds = [
                    PollFd::new(&wl_fd, PollFlags::IN),
                    PollFd::new(&ipc_fd, PollFlags::IN),
                    PollFd::new(&hfd, PollFlags::IN),
                ];
                let _ = poll(&mut fds, ts.as_ref());
                (
                    fds[0].revents().contains(PollFlags::IN),
                    fds[1].revents().contains(PollFlags::IN),
                    fds[2].revents().contains(PollFlags::IN),
                )
            } else {
                let mut fds = [
                    PollFd::new(&wl_fd, PollFlags::IN),
                    PollFd::new(&ipc_fd, PollFlags::IN),
                ];
                let _ = poll(&mut fds, ts.as_ref());
                (
                    fds[0].revents().contains(PollFlags::IN),
                    fds[1].revents().contains(PollFlags::IN),
                    false,
                )
            };
            if wl_ready {
                let _ = guard.read();
            } else {
                drop(guard);
            }
            if hypr_ready {
                state.poll_hypr_events();
            }
            if ipc_ready {
                accept_ipc_requests(listener, state, qh, eq);
            }
        } else {
            // Wayland queue already has pending events; still drain IPC non-blockingly
            accept_ipc_requests(listener, state, qh, eq);
        }
    }
    Ok(())
}

fn open_hypr_socket2() -> Option<UnixStream> {
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let hypr_dir = std::path::PathBuf::from(&runtime).join("hypr");
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    if sig.is_empty() {
        return None;
    }
    let path = hypr_dir.join(sig).join(".socket2.sock");
    if !path.exists() {
        return None;
    }
    let stream = UnixStream::connect(path).ok()?;
    let _ = stream.set_nonblocking(true);
    Some(stream)
}

fn is_dock_sync_event(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "activewindowv2>>",
        "openwindow>>",
        "closewindow>>",
        "movewindow>>",
        "movewindowv2>>",
        "changefloatingmode>>",
        "fullscreen>>",
        "workspace>>",
        "workspacev2>>",
        "configreloaded>>",
    ];
    PREFIXES.iter().any(|p| line.starts_with(p))
}

fn accept_ipc_requests(
    listener: &UnixListener,
    state: &mut AppState,
    qh: &QueueHandle<AppState>,
    eq: &mut EventQueue<AppState>,
) {
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(cmd) = read_command(&mut stream) {
                    let resp = state.handle_ipc(cmd, qh, eq);
                    if state.needs_redraw {
                        state.render_if_needed(qh);
                        if let Some(conn) = &state.conn {
                            let _ = conn.flush();
                        }
                    }
                    write_response(&mut stream, &resp);
                } else {
                    write_response(&mut stream, &IpcResponse::err("invalid command"));
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(_) => break,
        }
    }
}

// ============================================================
// Wayland Dispatch Implementations
// ============================================================
