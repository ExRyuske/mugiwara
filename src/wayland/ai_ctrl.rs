use super::*;
use crate::ai::opencode::{base64_encode, encode_jpeg_scaled};
use crate::ai::{AiToMain, MainToAi};
use crate::ui::assistant::{
    compute_ai_prompt_size, render_ai_overlay, render_ai_prompt_bar, AiPromptHit,
};
use crate::wayland::virtual_input::parse_button;
use serde_json::Value;

impl AppState {
    pub(super) fn sync_ai_surfaces(&mut self, qh: &QueueHandle<Self>, eq: &mut EventQueue<Self>) {
        let need_overlay = self.ai.hud.has_overlay_visuals();
        if !need_overlay {
            if let Some(surf) = self.ai_overlay_surf.take() {
                surf.destroy();
            }
        } else if self.ai_overlay_surf.is_none() {
            if let (Some(compositor), Some(layer_shell)) =
                (self.compositor.clone(), self.layer_shell.clone())
            {
                let out_idx = self.active_output_index();
                let wl_out = out_idx.map(|i| self.outputs[i].output.clone());
                let initial_scale = self.effective_output_scale(out_idx);
                let (fw, fh) = out_idx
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
                // ALWAYS click-through (empty input region) & KeyboardInteractivity::None -> 0 input lag!
                self.ai_overlay_surf = Some(LayerSurfaceBuf::create(
                    &compositor,
                    &layer_shell,
                    self.viewporter.as_ref(),
                    self.frac_scale_mgr.as_ref(),
                    Some(FracScaleTarget::AiOverlay),
                    wl_out.as_ref(),
                    zwlr_layer_shell_v1::Layer::Overlay,
                    "strawhat-ai-overlay",
                    Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
                    -1,
                    zwlr_layer_surface_v1::KeyboardInteractivity::None,
                    (0, 0),
                    None,
                    true,
                    fw,
                    fh,
                    initial_scale,
                    qh,
                ));
                let deadline = Instant::now() + Duration::from_millis(120);
                while Instant::now() < deadline {
                    let _ = eq.roundtrip(self);
                    if self
                        .ai_overlay_surf
                        .as_ref()
                        .map(|s| s.configured || s.closed_by_compositor)
                        .unwrap_or(true)
                    {
                        break;
                    }
                }
                self.ai_overlay_dirty = true;
            }
        }

        let need_prompt = self.ai.hud.has_prompt_window();
        if !need_prompt {
            self.ai_prompt_drag = None;
            self.ai_prompt_kb_mode = zwlr_layer_surface_v1::KeyboardInteractivity::None;
            self.ai_prompt_kb_focused = false;
            if let Some(surf) = self.ai_prompt_surf.take() {
                surf.destroy();
            }
            if self.pointer_surface == PointerSurface::AiPrompt {
                self.pointer_surface = PointerSurface::None;
            }
            self.ai_prompt_hits.clear();
        } else {
            let out_idx = self.active_output_index();
            let (out_w, out_h) = out_idx
                .map(|i| {
                    let o = &self.outputs[i];
                    let sc = o.scale.max(1);
                    (
                        (o.width / sc).max(320) as u32,
                        (o.height / sc).max(200) as u32,
                    )
                })
                .unwrap_or((1280, 800));
            let prev_w = self.ai.hud.prompt_w;
            let prev_x = self.ai.hud.prompt_x;
            let (want_w, want_h) =
                compute_ai_prompt_size(&mut self.text, &self.ai.hud, out_w, out_h);
            let want_kb_mode = if !self.ai.hud.prompt_open {
                zwlr_layer_surface_v1::KeyboardInteractivity::None
            } else if self.ai.hud.prompt_keyboard_focused && !self.ai.hud.busy {
                if matches!(self.active_mode, ActiveMode::None) {
                    zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand
                } else {
                    zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
                }
            } else {
                zwlr_layer_surface_v1::KeyboardInteractivity::None
            };
            let max_x = (out_w as i32 - want_w as i32 - 4).max(4);
            let max_y = (out_h as i32 - want_h as i32 - 4).max(4);
            let px = match (prev_x, prev_w) {
                (Some(old_x), old_w) if old_w > 0 && old_w != want_w => {
                    // Keep right edge anchored when collapsing/expanding width
                    (old_x + old_w as i32 - want_w as i32).clamp(4, max_x)
                }
                (Some(old_x), _) => old_x.clamp(4, max_x),
                _ => (out_w as i32 - want_w as i32 - 12).max(4),
            };
            let default_y = if self.ai.hud.prompt_y.is_none() {
                let out_name = out_idx.map(|i| self.outputs[i].name.as_str());
                let mons = self.compositor_backend.monitors();
                let mon = out_name
                    .and_then(|n| mons.iter().find(|m| m.name == n))
                    .or_else(|| mons.iter().find(|m| m.focused))
                    .or_else(|| mons.first());
                let top_reserved = mon.map(|m| m.reserved[1].max(0)).unwrap_or(0);
                top_reserved + 8
            } else {
                43
            };
            let py = self.ai.hud.prompt_y.unwrap_or(default_y).clamp(4, max_y);
            self.ai.hud.prompt_x = Some(px);
            self.ai.hud.prompt_y = Some(py);
            self.ai.hud.prompt_w = want_w;
            self.ai.hud.prompt_h = want_h;

            // Recreate surface when transitioning None -> OnDemand so Hyprland onMap() grants focus
            // and guarantees topmost z-order over other layers/windows.
            if self.ai_prompt_surf.is_some()
                && self.ai_prompt_kb_mode == zwlr_layer_surface_v1::KeyboardInteractivity::None
                && want_kb_mode == zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand
            {
                if let Some(surf) = self.ai_prompt_surf.take() {
                    surf.destroy();
                }
                self.ai_prompt_kb_focused = false;
            }

            if self.ai_prompt_surf.is_none() {
                if let (Some(compositor), Some(layer_shell)) =
                    (self.compositor.clone(), self.layer_shell.clone())
                {
                    let wl_out = out_idx.map(|i| self.outputs[i].output.clone());
                    let initial_scale = self.effective_output_scale(out_idx);
                    use zwlr_layer_surface_v1::Anchor;
                    self.ai_prompt_surf = Some(LayerSurfaceBuf::create(
                        &compositor,
                        &layer_shell,
                        self.viewporter.as_ref(),
                        self.frac_scale_mgr.as_ref(),
                        Some(FracScaleTarget::AiPrompt),
                        wl_out.as_ref(),
                        zwlr_layer_shell_v1::Layer::Overlay,
                        "strawhat-ai-prompt",
                        Anchor::Top | Anchor::Left,
                        -1,
                        want_kb_mode,
                        (want_w, want_h),
                        Some((py, 0, 0, px)),
                        false,
                        want_w,
                        want_h,
                        initial_scale,
                        qh,
                    ));
                    self.ai_prompt_kb_mode = want_kb_mode;
                    let deadline = Instant::now() + Duration::from_millis(120);
                    while Instant::now() < deadline {
                        let _ = eq.roundtrip(self);
                        if self
                            .ai_prompt_surf
                            .as_ref()
                            .map(|s| s.configured || s.closed_by_compositor)
                            .unwrap_or(true)
                        {
                            break;
                        }
                    }
                    self.ai_overlay_dirty = true;
                }
            } else if let Some(surf) = self.ai_prompt_surf.as_mut() {
                let mut changed = false;
                if self.ai_prompt_kb_mode != want_kb_mode {
                    surf.layer.set_keyboard_interactivity(want_kb_mode);
                    self.ai_prompt_kb_mode = want_kb_mode;
                    changed = true;
                }
                if surf.logical_w != want_w || surf.logical_h != want_h {
                    surf.logical_w = want_w;
                    surf.logical_h = want_h;
                    surf.layer.set_size(want_w, want_h);
                    surf.layer.set_margin(py, 0, 0, px);
                    changed = true;
                }
                if changed {
                    surf.surface.commit();
                    let _ = eq.roundtrip(self);
                    self.ai_overlay_dirty = true;
                }
            }
        }

        if self.ai_overlay_dirty {
            self.ai_overlay_dirty = false;
            self.render_ai_surfaces(qh);
        }
    }

