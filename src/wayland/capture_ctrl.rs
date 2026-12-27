use super::*;
use surface::WindowSnapshot;

impl AppState {
    pub(super) fn save_and_copy_screenshot(
        &mut self,
        pixmap: &Pixmap,
        qh: &QueueHandle<Self>,
    ) -> Result<(String, usize, &'static str), String> {
        let png_bytes = encode_png_opaque(pixmap)?;
        let byte_len = png_bytes.len();
        let dir = self.config.resolved_screenshot_dir();
        let path = save_screenshot_file(&dir, &png_bytes)?;
        let clip_backend = self.copy_png_to_clipboard(png_bytes, qh)?;
        if self.config.show_notifications {
            notify_screenshot(&path);
        }
        Ok((path.display().to_string(), byte_len, clip_backend))
    }

    pub(super) fn copy_png_to_clipboard(
        &mut self,
        png_bytes: Vec<u8>,
        qh: &QueueHandle<Self>,
    ) -> Result<&'static str, String> {
        self.ensure_data_devices(qh);
        let (Some(mgr), Some(dev)) = (self.ext_data_mgr.clone(), self.ext_data_dev.clone()) else {
            return Err("compositor does not support ext_data_control_v1".to_string());
        };
        self.clipboard.store_png(png_bytes);
        if let Some(old) = self.clip_source.take() {
            old.destroy();
        }
        let src = mgr.create_data_source(qh, ());
        src.offer("image/png".to_string());
        dev.set_selection(Some(&src));
        self.clip_source = Some(src);
        Ok("ext-data-control")
    }

    pub(super) fn copy_text_to_clipboard(
        &mut self,
        text: String,
        qh: &QueueHandle<Self>,
    ) -> Result<&'static str, String> {
        self.ensure_data_devices(qh);
        let (Some(mgr), Some(dev)) = (self.ext_data_mgr.clone(), self.ext_data_dev.clone()) else {
            return Err("compositor does not support ext_data_control_v1".to_string());
        };
        self.clipboard.store_text(text);
        if let Some(old) = self.clip_source.take() {
            old.destroy();
        }
        let src = mgr.create_data_source(qh, ());
        for mime in [
            "text/plain;charset=utf-8",
            "text/plain",
            "UTF8_STRING",
            "STRING",
        ] {
            src.offer(mime.to_string());
        }
        dev.set_selection(Some(&src));
        self.clip_source = Some(src);
        Ok("ext-data-control")
    }

    pub(super) fn run_ocr_on_pixmap(
        &mut self,
        pixmap: &Pixmap,
        qh: &QueueHandle<Self>,
    ) -> Result<(String, &'static str), String> {
        let text = run_ocr(pixmap, &self.config.ocr_langs)?;
        let clip = if !text.is_empty() {
            self.copy_text_to_clipboard(text.clone(), qh)?
        } else {
            "none"
        };
        if self.config.show_notifications {
            notify_ocr(&text);
        }
        Ok((text, clip))
    }

    pub(super) fn capture_active_output(
        &mut self,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
        timeout_ms: u64,
    ) -> Option<Pixmap> {
        let out_idx = self.active_output_index()?;
        let output = self.outputs[out_idx].output.clone();
        let shm = self.shm.clone()?;

        let (copy_mgr, out_src_mgr) = (self.ext_copy_mgr.clone()?, self.ext_out_src_mgr.clone()?);
        let cap_id = self.next_cap_id;
        self.next_cap_id += 1;
        let source = out_src_mgr.create_source(&output, qh, ());
        let session = copy_mgr.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            qh,
            cap_id,
        );
        self.ext_caps.insert(
            cap_id,
            ExtCapJob {
                _source: source,
                session,
                frame: None,
                width: 0,
                height: 0,
                formats: Vec::new(),
                shm_buf: None,
                transform: wl_output::Transform::Normal,
                done_meta: false,
                ready: false,
                failed: false,
                stopped: false,
            },
        );
        self.pump_ext_captures(&shm, qh, eq, Duration::from_millis(timeout_ms))
            .into_iter()
            .next()
            .map(|(_, pm)| pm)
    }

    pub(super) fn capture_all_toplevels(
        &mut self,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> HashMap<String, Pixmap> {
        let mut results = HashMap::new();
        let (Some(copy_mgr), Some(top_src_mgr), Some(shm)) = (
            self.ext_copy_mgr.clone(),
            self.ext_top_src_mgr.clone(),
            self.shm.clone(),
        ) else {
            return results;
        };

        let mut id_map: HashMap<u64, String> = HashMap::new();
        for entry in &self.ext_toplevels {
            if entry.closed || entry.identifier.is_empty() {
                continue;
            }
            let cap_id = self.next_cap_id;
            self.next_cap_id += 1;
            let source = top_src_mgr.create_source(&entry.handle, qh, ());
            let session = copy_mgr.create_session(
                &source,
                ext_image_copy_capture_manager_v1::Options::empty(),
                qh,
                cap_id,
            );
            self.ext_caps.insert(
                cap_id,
                ExtCapJob {
                    _source: source,
                    session,
                    frame: None,
                    width: 0,
                    height: 0,
                    formats: Vec::new(),
                    shm_buf: None,
                    transform: wl_output::Transform::Normal,
                    done_meta: false,
                    ready: false,
                    failed: false,
                    stopped: false,
                },
            );
            id_map.insert(cap_id, entry.identifier.clone());
        }

        if id_map.is_empty() {
            return results;
        }
        // Wait up to 140ms for all window thumbnails in parallel!
        for (cap_id, pm) in self.pump_ext_captures(&shm, qh, eq, Duration::from_millis(140)) {
            if let Some(ident) = id_map.remove(&cap_id) {
                results.insert(ident, pm);
            }
        }
        results
    }

    pub(super) fn pump_ext_captures(
        &mut self,
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
        budget: Duration,
    ) -> Vec<(u64, Pixmap)> {
        let deadline = Instant::now() + budget;
        let Some(conn) = self.conn.clone() else {
            return Vec::new();
        };
        while !self.ext_caps.is_empty() && Instant::now() < deadline {
            let _ = eq.dispatch_pending(self);

            // Start frame capture for any session whose metadata just completed.
            let ready_meta: Vec<u64> = self
                .ext_caps
                .iter()
                .filter(|(_, j)| j.done_meta && j.frame.is_none() && !j.stopped && !j.failed)
                .map(|(&id, _)| id)
                .collect();
            for id in ready_meta {
                if let Some(job) = self.ext_caps.get_mut(&id) {
                    if let Some(fmt) = pick_preferred_shm_format(&job.formats) {
                        if let Ok(buf) = ShmBuffer::create(
                            shm,
                            qh,
                            job.width,
                            job.height,
                            fmt,
                            BufferSlot::Capture,
                        ) {
                            let frame = job.session.create_frame(qh, id);
                            frame.attach_buffer(&buf.buffer);
                            frame.damage_buffer(0, 0, job.width as i32, job.height as i32);
                            frame.capture();
                            job.shm_buf = Some(buf);
                            job.frame = Some(frame);
                        } else {
                            job.failed = true;
                        }
                    } else {
                        job.failed = true;
                    }
                }
            }

            let all_done = self
                .ext_caps
                .values()
                .all(|j| j.ready || j.failed || j.stopped);
            if all_done {
                break;
            }

            let _ = conn.flush();
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                break;
            }
            if let Some(guard) = eq.prepare_read() {
                let fd = guard.connection_fd();
                let mut fds = [PollFd::new(&fd, PollFlags::IN)];
                let ts = rustix::event::Timespec {
                    tv_sec: remain.as_secs() as i64,
                    tv_nsec: remain.subsec_nanos() as i64,
                };
                let _ = poll(&mut fds, Some(&ts));
                if fds[0].revents().contains(PollFlags::IN) {
                    let _ = guard.read();
                } else {
                    drop(guard);
                }
            }
        }
        let _ = eq.dispatch_pending(self);

        let jobs: Vec<(u64, ExtCapJob)> = self.ext_caps.drain().collect();
        let mut out = Vec::new();
        for (id, job) in jobs {
            if job.ready {
                if let Some(buf) = &job.shm_buf {
                    if let Some(pm) = convert_shm_to_pixmap(
                        buf.data(),
                        buf.width,
                        buf.height,
                        buf.stride,
                        buf.format,
                        job.transform,
                    ) {
                        out.push((id, pm));
                    }
                }
            }
            if let Some(frame) = job.frame {
                frame.destroy();
            }
            job.session.destroy();
            job._source.destroy();
        }
        out
    }

    pub(super) fn start_async_toplevel_captures(&mut self, qh: &QueueHandle<Self>) {
        if !self.async_cap_map.is_empty() {
            return;
        }
        let (Some(copy_mgr), Some(top_src_mgr)) =
            (self.ext_copy_mgr.clone(), self.ext_top_src_mgr.clone())
        else {
            return;
        };
        for entry in &self.ext_toplevels {
            if entry.closed || entry.identifier.is_empty() {
                continue;
            }
            let cap_id = self.next_cap_id;
            self.next_cap_id += 1;
            let source = top_src_mgr.create_source(&entry.handle, qh, ());
            let session = copy_mgr.create_session(
                &source,
                ext_image_copy_capture_manager_v1::Options::empty(),
                qh,
                cap_id,
            );
            self.ext_caps.insert(
                cap_id,
                ExtCapJob {
                    _source: source,
                    session,
                    frame: None,
                    width: 0,
                    height: 0,
                    formats: Vec::new(),
                    shm_buf: None,
                    transform: wl_output::Transform::Normal,
                    done_meta: false,
                    ready: false,
                    failed: false,
                    stopped: false,
                },
            );
            self.async_cap_map.insert(cap_id, entry.identifier.clone());
        }
        if !self.async_cap_map.is_empty() {
            self.async_cap_deadline = Some(Instant::now() + Duration::from_millis(700));
            if let Some(conn) = &self.conn {
                let _ = conn.flush();
            }
        }
    }

    pub(super) fn cancel_async_toplevel_captures(&mut self) {
        if self.async_cap_map.is_empty() {
            return;
        }
        let ids: Vec<u64> = self.async_cap_map.drain().map(|(id, _)| id).collect();
        self.async_cap_deadline = None;
        for id in ids {
            if let Some(job) = self.ext_caps.remove(&id) {
                if let Some(frame) = job.frame {
                    frame.destroy();
                }
                job.session.destroy();
                job._source.destroy();
            }
        }
    }

    pub(super) fn poll_async_toplevel_captures(&mut self, qh: &QueueHandle<Self>) {
        if self.async_cap_map.is_empty() {
            return;
        }
        let timed_out = self
            .async_cap_deadline
            .map(|d| Instant::now() >= d)
            .unwrap_or(true);
        if timed_out {
            self.cancel_async_toplevel_captures();
            return;
        }

        let Some(shm) = self.shm.clone() else {
            self.cancel_async_toplevel_captures();
            return;
        };

        let mut finished: Vec<(u64, String)> = Vec::new();
        let active_ids: Vec<(u64, String)> = self
            .async_cap_map
            .iter()
            .map(|(&k, v)| (k, v.clone()))
            .collect();
        for (id, ident) in active_ids {
            let Some(job) = self.ext_caps.get_mut(&id) else {
                finished.push((id, ident));
                continue;
            };
            if job.done_meta && job.frame.is_none() && !job.stopped && !job.failed {
                if let Some(fmt) = pick_preferred_shm_format(&job.formats) {
                    if let Ok(buf) =
                        ShmBuffer::create(&shm, qh, job.width, job.height, fmt, BufferSlot::Capture)
                    {
                        let frame = job.session.create_frame(qh, id);
                        frame.attach_buffer(&buf.buffer);
                        frame.damage_buffer(0, 0, job.width as i32, job.height as i32);
                        frame.capture();
                        job.shm_buf = Some(buf);
                        job.frame = Some(frame);
                    } else {
                        job.failed = true;
                    }
                } else {
                    job.failed = true;
                }
            }
            if job.ready || job.failed || job.stopped {
                finished.push((id, ident));
            }
        }

        let mut any_updated = false;
        let target_is_switcher = matches!(self.active_mode, ActiveMode::Switcher(_));
        let (max_w, max_h) = if target_is_switcher {
            (480, 320)
        } else {
            (640, 400)
        };
        for (id, ident) in finished {
            self.async_cap_map.remove(&id);
            if let Some(job) = self.ext_caps.remove(&id) {
                if job.ready {
                    if let Some(buf) = &job.shm_buf {
                        if let Some(scaled) = convert_shm_to_pixmap_scaled(
                            buf.data(),
                            buf.width,
                            buf.height,
                            buf.stride,
                            buf.format,
                            job.transform,
                            max_w,
                            max_h,
                        ) {
                            let matched_ext = self
                                .ext_toplevels
                                .iter()
                                .find(|e| !e.closed && e.identifier == ident)
                                .map(|e| (e.app_id.clone(), e.title.clone()));
                            match &mut self.active_mode {
                                ActiveMode::Overview(ov) => {
                                    let mut ov_changed = false;
                                    for w in &mut ov.windows {
                                        let hit = w.info.stable_id.as_deref()
                                            == Some(ident.as_str())
                                            || matched_ext
                                                .as_ref()
                                                .map(|(aid, ttl)| {
                                                    w.info.app_id.eq_ignore_ascii_case(aid)
                                                        && &w.info.title == ttl
                                                })
                                                .unwrap_or(false);
                                        if hit {
                                            w.thumbnail = Some(scaled.clone());
                                            self.thumb_cache
                                                .insert(w.info.id.clone(), scaled.clone());
                                            ov_changed = true;
                                            any_updated = true;
                                        }
                                    }
                                    if ov_changed {
                                        self.pending_stage_refresh = true;
                                    }
                                }
                                ActiveMode::Switcher(sw) => {
                                    for w in &mut sw.windows {
                                        let hit = w.info.stable_id.as_deref()
                                            == Some(ident.as_str())
                                            || matched_ext
                                                .as_ref()
                                                .map(|(aid, ttl)| {
                                                    w.info.app_id.eq_ignore_ascii_case(aid)
                                                        && &w.info.title == ttl
                                                })
                                                .unwrap_or(false);
                                        if hit {
                                            w.thumbnail = Some(scaled.clone());
                                            self.thumb_cache
                                                .insert(w.info.id.clone(), scaled.clone());
                                            any_updated = true;
                                        }
                                    }
                                }
                                _ => {}
                            }
                            self.thumb_cache.insert(ident, scaled);
                        }
                    }
                }
                if let Some(frame) = job.frame {
                    frame.destroy();
                }
                job.session.destroy();
                job._source.destroy();
            }
        }
        let all_finished = self.async_cap_map.is_empty();
        if all_finished {
            self.async_cap_deadline = None;
        }
        let flush_stage = self.pending_stage_refresh
            && (all_finished
                || self.anim_start.is_none()
                || self
                    .last_stage_flush
                    .map(|t| t.elapsed() >= Duration::from_millis(120))
                    .unwrap_or(true));
        if flush_stage {
            self.pending_stage_refresh = false;
            self.last_stage_flush = Some(Instant::now());
            if let ActiveMode::Overview(ov) = &mut self.active_mode {
                ov.invalidate_stage();
                self.overlay_full_damage = true;
                self.needs_redraw = true;
            }
        } else if any_updated && target_is_switcher {
            self.overlay_full_damage = true;
            self.needs_redraw = true;
        }
    }

    pub(super) fn collect_window_snapshots(
        &mut self,
        capture_thumbs: bool,
        backdrop: Option<&Pixmap>,
        workspaces: &[WorkspaceInfo],
        raw_windows: Vec<WindowInfo>,
        qh: &QueueHandle<Self>,
        eq: &mut EventQueue<Self>,
    ) -> Vec<WindowSnapshot> {
        let mut thumbs = if capture_thumbs {
            self.capture_all_toplevels(qh, eq)
        } else {
            HashMap::new()
        };
        let active_ws_ids: Vec<String> = workspaces
            .iter()
            .filter(|w| w.active)
            .map(|w| w.id.clone())
            .collect();
        let monitors: Vec<MonitorInfo> = self.compositor_backend.monitors();
        let active_mon = monitors
            .iter()
            .find(|m| m.focused)
            .or_else(|| monitors.first());
        let fallback_ws_id = workspaces
            .iter()
            .find(|w| w.active)
            .or_else(|| workspaces.first())
            .map(|w| w.id.clone())
            .unwrap_or_else(|| "1".to_string());

        let mut out = Vec::with_capacity(raw_windows.len());
        for win in raw_windows {
            let mut thumb = win.stable_id.as_deref().and_then(|sid| thumbs.remove(sid));
            if thumb.is_none() && !thumbs.is_empty() {
                if let Some(ext) = self.ext_toplevels.iter().find(|e| {
                    !e.closed
                        && thumbs.contains_key(&e.identifier)
                        && e.app_id.eq_ignore_ascii_case(&win.app_id)
                        && e.title == win.title
                }) {
                    thumb = thumbs.remove(&ext.identifier);
                }
            }
            if thumb.is_none()
                && !win.minimized
                && active_ws_ids.contains(&win.workspace_id)
                && win.width > 16
                && win.height > 16
            {
                if let (Some(bg), Some(mon)) = (backdrop, active_mon) {
                    let sx = bg.width() as f32 / mon.width.max(1) as f32;
                    let sy = bg.height() as f32 / mon.height.max(1) as f32;
                    let rx = ((win.x - mon.x) as f32 * sx).round() as i32;
                    let ry = ((win.y - mon.y) as f32 * sy).round() as i32;
                    let rw = (win.width as f32 * sx).round().max(1.0) as u32;
                    let rh = (win.height as f32 * sy).round().max(1.0) as u32;
                    thumb = crop_pixmap(bg, rx, ry, rw, rh);
                }
            }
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
            out.push(WindowSnapshot {
                info: win,
                thumbnail: thumb,
                icon_name,
                display_ws_id,
            });
        }
        out
    }
}
