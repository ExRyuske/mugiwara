use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DockFullscreenMode {
    Normal,
    Hidden,
    OverFullscreen,
}

pub(super) fn compute_dock_fs_policy(
    wins: &[crate::compositor::WindowInfo],
    active_ws_ids: &[String],
    focused_monitor: Option<&str>,
) -> DockFullscreenMode {
    let ws_wins: Vec<&crate::compositor::WindowInfo> = wins
        .iter()
        .filter(|w| {
            !w.minimized && (active_ws_ids.is_empty() || active_ws_ids.contains(&w.workspace_id))
        })
        .collect();
    let has_mon_names = ws_wins.iter().any(|w| !w.monitor.is_empty());
    let scoped: Vec<&crate::compositor::WindowInfo> = if has_mon_names {
        if let Some(mon) = focused_monitor.filter(|m| !m.is_empty()) {
            ws_wins.into_iter().filter(|w| w.monitor == mon).collect()
        } else {
            ws_wins
        }
    } else {
        ws_wins
    };
    if !scoped.iter().any(|w| w.fullscreen) {
        return DockFullscreenMode::Normal;
    }
    if scoped.iter().any(|w| !w.fullscreen && w.focused) {
        DockFullscreenMode::OverFullscreen
    } else {
        DockFullscreenMode::Hidden
    }
}

impl AppState {
    pub(super) fn dock_effective_autohide(&self) -> bool {
        self.config.dock_autohide || self.dock_over_fullscreen
    }

    pub(super) fn hide_dock(&mut self) {
        self.dock_state.close_context_menu();
        self.dock_over_fullscreen = false;
        self.dock_hovered = false;
        self.dock_hide_at = None;
        self.dock_anim_start = None;
        self.dock_needs_render = false;
        self.dock_anim_cache = None;
        self.dock_last_sig = 0;
        if let Some(d) = self.dock_surf.take() {
            d.destroy();
        }
        if self.pointer_surface == PointerSurface::Dock {
            self.pointer_surface = PointerSurface::None;
        }
    }

    pub(super) fn dock_start_anim(&mut self, target: f32) {
        let target = target.clamp(0.0, 1.0);
        if (self.dock_target - target).abs() < 1e-4 {
            return;
        }
        self.dock_anim_from = self.dock_progress;
        self.dock_target = target;
        self.dock_anim_start = Some(Instant::now());
        self.dock_needs_render = true;
    }

    pub(super) fn dock_reveal(&mut self, qh: &QueueHandle<Self>) {
        if !self.dock_effective_autohide() || self.dock_drag_suppressed {
            return;
        }
        self.dock_hide_at = None;
        let was_hidden = self.dock_progress <= 0.001 && self.dock_target < 0.5;
        if self.dock_target < 0.5 || (self.dock_progress < 0.999 && self.dock_anim_start.is_none())
        {
            self.dock_start_anim(1.0);
            if was_hidden {
                self.render_dock(qh);
            }
        }
    }