    pub(super) fn render_ai_surfaces(&mut self, qh: &QueueHandle<Self>) {
        let Some(shm) = self.shm.clone() else {
            return;
        };
        if let Some(surf) = self.ai_overlay_surf.as_mut() {
            if surf.configured && !surf.closed_by_compositor {
                let (pw, ph) = surf.physical_size();
                let scale = surf.scale_num.max(1.0);
                if let Some(mut pm) = surf.take_scratch(pw, ph) {
                    render_ai_overlay(&mut pm, scale, &mut self.text, &self.ai.hud, true);
                    surf.commit_pixmap(&shm, qh, &pm, BufferSlot::AiOverlay, None);
                    surf.scratch = Some(pm);
                }
            }
        }
        if let Some(surf) = self.ai_prompt_surf.as_mut() {
            if surf.configured && !surf.closed_by_compositor {
                let (pw, ph) = surf.physical_size();
                let scale = surf.scale_num.max(1.0);
                if let Some(mut pm) = surf.take_scratch(pw, ph) {
                    self.ai_prompt_hits = render_ai_prompt_bar(
                        &mut pm,
                        scale,
                        &mut self.text,
                        &mut self.ai.hud,
                        self.ai_prompt_hover,
                    );
                    surf.commit_pixmap(&shm, qh, &pm, BufferSlot::AiPrompt, None);
                    surf.scratch = Some(pm);
                }
            }
        }
    }

    pub(super) fn collapse_ai_prompt_if_unfocused(&mut self) {
        if self.ai.hud.prompt_open && !self.ai.hud.busy && self.ai_prompt_drag.is_none() {
            self.ai.hud.prompt_open = false;
            self.ai.hud.prompt_collapsed = true;
            self.ai.hud.prompt_keyboard_focused = false;
            self.ai_overlay_dirty = true;
        }
    }

    pub(super) fn toggle_ai_prompt(&mut self) {
        if !self.ai.hud.prompt_open {
            self.ai.hud.prompt_open = true;
            self.ai.hud.prompt_collapsed = true;
            self.ai.hud.prompt_keyboard_focused = true;
            self.ai.hud.caret_visible = true;
            self.last_caret_toggle = Instant::now();
        } else if !self.ai.hud.prompt_keyboard_focused {
            self.ai.hud.prompt_keyboard_focused = true;
            self.ai.hud.caret_visible = true;
            self.last_caret_toggle = Instant::now();
        } else {
            self.ai.hud.prompt_open = false;
            self.ai.hud.prompt_collapsed = false;
            self.ai.hud.prompt_keyboard_focused = false;
        }
        self.ai_overlay_dirty = true;
    }

    pub(super) fn handle_ai_prompt_motion(&mut self, sx: f32, sy: f32) {
        if let Some(mut drag) = self.ai_prompt_drag.take() {
            let (out_w, out_h) = self.current_output_extent();
            let cur_w = self.ai.hud.prompt_w.max(220) as i32;
            let cur_h = self.ai.hud.prompt_h.max(24) as i32;
            let max_x = (out_w as i32 - cur_w - 4).max(4);
            let max_y = (out_h as i32 - cur_h - 4).max(4);

            let new_pos = if let (Some((scx, scy)), Some((cx, cy))) =
                (drag.start_cursor, self.compositor_backend.cursor_pos())
            {
                if drag.last_move.elapsed() >= Duration::from_millis(8) {
                    drag.last_move = Instant::now();
                    Some((
                        (drag.start_mx + (cx - scx)).clamp(4, max_x),
                        (drag.start_my + (cy - scy)).clamp(4, max_y),
                    ))
                } else {
                    None
                }
            } else if drag.last_move.elapsed() >= Duration::from_millis(16) {
                drag.last_move = Instant::now();
                let base_x = self.ai.hud.prompt_x.unwrap_or(drag.start_mx);
                let base_y = self.ai.hud.prompt_y.unwrap_or(drag.start_my);
                let nx = (base_x + (sx - drag.grab_sx).round() as i32).clamp(4, max_x);
                let ny = (base_y + (sy - drag.grab_sy).round() as i32).clamp(4, max_y);
                Some((nx, ny))
            } else {
                None
            };
            self.ai_prompt_drag = Some(drag);

            if let Some((nx, ny)) = new_pos {
                if self.ai.hud.prompt_x != Some(nx) || self.ai.hud.prompt_y != Some(ny) {
                    self.ai.hud.prompt_x = Some(nx);
                    self.ai.hud.prompt_y = Some(ny);
                    if let Some(surf) = self.ai_prompt_surf.as_mut() {
                        surf.layer.set_margin(ny, 0, 0, nx);
                        surf.surface.commit();
                    }
                    if let Some(c) = &self.conn {
                        let _ = c.flush();
                    }
                    if self.ai_overlay_surf.is_some() {
                        self.ai_overlay_dirty = true;
                    }
                }
            }
            return;
        }

        let scale = self
            .ai_prompt_surf
            .as_ref()
            .map(|p| p.scale_num.max(1.0))
            .unwrap_or(1.0);
        let px = sx * scale;
        let py = sy * scale;
        let hit = self
            .ai_prompt_hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(px, py))
            .map(|(_, h)| *h);
        if self.ai_prompt_hover != hit {
            self.ai_prompt_hover = hit;
            self.ai_overlay_dirty = true;
        }
        let shape = match hit {
            Some(AiPromptHit::Drag) => wp_cursor_shape_device_v1::Shape::Grab,
            Some(AiPromptHit::Input) => wp_cursor_shape_device_v1::Shape::Text,
            Some(_) => wp_cursor_shape_device_v1::Shape::Pointer,
            None => wp_cursor_shape_device_v1::Shape::Default,
        };
        self.set_cursor_shape(shape);
    }

    pub(super) fn handle_ai_prompt_button(&mut self, button: u32, pressed: bool) {
        if button != 272 {
            return;
        }
        if !pressed {
            if self.ai_prompt_drag.take().is_some() {
                self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Default);
            }
            return;
        }
        let scale = self
            .ai_prompt_surf
            .as_ref()
            .map(|p| p.scale_num.max(1.0))
            .unwrap_or(1.0);
        let px = self.pointer_x * scale;
        let py = self.pointer_y * scale;
        let hit = self
            .ai_prompt_hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(px, py))
            .map(|(_, h)| *h);
        match hit {
            Some(AiPromptHit::Drag) => {
                let (out_w, _) = self.current_output_extent();
                let start_mx =
                    self.ai.hud.prompt_x.unwrap_or(
                        (out_w as i32 - self.ai.hud.prompt_w.max(268) as i32 - 12).max(4),
                    );
                let start_my = self.ai.hud.prompt_y.unwrap_or(43);
                self.ai_prompt_drag = Some(AiPromptDrag {
                    start_mx,
                    start_my,
                    start_cursor: self.compositor_backend.cursor_pos(),
                    grab_sx: self.pointer_x,
                    grab_sy: self.pointer_y,
                    last_move: Instant::now() - Duration::from_millis(20),
                });
                self.set_cursor_shape(wp_cursor_shape_device_v1::Shape::Grabbing);
            }
            Some(AiPromptHit::Expand) => {
                self.ai.hud.prompt_open = true;
                self.ai.hud.prompt_collapsed = true;
                self.ai.hud.prompt_keyboard_focused = true;
                self.ai.hud.caret_visible = true;
                self.last_caret_toggle = Instant::now();
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::Close) => {
                self.ai.hud.prompt_open = false;
                self.ai.hud.prompt_collapsed = false;
                self.ai.hud.prompt_keyboard_focused = false;
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::NewChat) => {
                self.ai.clear_history();
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::Mic) => {
                if self.ai.is_voice_running() {
                    self.ai.stop_voice();
                    self.ai.hud.status_line.clear();
                } else {
                    self.ai.start_voice(self.config.ai.clone());
                }
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::Stop) => {
                self.ai.stop_agent();
                self.ai.hud.status_line = crate::i18n::tr("Остановлено", "Stopped").to_string();
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::Send) => {
                let prompt = std::mem::take(&mut self.ai.hud.prompt_text);
                self.ai.hud.prompt_all_selected = false;
                if !prompt.trim().is_empty() {
                    self.ai.start_task(self.config.ai.clone(), prompt);
                }
                self.ai_overlay_dirty = true;
            }
            Some(AiPromptHit::Input) => {
                self.ai.hud.prompt_keyboard_focused = true;
                self.ai.hud.caret_visible = true;
                self.last_caret_toggle = Instant::now();
                self.ai_overlay_dirty = true;
            }
            None => {}
        }
    }

    pub(super) fn handle_ai_prompt_key(&mut self, action: KeyAction) {
        match action {
            KeyAction::Escape => {
                if self.ai.hud.busy {
                    self.ai.stop_agent();
                }
                self.ai.hud.prompt_open = false;
                self.ai.hud.prompt_collapsed = false;
                self.ai.hud.prompt_keyboard_focused = false;
                self.ai_overlay_dirty = true;
            }
            KeyAction::Enter => {
                let prompt = std::mem::take(&mut self.ai.hud.prompt_text);
                self.ai.hud.prompt_all_selected = false;
                if !prompt.trim().is_empty() {
                    self.ai.start_task(self.config.ai.clone(), prompt);
                }
                self.ai_overlay_dirty = true;
            }
            KeyAction::SelectAll => {
                if !self.ai.hud.prompt_text.is_empty() {
                    self.ai.hud.prompt_all_selected = true;
                    self.ai_overlay_dirty = true;
                }
            }
            KeyAction::Backspace => {
                if self.ai.hud.prompt_all_selected {
                    self.ai.hud.prompt_text.clear();
                    self.ai.hud.prompt_all_selected = false;
                } else {
                    self.ai.hud.prompt_text.pop();
                }
                self.ai_overlay_dirty = true;
            }
            KeyAction::ClearLine => {
                self.ai.hud.prompt_text.clear();
                self.ai.hud.prompt_all_selected = false;
                self.ai_overlay_dirty = true;
            }
            KeyAction::DeleteWord => {
                let trimmed = self.ai.hud.prompt_text.trim_end().to_string();
                if let Some(pos) = trimmed.rfind(char::is_whitespace) {
                    self.ai.hud.prompt_text = trimmed[..pos + 1].to_string();
                } else {
                    self.ai.hud.prompt_text.clear();
                }
                self.ai_overlay_dirty = true;
            }
            KeyAction::Paste => {
                if let Some(pasted) = crate::wayland::clipboard::read_clipboard_text() {
                    if self.ai.hud.prompt_all_selected {
                        self.ai.hud.prompt_text.clear();
                        self.ai.hud.prompt_all_selected = false;
                    }
                    self.ai.hud.prompt_text.push_str(&pasted);
                    self.ai.hud.caret_visible = true;
                    self.last_caret_toggle = Instant::now();
                    self.ai_overlay_dirty = true;
                }
            }
            KeyAction::Char(s) => {
                if self.ai.hud.prompt_all_selected {
                    self.ai.hud.prompt_text.clear();
                    self.ai.hud.prompt_all_selected = false;
                }
                self.ai.hud.prompt_text.push_str(&s);
                self.ai.hud.caret_visible = true;
                self.last_caret_toggle = Instant::now();
                self.ai_overlay_dirty = true;
            }
            _ => {}
        }
    }

    fn current_output_extent(&self) -> (u32, u32) {
        self.active_output_index()
            .map(|i| {
                let o = &self.outputs[i];
                let sc = o.scale.max(1);
                (
                    (o.width / sc).max(320) as u32,
                    (o.height / sc).max(200) as u32,
                )
            })
            .unwrap_or((1280, 800))
    }

    /// Executes a desktop control or annotation tool invoked by `strawhat mcp` (OpenCode backend).
    pub(super) fn exec_ai_tool(
        &mut self,
        name: &str,
        args: &Value,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> IpcResponse {
        let (ext_w, ext_h) = self.current_output_extent();
        let need_cu = matches!(
            name,
            "mouse_move"
                | "mouse_click"
                | "mouse_double_click"
                | "mouse_drag"
                | "mouse_scroll"
                | "type_text"
                | "key_press"
                | "focus_window"
                | "launch_app"
        );
        if need_cu && !self.config.ai.computer_use_enabled {
            return IpcResponse::err("computer_use_enabled is false in strawhat config");
        }

        match name {
            "take_screenshot" => {
                let had_ov = self.ai_overlay_surf.take();
                if let Some(s) = had_ov {
                    s.destroy();
                }
                let _ = eq.roundtrip(self);
                let Some(pixmap) = self.capture_active_output(qh, eq, 650) else {
                    self.ai_overlay_dirty = true;
                    return IpcResponse::err("failed to capture active output");
                };
                self.ai_overlay_dirty = true;
                self.sync_ai_surfaces(qh, eq);
                let (w, h) = (pixmap.width(), pixmap.height());
                let max_w = self.config.ai.screenshot_max_width.max(640);
                match encode_jpeg_scaled(&pixmap, max_w, 76) {
                    Ok(jpg) => IpcResponse::ok_data(json!({
                        "width": w,
                        "height": h,
                        "image_jpeg_b64": base64_encode(&jpg),
                    })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "draw_annotations" => {
                let raw = args.get("items").unwrap_or(args);
                match crate::ai::annotations::parse_annotations_json(&raw.to_string()) {
                    Ok(items) => {
                        let count = items.len();
                        self.ai.hud.annotations.extend(items);
                        self.ai_overlay_dirty = true;
                        self.sync_ai_surfaces(qh, eq);
                        IpcResponse::ok_data(json!({
                            "added": count,
                            "total": self.ai.hud.annotations.len()
                        }))
                    }
                    Err(e) => IpcResponse::err(e),
                }
            }
            "clear_annotations" => {
                self.ai.hud.annotations.clear();
                self.ai.hud.ai_cursor.visible = false;
                self.ai.hud.ai_cursor.clicking = false;
                self.ai_overlay_dirty = true;
                self.sync_ai_surfaces(qh, eq);
                IpcResponse::ok_data(json!({ "cleared": true }))
            }
            "mouse_move" => {
                let x = args.get("x").and_then(Value::as_f64).unwrap_or(0.0);
                let y = args.get("y").and_then(Value::as_f64).unwrap_or(0.0);
                self.ai.hud.ai_cursor.visible = true;
                self.ai.hud.ai_cursor.x = x as f32;
                self.ai.hud.ai_cursor.y = y as f32;
                self.ai.hud.ai_cursor.clicking = false;
                self.ai_overlay_dirty = true;
                self.sync_ai_surfaces(qh, eq);
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                match self
                    .virtual_input
                    .move_abs(x.round() as i32, y.round() as i32, ext_w, ext_h)
                {
                    Ok(()) => IpcResponse::ok_data(json!({ "moved": [x, y] })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "mouse_click" | "mouse_double_click" => {
                let x = args.get("x").and_then(Value::as_f64).unwrap_or(0.0);
                let y = args.get("y").and_then(Value::as_f64).unwrap_or(0.0);
                let button = args.get("button").and_then(Value::as_str).unwrap_or("left");
                self.ai.hud.ai_cursor.visible = true;
                self.ai.hud.ai_cursor.x = x as f32;
                self.ai.hud.ai_cursor.y = y as f32;
                self.ai.hud.ai_cursor.clicking = true;
                self.ai.hud.ai_cursor.last_click = Some(Instant::now());
                self.ai_overlay_dirty = true;
                self.sync_ai_surfaces(qh, eq);
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                let restore = if self.config.ai.restore_cursor {
                    self.compositor_backend.cursor_pos()
                } else {
                    None
                };
                let btn = parse_button(button);
                let res = if name == "mouse_double_click" {
                    self.virtual_input.double_click_at(
                        x.round() as i32,
                        y.round() as i32,
                        ext_w,
                        ext_h,
                        restore,
                    )
                } else {
                    self.virtual_input.click_at(
                        x.round() as i32,
                        y.round() as i32,
                        ext_w,
                        ext_h,
                        btn,
                        restore,
                    )
                };
                if let Some(c) = &self.conn {
                    let _ = c.flush();
                }
                self.ai.hud.ai_cursor.clicking = false;
                self.ai_overlay_dirty = true;
                match res {
                    Ok(()) => IpcResponse::ok_data(json!({ "clicked": [x, y], "button": button })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "mouse_drag" => {
                let x1 = args.get("x1").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let y1 = args.get("y1").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let x2 = args.get("x2").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let y2 = args.get("y2").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                let restore = if self.config.ai.restore_cursor {
                    self.compositor_backend.cursor_pos()
                } else {
                    None
                };
                match self
                    .virtual_input
                    .drag(x1, y1, x2, y2, ext_w, ext_h, restore)
                {
                    Ok(()) => IpcResponse::ok_data(json!({ "dragged": [x1, y1, x2, y2] })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "mouse_scroll" => {
                let x = args.get("x").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let y = args.get("y").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                let dy = args.get("dy").and_then(Value::as_f64).unwrap_or(3.0);
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                let restore = if self.config.ai.restore_cursor {
                    self.compositor_backend.cursor_pos()
                } else {
                    None
                };
                match self
                    .virtual_input
                    .scroll_at(x, y, ext_w, ext_h, dy, restore)
                {
                    Ok(()) => IpcResponse::ok_data(json!({ "scrolled": dy })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "type_text" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                let res = if text.is_ascii() && text.len() <= 80 {
                    self.virtual_input.type_ascii(text)
                } else {
                    match self.copy_text_to_clipboard(text.to_string(), qh) {
                        Ok(_) => {
                            if let Some(c) = &self.conn {
                                let _ = c.flush();
                            }
                            let active_app = self
                                .compositor_backend
                                .active_window()
                                .map(|w| w.app_id.to_ascii_lowercase())
                                .unwrap_or_default();
                            let is_term = active_app.contains("alacritty")
                                || active_app.contains("kitty")
                                || active_app.contains("foot")
                                || active_app.contains("konsole")
                                || active_app.contains("ghostty")
                                || active_app.contains("terminal");
                            let combo = if is_term { "Ctrl+Shift+V" } else { "Ctrl+V" };
                            self.virtual_input.key_combo(combo)
                        }
                        Err(e) => Err(e),
                    }
                };
                match res {
                    Ok(()) => IpcResponse::ok_data(json!({ "typed_chars": text.chars().count() })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "key_press" => {
                let combo = args.get("combo").and_then(Value::as_str).unwrap_or("");
                self.virtual_input.ensure_wayland(
                    self.vp_mgr.as_ref(),
                    self.vk_mgr.as_ref(),
                    self.seat.as_ref(),
                    qh,
                );
                match self.virtual_input.key_combo(combo) {
                    Ok(()) => IpcResponse::ok_data(json!({ "pressed": combo })),
                    Err(e) => IpcResponse::err(e),
                }
            }
            "list_windows" => {
                let wins: Vec<Value> = self
                    .current_windows()
                    .into_iter()
                    .map(|w| {
                        json!({
                            "id": w.id,
                            "title": w.title,
                            "app_id": w.app_id,
                            "workspace": w.workspace_name,
                            "focused": w.focused,
                            "minimized": w.minimized,
                            "fullscreen": w.fullscreen,
                            "geom": [w.x, w.y, w.width, w.height],
                        })
                    })
                    .collect();
                IpcResponse::ok_data(json!({ "windows": wins }))
            }
            "focus_window" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                let ql = query.to_ascii_lowercase();
                let found = self.current_windows().into_iter().find(|w| {
                    w.id.eq_ignore_ascii_case(query)
                        || w.title.to_ascii_lowercase().contains(&ql)
                        || w.app_id.to_ascii_lowercase().contains(&ql)
                });
                if let Some(w) = found {
                    match self.focus_window(&w) {
                        Ok(()) => IpcResponse::ok_data(json!({ "focused": w.title })),
                        Err(e) => IpcResponse::err(e),
                    }
                } else {
                    IpcResponse::err(format!("window matching '{query}' not found"))
                }
            }
            "launch_app" => {
                let name_q = args.get("name").and_then(Value::as_str).unwrap_or("");
                let nl = name_q.to_ascii_lowercase();
                let app = self
                    .apps
                    .find_by_id(name_q)
                    .or_else(|| {
                        self.apps
                            .apps()
                            .iter()
                            .find(|a| a.name.to_ascii_lowercase().contains(&nl))
                    })
                    .cloned();
                if let Some(a) = app {
                    match launch_app(&a) {
                        Ok(()) => IpcResponse::ok_data(json!({ "launched": a.name })),
                        Err(e) => IpcResponse::err(e),
                    }
                } else {
                    IpcResponse::err(format!("app '{name_q}' not found"))
                }
            }
            other => IpcResponse::err(format!("unknown AI tool '{other}'")),
        }
    }

    pub(super) fn drain_ai_events(&mut self, qh: &QueueHandle<Self>, eq: &mut EventQueue<Self>) {
        self.ai.drain_wakeup();
        let mut events = Vec::new();
        while let Ok(ev) = self.ai.to_main_rx.try_recv() {
            events.push(ev);
        }
        if events.is_empty() {
            return;
        }
        for ev in events {
            match ev {
                AiToMain::NeedScreenshot => {
                    let had_ov = self.ai_overlay_surf.take();
                    if let Some(s) = had_ov {
                        s.destroy();
                    }
                    let _ = eq.roundtrip(self);
                    let pm_opt = self.capture_active_output(qh, eq, 650);
                    self.ai_overlay_dirty = true;
                    if let (Some(tx), Some(pixmap)) = (self.ai.to_ai_tx.clone(), pm_opt) {
                        let _ = tx.send(MainToAi::Screenshot { pixmap });
                    }
                }
                AiToMain::SessionStarted(sid) => {
                    self.ai.set_session_id(sid);
                }
                AiToMain::Status(s) => {
                    self.ai.hud.status_line = s;
                    self.ai_overlay_dirty = true;
                }
                AiToMain::Message(m) => {
                    self.ai.hud.latest_reply = m;
                    self.ai.hud.latest_reply_is_error = false;
                    self.ai.hud.reply_scroll_y = 0.0;
                    self.ai_overlay_dirty = true;
                }
                AiToMain::Finished(m) => {
                    self.ai.hud.busy = false;
                    self.ai.hud.ai_cursor.visible = false;
                    self.ai.hud.ai_cursor.clicking = false;
                    self.ai.to_ai_tx = None;
                    if !m.trim().is_empty() {
                        self.ai.hud.latest_reply = m;
                        self.ai.hud.latest_reply_is_error = false;
                        self.ai.hud.reply_scroll_y = 0.0;
                    }
                    self.ai.hud.status_line.clear();
                    self.ai.hud.prompt_open = true;
                    self.ai.hud.prompt_collapsed = true;
                    self.ai.hud.prompt_keyboard_focused = false;
                    self.ai_overlay_dirty = true;
                }
                AiToMain::Error(e) => {
                    self.ai.hud.busy = false;
                    self.ai.hud.ai_cursor.visible = false;
                    self.ai.to_ai_tx = None;
                    self.ai.hud.latest_reply = e;
                    self.ai.hud.latest_reply_is_error = true;
                    self.ai.hud.reply_scroll_y = 0.0;
                    self.ai.hud.status_line.clear();
                    self.ai.hud.prompt_open = true;
                    self.ai.hud.prompt_collapsed = true;
                    self.ai.hud.prompt_keyboard_focused = false;
                    self.ai_overlay_dirty = true;
                }
                AiToMain::VoiceWake => {
                    self.ai.hud.wake_active = true;
                    self.ai.hud.status_line = crate::i18n::tr("Слушаю…", "Listening…").to_string();
                    self.ai_overlay_dirty = true;
                }
                AiToMain::VoiceCommand(cmd) => {
                    self.ai.hud.wake_active = false;
                    self.ai.hud.prompt_open = true;
                    self.ai.hud.prompt_collapsed = true;
                    self.ai.hud.prompt_keyboard_focused = false;
                    self.ai.start_task(self.config.ai.clone(), cmd);
                    self.ai_overlay_dirty = true;
                }
                AiToMain::VoiceStatus(s) => {
                    let trimmed = s.trim();
                    if trimmed.starts_with("Микрофон") || trimmed.starts_with("Mic") {
                        self.ai.hud.status_line.clear();
                    } else {
                        self.ai.hud.status_line = trimmed.to_string();
                    }
                    self.ai_overlay_dirty = true;
                }
            }
        }
    }

    pub(super) fn apply_wpe_config_now(&mut self) {
        if !self.config.wallpaper_engine.enabled || self.config.wallpaper_engine.bg.is_empty() {
            let _ = crate::wallpaper_engine::stop_wallpaper();
            return;
        }
        let bg = self.config.wallpaper_engine.bg.clone();
        let mons: Vec<String> = self
            .outputs
            .iter()
            .map(|o| o.name.clone())
            .filter(|n| !n.is_empty())
            .collect();
        let props = self
            .config
            .wallpaper_engine
            .properties
            .get(&bg)
            .cloned()
            .unwrap_or_default();
        match crate::wallpaper_engine::apply_wallpaper_plan(
            &bg,
            &mons,
            &self.config.wallpaper_engine.monitors,
            self.config.wallpaper_engine.fps,
            self.config.wallpaper_engine.volume,
            self.config.wallpaper_engine.silent,
            &self.config.wallpaper_engine.scaling,
            self.config.wallpaper_engine.pause_on_fullscreen,
            &props,
            &self.config.wallpaper_engine.extra_args,
        ) {
            Ok(_pid) => {
                if let Some(item) = crate::wallpaper_engine::find_item(&bg) {
                    std::thread::spawn(move || {
                        let _ = crate::wallpaper_engine::extract_hd_frame_if_video(&item);
                    });
                }
            }
            Err(err) => {
                eprintln!("strawhat: wallpaper apply failed: {err}");
            }
        }
    }

    pub(super) fn sync_from_steam_wpe_now(&mut self) -> Result<String, String> {
        let install = crate::wallpaper_engine::find_steam_wpe_install_dir().ok_or_else(|| {
            crate::i18n::tr(
                "Steam Wallpaper Engine не найден",
                "Steam Wallpaper Engine not found",
            )
            .to_string()
        })?;
        let cfg_path = install.join("config.json");
        self.wpe_steam_config_path = cfg_path.is_file().then_some(cfg_path.clone());
        let st = crate::wallpaper_engine::parse_steam_wpe_config(&cfg_path, &install).ok_or_else(
            || {
                crate::i18n::tr(
                    "Не удалось прочитать config.json Wallpaper Engine",
                    "Failed to read Wallpaper Engine config.json",
                )
                .to_string()
            },
        )?;
        self.apply_steam_wpe_state(st);
        let msg = if self.config.wallpaper_engine.enabled
            && !self.config.wallpaper_engine.bg.is_empty()
        {
            format!(
                "{}: {}",
                crate::i18n::tr("Синхронизировано", "Synced"),
                self.config.wallpaper_engine.bg
            )
        } else {
            crate::i18n::tr(
                "Настройки Wallpaper Engine обновлены",
                "Wallpaper Engine settings synced",
            )
            .to_string()
        };
        Ok(msg)
    }

    fn apply_steam_wpe_state(&mut self, st: crate::wallpaper_engine::SteamWpeState) {
        if let Some(bg) = st.selected_bg {
            self.config.wallpaper_engine.bg = bg;
            self.config.wallpaper_engine.enabled = true;
        } else {
            self.config.wallpaper_engine.enabled = false;
        }
        if !st.monitors.is_empty() {
            self.config.wallpaper_engine.monitors = st.monitors;
        }
        if let Some(fps) = st.fps {
            self.config.wallpaper_engine.fps = fps;
        }
        if let Some(vol) = st.volume {
            self.config.wallpaper_engine.volume = vol;
        }
        if let Some(silent) = st.silent {
            self.config.wallpaper_engine.silent = silent;
        }
        if let Some(pfs) = st.pause_on_fullscreen {
            self.config.wallpaper_engine.pause_on_fullscreen = pfs;
        }
        if let Some(scaling) = st.scaling {
            self.config.wallpaper_engine.scaling = scaling;
        }
        for (k, v) in st.properties {
            self.config.wallpaper_engine.properties.insert(k, v);
        }
        let _ = self.config.save();
        self.apply_wpe_config_now();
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
    }

    pub(super) fn check_wpe_steam_sync(&mut self) {
        if !self.config.wallpaper_engine.sync_steam_ui {
            return;
        }
        if self
            .last_wpe_check
            .map(|t| t.elapsed() < Duration::from_secs(1))
            .unwrap_or(false)
        {
            return;
        }
        self.last_wpe_check = Some(Instant::now());
        let Some(cfg_path) = self.wpe_steam_config_path.clone() else {
            return;
        };
        let Ok(mtime) = std::fs::metadata(&cfg_path).and_then(|m| m.modified()) else {
            return;
        };
        if self.wpe_cfg_mtime == Some(mtime) {
            return;
        }
        self.wpe_cfg_mtime = Some(mtime);
        let Some(install) = cfg_path.parent() else {
            return;
        };
        if let Some(st) = crate::wallpaper_engine::parse_steam_wpe_config(&cfg_path, install) {
            self.apply_steam_wpe_state(st.clone());
            if let ActiveMode::Settings(s) = &mut self.active_mode {
                s.wpe_steam_state = Some(st);
                if s.tab == SettingsTab::Wallpapers {
                    self.needs_redraw = true;
                }
            }
        }
    }
}