    pub(super) fn dock_schedule_hide(&mut self) {
        if !self.dock_effective_autohide() || self.dock_hovered || self.dock_state.drag.is_some() {
            return;
        }
        let delay_ms = if self.dock_state.context_menu.is_some() {
            380
        } else {
            200
        };
        self.dock_hide_at = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    pub(super) fn compute_ui_density(logical_h: u32, override_scale: Option<f32>) -> f32 {
        if let Some(ov_scale) = override_scale {
            if ov_scale.is_finite() && ov_scale > 0.0 {
                return ov_scale.clamp(0.75, 2.5);
            }
        }
        (1.06 + ((logical_h as f32 - 800.0).max(0.0) / 640.0) * 0.24).clamp(1.06, 1.60)
    }

    pub(super) fn effective_output_scale(&self, out_idx: Option<usize>) -> f32 {
        let mons = self.compositor_backend.monitors();
        if let Some(idx) = out_idx {
            let name = &self.outputs[idx].name;
            if let Some(m) = mons.iter().find(|m| !name.is_empty() && m.name == *name) {
                if m.scale.is_finite() && m.scale > 0.0 {
                    return (m.scale as f32).clamp(1.0, 4.0);
                }
            }
            return self.outputs[idx].scale.max(1) as f32;
        }
        if let Some(m) = mons.iter().find(|m| m.focused).or_else(|| mons.first()) {
            if m.scale.is_finite() && m.scale > 0.0 {
                return (m.scale as f32).clamp(1.0, 4.0);
            }
        }
        1.0
    }

    pub(super) fn commit_dock_reorder(
        &mut self,
        items: &[DockItem],
        from_idx: usize,
        to_idx: usize,
        pinned_count: usize,
    ) {
        if from_idx == to_idx || from_idx >= items.len() {
            return;
        }
        let dragged = &items[from_idx];
        let pin_key = dragged
            .desktop_id
            .clone()
            .unwrap_or_else(|| dragged.key.clone());
        if from_idx < pinned_count {
            let target = to_idx.min(pinned_count.saturating_sub(1));
            self.config.move_or_insert_pinned(&pin_key, target);
        } else if to_idx < pinned_count {
            self.config
                .move_or_insert_pinned(&pin_key, to_idx.min(pinned_count));
        } else {
            let mut order: Vec<String> = items
                .iter()
                .skip(pinned_count)
                .map(|it| it.key.clone())
                .collect();
            let rel_from = from_idx - pinned_count;
            let rel_to = (to_idx - pinned_count).min(order.len().saturating_sub(1));
            let moved = order.remove(rel_from);
            order.insert(rel_to, moved);
            self.dock_state.unpinned_order = order.clone();
            if let ActiveMode::Overview(ov) = &mut self.active_mode {
                ov.dock.unpinned_order = order;
            }
        }
    }

    pub(super) fn sync_dock(&mut self, qh: &QueueHandle<Self>, eq: &mut EventQueue<Self>) {
        if !self.config.dock_enabled || !matches!(self.active_mode, ActiveMode::None) {
            self.hide_dock();
            return;
        }
        let wins = self.current_windows();
        let workspaces = self.current_workspaces(&wins);
        let active_ws_ids: Vec<String> = workspaces
            .iter()
            .filter(|w| w.active)
            .map(|w| w.id.clone())
            .collect();
        let out_idx = self.active_output_index();
        let focused_mon: Option<String> = out_idx
            .and_then(|i| {
                let n = &self.outputs[i].name;
                (!n.is_empty()).then(|| n.clone())
            })
            .or_else(|| {
                self.compositor_backend
                    .monitors()
                    .into_iter()
                    .find(|m| m.focused)
                    .map(|m| m.name)
                    .filter(|n| !n.is_empty())
            });
        let fs_mode = compute_dock_fs_policy(&wins, &active_ws_ids, focused_mon.as_deref());
        if fs_mode == DockFullscreenMode::Hidden {
            self.hide_dock();
            return;
        }
        let over_fs = fs_mode == DockFullscreenMode::OverFullscreen;
        let eff_autohide = self.config.dock_autohide || over_fs;
        let mode_changed = self.dock_over_fullscreen != over_fs;

        let (Some(compositor), Some(layer_shell)) =
            (self.compositor.clone(), self.layer_shell.clone())
        else {
            return;
        };
        let theme_changed = crate::ui::theme::refresh_system_theme(self.config.follow_system_theme);
        if theme_changed {
            self.dock_anim_cache = None;
            self.dock_needs_render = true;
        }
        self.dock_state
            .rebuild(&self.config.pinned_apps, &wins, &self.apps);

        let initial_scale = self.effective_output_scale(out_idx);
        let cur_scale = self
            .dock_surf
            .as_ref()
            .map(|d| d.scale_num)
            .unwrap_or(initial_scale);
        let (output_logical_w, output_logical_h) = out_idx
            .map(|i| {
                (
                    ((self.outputs[i].width as f32) / cur_scale)
                        .round()
                        .max(320.0) as u32,
                    ((self.outputs[i].height as f32) / cur_scale)
                        .round()
                        .max(200.0) as u32,
                )
            })
            .unwrap_or((1280, 800));
        let density = Self::compute_ui_density(output_logical_h, self.config.ui_scale);
        let pill_w_logical = self.dock_state.compute_pill_width(density);
        let target_w = ((pill_w_logical + 220.0 * density).ceil() as u32)
            .min(output_logical_w)
            .max(320);
        let target_h = (176.0 * density).ceil() as u32;

        // Hash dock visual signature so unchanged compositor events never trigger SHM uploads.
        let mut sig: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |b: &[u8]| {
            for &x in b {
                sig ^= x as u64;
                sig = sig.wrapping_mul(0x0100_0000_01b3);
            }
        };
        mix(&target_w.to_le_bytes());
        mix(&target_h.to_le_bytes());
        mix(&(cur_scale.to_bits()).to_le_bytes());
        mix(&[eff_autohide as u8, over_fs as u8, theme_changed as u8]);
        for it in &self.dock_state.items {
            mix(it.key.as_bytes());
            mix(&[
                it.pinned as u8,
                it.has_focused as u8,
                it.all_minimized as u8,
                it.window_ids.len() as u8,
            ]);
        }

        let needs_create = mode_changed
            || self
                .dock_surf
                .as_ref()
                .map(|d| d.closed_by_compositor)
                .unwrap_or(true);
        if !needs_create && sig == self.dock_last_sig && !theme_changed {
            return;
        }
        self.dock_last_sig = sig;
        self.dock_anim_cache = None;
        if needs_create {
            if let Some(old) = self.dock_surf.take() {
                old.destroy();
            }
            self.dock_over_fullscreen = over_fs;
            let wl_out = out_idx.map(|i| self.outputs[i].output.clone());
            if eff_autohide {
                self.dock_progress = 0.0;
                self.dock_anim_from = 0.0;
                self.dock_target = 0.0;
                self.dock_anim_start = None;
                self.dock_hide_at = None;
                self.dock_hovered = false;
            } else {
                self.dock_progress = 1.0;
                self.dock_anim_from = 1.0;
                self.dock_target = 1.0;
                self.dock_anim_start = None;
                self.dock_hide_at = None;
            }
            self.dock_surf = Some(LayerSurfaceBuf::create(
                &compositor,
                &layer_shell,
                self.viewporter.as_ref(),
                self.frac_scale_mgr.as_ref(),
                Some(FracScaleTarget::Dock),
                wl_out.as_ref(),
                if over_fs {
                    zwlr_layer_shell_v1::Layer::Overlay
                } else {
                    zwlr_layer_shell_v1::Layer::Top
                },
                "strawhat-dock",
                zwlr_layer_surface_v1::Anchor::Bottom,
                if eff_autohide {
                    0
                } else {
                    (64.0 * density).round() as i32
                },
                zwlr_layer_surface_v1::KeyboardInteractivity::None,
                (target_w, target_h),
                None,
                false,
                target_w,
                target_h,
                initial_scale,
                qh,
            ));
            let deadline = Instant::now() + Duration::from_millis(120);
            while Instant::now() < deadline {
                let _ = eq.roundtrip(self);
                if self
                    .dock_surf
                    .as_ref()
                    .map(|d| d.configured)
                    .unwrap_or(true)
                {
                    break;
                }
            }
        } else if let Some(d) = self.dock_surf.as_mut() {
            if d.logical_w != target_w || d.logical_h != target_h {
                d.logical_w = target_w;
                d.logical_h = target_h;
                d.layer.set_size(target_w, target_h);
            }
        }
        self.render_dock(qh);
    }

    pub(super) fn render_dock(&mut self, qh: &QueueHandle<Self>) {
        self.dock_needs_render = false;
        let (Some(shm), Some(compositor)) = (self.shm.clone(), self.compositor.clone()) else {
            return;
        };
        let active_out_idx = self.active_output_index();
        let eff_autohide = self.dock_effective_autohide();
        let Some(d) = self.dock_surf.as_mut() else {
            return;
        };
        if d.closed_by_compositor {
            return;
        }
        let buf_scale = d.scale_num.max(1.0);
        let out_h = active_out_idx
            .map(|i| {
                ((self.outputs[i].height as f32) / buf_scale)
                    .round()
                    .max(200.0) as u32
            })
            .unwrap_or(800);
        let density = Self::compute_ui_density(out_h, self.config.ui_scale);
        let ui_scale = buf_scale * density;
        let (lw, lh) = (d.logical_w.max(1), d.logical_h.max(1));
        let (pw, ph) = d.physical_size();
        let Some(mut pixmap) = d.take_scratch(pw, ph) else {
            return;
        };
        pixmap.fill(Color::TRANSPARENT);

        let progress = if eff_autohide {
            self.dock_progress.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let pill_w_phys = self
            .dock_state
            .compute_pill_width(ui_scale)
            .min((pw as f32 - 16.0 * ui_scale).max(80.0));
        let pill_w_log = pill_w_phys / buf_scale;
        let pill_x_log = ((lw as f32 - pill_w_log) * 0.5).max(8.0);

        let region = compositor.create_region(qh, ());
        if progress <= 0.001 {
            if self.dock_target > 0.5 {
                let land_h = ((66.0 * density).round() as i32).min(lh as i32);
                region.add(
                    pill_x_log.floor() as i32,
                    (lh as i32 - land_h).max(0),
                    pill_w_log.ceil().max(1.0) as i32,
                    land_h,
                );
            } else if !self.dock_drag_suppressed {
                let tw = pill_w_log.max(220.0).min(lw as f32);
                let tx = ((lw as f32 - tw) * 0.5).max(0.0);
                let th = 2i32.min(lh as i32);
                region.add(
                    tx.floor() as i32,
                    (lh as i32 - th).max(0),
                    tw.ceil().max(1.0) as i32,
                    th,
                );
            }
        } else {
            if progress >= 0.999 {
                self.dock_state.render(
                    &mut pixmap,
                    ui_scale,
                    &mut self.text,
                    &mut self.icons,
                    false,
                );
                self.dock_anim_cache = Some(pixmap.clone());
            } else {
                let need_cache = self
                    .dock_anim_cache
                    .as_ref()
                    .map(|c| c.width() != pw || c.height() != ph)
                    .unwrap_or(true);
                if need_cache {
                    if let Some(mut tmp) = Pixmap::new(pw, ph) {
                        tmp.fill(Color::TRANSPARENT);
                        self.dock_state.render(
                            &mut tmp,
                            ui_scale,
                            &mut self.text,
                            &mut self.icons,
                            false,
                        );
                        self.dock_anim_cache = Some(tmp);
                    }
                }
                if let Some(cached) = &self.dock_anim_cache {
                    let dy = (1.0 - progress) * 68.0 * ui_scale;
                    let paint = PixmapPaint {
                        opacity: progress,
                        ..PixmapPaint::default()
                    };
                    pixmap.draw_pixmap(
                        0,
                        0,
                        cached.as_ref(),
                        &paint,
                        Transform::from_translate(0.0, dy),
                        None,
                    );
                }
            }
            if !eff_autohide || self.dock_target > 0.5 {
                for rect in self.dock_state.desktop_input_rects(ph as f32) {
                    region.add(
                        (rect.x / buf_scale).floor() as i32,
                        (rect.y / buf_scale).floor() as i32,
                        (rect.w / buf_scale).ceil().max(1.0) as i32,
                        (rect.h / buf_scale).ceil().max(1.0) as i32,
                    );
                }
            } else if !self.dock_drag_suppressed {
                let tw = pill_w_log.max(220.0).min(lw as f32);
                let tx = ((lw as f32 - tw) * 0.5).max(0.0);
                let th = 2i32.min(lh as i32);
                region.add(
                    tx.floor() as i32,
                    (lh as i32 - th).max(0),
                    tw.ceil().max(1.0) as i32,
                    th,
                );
            }
        }

        d.surface.set_input_region(Some(&region));
        region.destroy();

        let cb = self
            .dock_anim_start
            .is_some()
            .then_some(CallbackKind::DockFrame);
        d.commit_pixmap(&shm, qh, &pixmap, BufferSlot::Dock, cb);
        d.scratch = Some(pixmap);
    }

    pub(super) fn handle_dock_motion(&mut self, sx: f32, sy: f32, _qh: &QueueHandle<Self>) {
        let scale = self
            .dock_surf
            .as_ref()
            .map(|d| d.scale_num.max(1.0))
            .unwrap_or(1.0);
        let px = sx * scale;
        let py = sy * scale;
        if self.dock_state.drag.is_some() {
            let changed = self.dock_state.update_drag(px, scale);
            let shape = if self
                .dock_state
                .drag
                .as_ref()
                .map(|d| d.active)
                .unwrap_or(false)
            {
                wp_cursor_shape_device_v1::Shape::Grabbing
            } else {
                wp_cursor_shape_device_v1::Shape::Pointer
            };
            self.set_cursor_shape(shape);
            if changed {
                self.dock_anim_cache = None;
                self.dock_needs_render = true;
            }
            return;
        }
        let hit = self.dock_state.hit_test(px, py);
        let shape = if hit.is_some() {
            wp_cursor_shape_device_v1::Shape::Pointer
        } else {
            wp_cursor_shape_device_v1::Shape::Default
        };
        self.set_cursor_shape(shape);
        if self.dock_state.set_hover(hit) {
            self.dock_anim_cache = None;
            self.dock_needs_render = true;
        }
    }

    pub(super) fn launch_desktop_id(&self, desktop_id: &str) {
        if let Some(app) = self.apps.find_by_id(desktop_id) {
            let _ = launch_app(app);
        }
    }

    pub(super) fn activate_dock_item(
        &mut self,
        key: &str,
        desktop_id: Option<&str>,
        window_ids: &[String],
        minimize_if_single_focused: bool,
    ) {
        if window_ids.is_empty() {
            if let Some(did) = desktop_id {
                self.launch_desktop_id(did);
            }
            return;
        }
        let all_wins = self.current_windows();
        let mut matches: Vec<WindowInfo> = all_wins
            .into_iter()
            .filter(|w| window_ids.contains(&w.id))
            .collect();
        if matches.is_empty() {
            if let Some(did) = desktop_id {
                self.launch_desktop_id(did);
            }
            return;
        }
        matches.sort_by(|a, b| a.id.cmp(&b.id));
        if minimize_if_single_focused
            && matches.len() == 1
            && matches[0].focused
            && !matches[0].minimized
        {
            let _ = self
                .wm
                .minimize_window_by_id(self.compositor_backend.as_ref(), &matches[0].id);
            self.dock_dirty = true;
            return;
        }
        let target = if let Some(min_win) = matches.iter().find(|w| w.minimized) {
            min_win.clone()
        } else if matches.len() == 1 {
            matches[0].clone()
        } else {
            let cur_pos = matches.iter().position(|w| w.focused);
            let next_idx = cur_pos.map(|p| (p + 1) % matches.len()).unwrap_or_else(|| {
                self.dock_cycle_idx.get(key).copied().unwrap_or(0) % matches.len()
            });
            self.dock_cycle_idx.insert(key.to_string(), next_idx);
            matches[next_idx].clone()
        };
        let fallback_ws = self
            .wm
            .origin_workspace(&target.id)
            .map(String::from)
            .unwrap_or_else(|| "1".to_string());
        self.pending_activate = Some((target, fallback_ws));
    }

    pub(super) fn handle_dock_button(
        &mut self,
        button: u32,
        pressed: bool,
        qh: &QueueHandle<Self>,
    ) {
        const BTN_LEFT: u32 = 272;
        const BTN_RIGHT: u32 = 273;
        let scale = self
            .dock_surf
            .as_ref()
            .map(|d| d.scale_num.max(1.0))
            .unwrap_or(1.0);
        let px = self.pointer_x * scale;
        let py = self.pointer_y * scale;
        if !pressed {
            if button == BTN_LEFT {
                if let Some((from_idx, to_idx, was_active)) = self.dock_state.finish_drag() {
                    if was_active {
                        let items = self.dock_state.items.clone();
                        let pinned_n = self.dock_state.pinned_count();
                        self.commit_dock_reorder(&items, from_idx, to_idx, pinned_n);
                        self.dock_dirty = true;
                        self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Pointer);
                    } else if let Some(item) = self.dock_state.items.get(from_idx).cloned() {
                        self.dock_state.close_context_menu();
                        self.activate_dock_item(
                            &item.key,
                            item.desktop_id.as_deref(),
                            &item.window_ids,
                            true,
                        );
                    }
                    if !self.dock_hovered {
                        self.dock_schedule_hide();
                    }
                }
            }
            return;
        }
        if self.dock_effective_autohide() && self.dock_progress < 0.35 {
            return;
        }
        let Some(hit) = self.dock_state.hit_test(px, py) else {
            if self.dock_state.close_context_menu() {
                self.render_dock(qh);
            }
            return;
        };
        if button == BTN_RIGHT {
            if let DockHit::App(idx) = hit {
                self.dock_state.open_context_menu(idx);
                self.dock_anim_cache = None;
                self.render_dock(qh);
            }
            return;
        }
        if button != BTN_LEFT {
            return;
        }
        match hit {
            DockHit::App(idx) => {
                self.dock_state.begin_drag(idx, px);
            }
            DockHit::AppsLauncher => {
                self.dock_state.close_context_menu();
                self.pending_open_apps = true;
            }
            DockHit::Settings => {
                self.dock_state.close_context_menu();
                self.pending_open_settings = true;
            }
            DockHit::MenuPin(idx) => {
                if let Some(item) = self.dock_state.items.get(idx).cloned() {
                    let pin_key = item.desktop_id.unwrap_or(item.key);
                    self.config.toggle_pin(&pin_key);
                }
                self.dock_state.close_context_menu();
                self.dock_dirty = true;
            }
            DockHit::MenuNewWindow(idx) => {
                if let Some(item) = self.dock_state.items.get(idx).cloned() {
                    if let Some(did) = item.desktop_id {
                        self.launch_desktop_id(&did);
                    }
                }
                self.dock_state.close_context_menu();
                self.render_dock(qh);
            }
            DockHit::MenuClose(idx) => {
                if let Some(item) = self.dock_state.items.get(idx).cloned() {
                    for wid in item.window_ids {
                        let _ = self.compositor_backend.close_window(&wid);
                    }
                }
                self.dock_state.close_context_menu();
                self.dock_dirty = true;
            }
        }
    }

    pub(super) fn hide_snap_preview(&mut self) {
        if let Some(sp) = self.snap_preview.take() {
            sp.destroy();
        }
    }

    pub(super) fn show_or_update_snap_preview(
        &mut self,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
        zone: SnapState,
        wa: (i32, i32, i32, i32),
    ) {
        let g = compute_target_geom(wa, zone, self.wm.snap_gap());
        let (Some(compositor), Some(layer_shell), Some(shm)) = (
            self.compositor.clone(),
            self.layer_shell.clone(),
            self.shm.clone(),
        ) else {
            return;
        };

        if self.snap_preview.is_none() {
            let out_idx = self.active_output_index();
            let wl_out = out_idx.map(|i| self.outputs[i].output.clone());
            let (fw, fh) = out_idx
                .map(|i| {
                    (
                        self.outputs[i].width.max(320) as u32,
                        self.outputs[i].height.max(200) as u32,
                    )
                })
                .unwrap_or((1280, 800));
            use zwlr_layer_surface_v1::Anchor;
            self.snap_preview = Some(LayerSurfaceBuf::create(
                &compositor,
                &layer_shell,
                None,
                None,
                None,
                wl_out.as_ref(),
                zwlr_layer_shell_v1::Layer::Top,
                "strawhat-snap",
                Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
                -1,
                zwlr_layer_surface_v1::KeyboardInteractivity::None,
                (0, 0),
                None,
                true,
                fw,
                fh,
                1.0,
                qh,
            ));
            let deadline = Instant::now() + Duration::from_millis(120);
            while Instant::now() < deadline {
                let _ = eq.roundtrip(self);
                if self
                    .snap_preview
                    .as_ref()
                    .map(|s| s.configured)
                    .unwrap_or(true)
                {
                    break;
                }
            }
        }

        let Some(sp) = self.snap_preview.as_mut() else {
            return;
        };
        let (pw, ph) = (sp.logical_w.max(1), sp.logical_h.max(1));
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };
        render_snap_preview(
            &mut pixmap,
            RectF {
                x: g.x as f32,
                y: g.y as f32,
                w: g.w as f32,
                h: g.h as f32,
            },
            1.0,
        );
        sp.commit_pixmap(&shm, qh, &pixmap, BufferSlot::SnapPreview, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::WindowInfo;

    fn mk_win(
        id: &str,
        ws: &str,
        mon: &str,
        fullscreen: bool,
        focused: bool,
        minimized: bool,
    ) -> WindowInfo {
        WindowInfo {
            id: id.into(),
            stable_id: None,
            title: id.into(),
            app_id: "test".into(),
            workspace_id: ws.into(),
            monitor: mon.into(),
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            focused,
            floating: !fullscreen,
            fullscreen,
            minimized,
        }
    }

    #[test]
    fn computes_dock_fullscreen_policy_for_all_scenarios() {
        let active = vec!["1".to_string()];

        // Normal (no fullscreen)
        assert_eq!(
            compute_dock_fs_policy(
                &[mk_win("a", "1", "DP-1", false, true, false)],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Normal
        );

        // Fullscreen focused
        assert_eq!(
            compute_dock_fs_policy(
                &[mk_win("fs", "1", "DP-1", true, true, false)],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Hidden
        );

        // Fullscreen + unfocused floating window
        assert_eq!(
            compute_dock_fs_policy(
                &[
                    mk_win("fs", "1", "DP-1", true, true, false),
                    mk_win("fl", "1", "DP-1", false, false, false),
                ],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Hidden
        );

        // Fullscreen + focused floating window -> OverFullscreen
        assert_eq!(
            compute_dock_fs_policy(
                &[
                    mk_win("fs", "1", "DP-1", true, false, false),
                    mk_win("fl", "1", "DP-1", false, true, false),
                ],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::OverFullscreen
        );

        // Fullscreen on inactive workspace
        assert_eq!(
            compute_dock_fs_policy(
                &[
                    mk_win("fs", "2", "DP-1", true, true, false),
                    mk_win("a", "1", "DP-1", false, true, false),
                ],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Normal
        );

        // Fullscreen on other monitor
        assert_eq!(
            compute_dock_fs_policy(
                &[
                    mk_win("fs", "1", "HDMI-A-1", true, false, false),
                    mk_win("a", "1", "DP-1", false, true, false),
                ],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Normal
        );

        // Minimized fullscreen window
        assert_eq!(
            compute_dock_fs_policy(
                &[mk_win("fs", "1", "DP-1", true, true, true)],
                &active,
                Some("DP-1")
            ),
            DockFullscreenMode::Normal
        );
    }
}
