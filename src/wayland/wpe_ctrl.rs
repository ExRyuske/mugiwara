use super::*;
use crate::config::WpePlaybackAction;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub(super) enum WpeWorkerCmd {
    Apply {
        gen: u64,
        bg: String,
        monitors: Vec<String>,
        monitor_bgs: BTreeMap<String, String>,
        fps: u32,
        volume: u32,
        silent: bool,
        scaling: String,
        props: BTreeMap<String, String>,
        extra_args: Vec<String>,
    },
    Stop {
        gen: u64,
        by_policy: bool,
    },
}

pub(super) enum WpeWorkerEvent {
    Applied {
        gen: u64,
        bg: String,
        result: Result<u32, String>,
    },
    Stopped {
        gen: u64,
        by_policy: bool,
        result: Result<(), String>,
    },
    LibraryScanned {
        engine_installed: bool,
        items: Vec<crate::wallpaper_engine::WpeItem>,
    },
    ThumbReady {
        id: String,
        pixmap: Pixmap,
    },
    ScanFinished,
    Imported {
        result: Result<crate::wallpaper_engine::WpeItem, String>,
    },
    ImportCancelled,
    Deleted {
        id: String,
        deleted_on_disk: bool,
        result: Result<(), String>,
    },
    BatchDeleted {
        deleted_on_disk: Vec<String>,
        hidden_ids: Vec<String>,
        failed: Vec<(String, String)>,
    },
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn policy_rank(a: WpePlaybackAction) -> u8 {
    match a {
        WpePlaybackAction::KeepRunning => 0,
        WpePlaybackAction::Pause => 1,
        WpePlaybackAction::Stop => 2,
    }
}

fn policy_status_text(action: WpePlaybackAction, reason: Option<&'static str>) -> Option<String> {
    if action == WpePlaybackAction::KeepRunning {
        return None;
    }
    let prefix = match action {
        WpePlaybackAction::Pause => crate::i18n::tr("На паузе", "Paused"),
        WpePlaybackAction::Stop => crate::i18n::tr("Остановлен", "Stopped"),
        WpePlaybackAction::KeepRunning => return None,
    };
    let why = match reason {
        Some("fullscreen") => crate::i18n::tr(
            "другое приложение в полный экран",
            "other application fullscreen",
        ),
        Some("maximized") => crate::i18n::tr(
            "другое приложение развёрнуто",
            "other application maximized",
        ),
        Some("focused") => {
            crate::i18n::tr("другое приложение выбрано", "other application focused")
        }
        Some("battery") => crate::i18n::tr("ноутбук от батареи", "laptop on battery"),
        _ => return Some(prefix.to_string()),
    };
    Some(format!("{prefix} ({why})"))
}

fn spawn_wpe_worker(
    latest_gen: Arc<AtomicU64>,
) -> (
    mpsc::Sender<WpeWorkerCmd>,
    mpsc::Sender<WpeWorkerEvent>,
    mpsc::Receiver<WpeWorkerEvent>,
) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WpeWorkerCmd>();
    let (ev_tx, ev_rx) = mpsc::channel::<WpeWorkerEvent>();
    let worker_ev_tx = ev_tx.clone();
    std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WpeWorkerCmd::Apply {
                    gen,
                    bg,
                    monitors,
                    monitor_bgs,
                    fps,
                    volume,
                    silent,
                    scaling,
                    props,
                    extra_args,
                } => {
                    if gen < latest_gen.load(Ordering::Relaxed) {
                        continue;
                    }
                    let result = crate::wallpaper_engine::apply_wallpaper_plan(
                        &bg,
                        &monitors,
                        &monitor_bgs,
                        fps,
                        volume,
                        silent,
                        &scaling,
                        &props,
                        &extra_args,
                    );
                    let ok = result.is_ok();
                    let _ = worker_ev_tx.send(WpeWorkerEvent::Applied {
                        gen,
                        bg: bg.clone(),
                        result,
                    });
                    if ok {
                        if let Some(item) = crate::wallpaper_engine::find_item(&bg) {
                            let _ = crate::wallpaper_engine::extract_hd_frame_if_video(&item);
                        }
                    }
                }
                WpeWorkerCmd::Stop { gen, by_policy } => {
                    if gen < latest_gen.load(Ordering::Relaxed) {
                        continue;
                    }
                    let result = crate::wallpaper_engine::stop_wallpaper();
                    let _ = worker_ev_tx.send(WpeWorkerEvent::Stopped {
                        gen,
                        by_policy,
                        result,
                    });
                }
            }
        }
    });
    (cmd_tx, ev_tx, ev_rx)
}

impl AppState {
    pub(super) fn ensure_wpe_worker(&mut self) {
        if self.wpe_worker_tx.is_some() {
            return;
        }
        let (cmd_tx, ev_tx, ev_rx) = spawn_wpe_worker(Arc::clone(&self.wpe_apply_gen));
        self.wpe_worker_tx = Some(cmd_tx);
        self.wpe_worker_ev_tx = Some(ev_tx);
        self.wpe_worker_rx = Some(ev_rx);
    }

    pub(super) fn init_wpe_on_startup(&mut self) {
        self.ensure_wpe_worker();
        self.wpe_workshop_sig = crate::wallpaper_engine::workshop_dirs_mtime_sig();
        self.wpe_steam_config_path = crate::wallpaper_engine::steam_wpe_config_path();
        if let Some(cfg_path) = self.wpe_steam_config_path.clone() {
            if !self.config.wallpaper_engine.bg.is_empty() {
                // Keep Strawhat's own selection; snapshot Steam config so only future edits sync in.
                if let (Ok(meta), Ok(bytes)) =
                    (std::fs::metadata(&cfg_path), std::fs::read(&cfg_path))
                {
                    if let Ok(mtime) = meta.modified() {
                        self.wpe_cfg_sig = Some((mtime, meta.len(), fnv1a_64(&bytes)));
                    }
                }
            } else {
                let _ = self.sync_from_steam_wpe_now();
            }
        }
        if self.config.wallpaper_engine.enabled && !self.config.wallpaper_engine.bg.is_empty() {
            let wpe_bg = self.config.wallpaper_engine.bg.clone();
            self.wallpaper_cache.set_wpe_bg(Some(wpe_bg));
            if !self.wpe_busy && !crate::wallpaper_engine::is_running() {
                self.request_wpe_apply();
            } else if !self.wpe_busy {
                self.wpe_child_pid = crate::wallpaper_engine::find_running_lwe_main_pids()
                    .into_iter()
                    .next()
                    .or_else(|| {
                        crate::wallpaper_engine::find_running_lwe_pids()
                            .into_iter()
                            .next()
                    })
                    .map(|p| p as u32);
            }
        }
        self.wpe_policy_dirty = true;
    }

    pub(super) fn wpe_is_running(&mut self) -> bool {
        if let Some(pid) = self.wpe_child_pid {
            if crate::wallpaper_engine::is_pid_alive(pid) {
                return true;
            }
            self.wpe_child_pid = None;
        }
        false
    }

    pub(super) fn visible_wpe_items(&self) -> Vec<crate::wallpaper_engine::WpeItem> {
        self.wpe_items_cache
            .iter()
            .filter(|it| !self.config.wallpaper_engine.hidden.contains(&it.id))
            .cloned()
            .collect()
    }

    pub(super) fn request_wpe_apply(&mut self) {
        self.wpe_pending_apply_at = None;
        self.wpe_policy_pending = None;
        if !self.config.wallpaper_engine.enabled || self.config.wallpaper_engine.bg.is_empty() {
            self.request_wpe_stop();
            return;
        }
        self.wpe_policy_state = WpePlaybackAction::KeepRunning;
        self.wpe_policy_reason = None;
        self.ensure_wpe_worker();
        let gen = self.wpe_apply_gen.fetch_add(1, Ordering::Relaxed) + 1;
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
        self.wpe_busy = true;
        if let Some(tx) = &self.wpe_worker_tx {
            let _ = tx.send(WpeWorkerCmd::Apply {
                gen,
                bg: bg.clone(),
                monitors: mons,
                monitor_bgs: self.config.wallpaper_engine.monitors.clone(),
                fps: self.config.wallpaper_engine.fps,
                volume: self.config.wallpaper_engine.volume,
                silent: self.config.wallpaper_engine.silent,
                scaling: self.config.wallpaper_engine.scaling.clone(),
                props,
                extra_args: self.config.wallpaper_engine.extra_args.clone(),
            });
        }
        self.wallpaper_cache.set_wpe_bg(Some(bg));
        self.reusable_overview_bg = None;
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.wpe_policy_status = None;
            st.set_status(crate::i18n::tr("Применяю…", "Applying…"), false);
            self.needs_redraw = true;
        }
    }

    pub(super) fn schedule_wpe_apply_debounced(&mut self, delay_ms: u64) {
        self.wpe_pending_apply_at = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    pub(super) fn flush_debounced_wpe_apply(&mut self) {
        let ready = self
            .wpe_pending_apply_at
            .map(|t| Instant::now() >= t)
            .unwrap_or(false);
        if ready {
            self.wpe_pending_apply_at = None;
            if self.config.wallpaper_engine.enabled && !self.config.wallpaper_engine.bg.is_empty() {
                self.request_wpe_apply();
            }
        }
    }

    pub(super) fn request_wpe_stop(&mut self) {
        self.wpe_pending_apply_at = None;
        self.wpe_policy_pending = None;
        self.wpe_policy_state = WpePlaybackAction::KeepRunning;
        self.wpe_policy_reason = None;
        self.ensure_wpe_worker();
        let gen = self.wpe_apply_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.wpe_busy = true;
        if let Some(tx) = &self.wpe_worker_tx {
            let _ = tx.send(WpeWorkerCmd::Stop {
                gen,
                by_policy: false,
            });
        }
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.wpe_running = false;
            st.wpe_policy_status = None;
            st.set_status(crate::i18n::tr("Остановка…", "Stopping…"), false);
            self.needs_redraw = true;
        }
    }

    fn request_wpe_stop_policy(&mut self) {
        self.ensure_wpe_worker();
        let gen = self.wpe_apply_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.wpe_busy = true;
        if let Some(tx) = &self.wpe_worker_tx {
            let _ = tx.send(WpeWorkerCmd::Stop {
                gen,
                by_policy: true,
            });
        }
    }

    pub(super) fn request_wpe_scan(&mut self, force_thumbs: bool) {
        if self.wpe_scanning {
            return;
        }
        self.ensure_wpe_worker();
        let Some(ev_tx) = self.wpe_worker_ev_tx.clone() else {
            return;
        };
        if force_thumbs {
            self.wpe_thumbs.clear();
        }
        let have_thumbs: HashSet<String> = self.wpe_thumbs.keys().cloned().collect();
        self.wpe_scanning = true;
        self.wpe_workshop_sig = crate::wallpaper_engine::workshop_dirs_mtime_sig();
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.wpe_scanning = true;
            if st.tab == SettingsTab::Wallpapers {
                self.needs_redraw = true;
            }
        }
        std::thread::spawn(move || {
            let engine_installed = crate::wallpaper_engine::is_installed();
            let items = crate::wallpaper_engine::discover_workshop_items();
            let items_for_thumbs = items.clone();
            let _ = ev_tx.send(WpeWorkerEvent::LibraryScanned {
                engine_installed,
                items,
            });
            for item in items_for_thumbs {
                if have_thumbs.contains(&item.id) {
                    continue;
                }
                if let Some(path) = crate::wallpaper_engine::resolve_preview_for_item(&item) {
                    if let Some(pm) = crate::ui::wallpaper::load_and_scale_image(&path, 320, 180) {
                        if ev_tx
                            .send(WpeWorkerEvent::ThumbReady {
                                id: item.id,
                                pixmap: pm,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            let _ = ev_tx.send(WpeWorkerEvent::ScanFinished);
        });
    }

    pub(super) fn request_wpe_import_local(&mut self) {
        self.ensure_wpe_worker();
        let Some(ev_tx) = self.wpe_worker_ev_tx.clone() else {
            return;
        };
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.set_status(crate::i18n::tr("Выбор файла…", "Picking file…"), false);
            self.needs_redraw = true;
        }
        std::thread::spawn(
            move || match crate::wallpaper_engine::pick_local_wallpaper_dialog() {
                Ok(Some(path)) => {
                    let result = crate::wallpaper_engine::import_local_wallpaper(&path);
                    let _ = ev_tx.send(WpeWorkerEvent::Imported { result });
                }
                Ok(None) => {
                    let _ = ev_tx.send(WpeWorkerEvent::ImportCancelled);
                }
                Err(e) => {
                    let _ = ev_tx.send(WpeWorkerEvent::Imported { result: Err(e) });
                }
            },
        );
    }

    pub(super) fn request_wpe_delete(&mut self, id: String) {
        self.ensure_wpe_worker();
        let Some(ev_tx) = self.wpe_worker_ev_tx.clone() else {
            return;
        };
        let Some(item) = self
            .wpe_items_cache
            .iter()
            .find(|it| it.id == id)
            .cloned()
            .or_else(|| crate::wallpaper_engine::find_item(&id))
        else {
            return;
        };
        let was_active = self.config.wallpaper_engine.bg == id
            || self
                .config
                .wallpaper_engine
                .monitors
                .values()
                .any(|v| v == &id);
        if was_active {
            if self.config.wallpaper_engine.bg == id {
                self.config.wallpaper_engine.bg.clear();
                self.config.wallpaper_engine.enabled = false;
            }
            self.config
                .wallpaper_engine
                .monitors
                .retain(|_, v| v != &id);
            let _ = self.config.save();
            if self.config.wallpaper_engine.bg.is_empty() {
                self.request_wpe_stop();
            } else {
                self.request_wpe_apply();
            }
            self.wallpaper_cache.set_wpe_bg(None);
            self.wallpaper_cache.invalidate();
            self.reusable_overview_bg = None;
        }
        std::thread::spawn(move || {
            let del_res = crate::wallpaper_engine::delete_wallpaper_item(&item);
            let (deleted_on_disk, result) = match del_res {
                Ok(on_disk) => (on_disk, Ok(())),
                Err(e) => (false, Err(e)),
            };
            let _ = ev_tx.send(WpeWorkerEvent::Deleted {
                id,
                deleted_on_disk,
                result,
            });
        });
    }

    pub(super) fn request_wpe_delete_batch(&mut self, ids: Vec<String>) {
        self.ensure_wpe_worker();
        let Some(ev_tx) = self.wpe_worker_ev_tx.clone() else {
            return;
        };
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut id_set = HashSet::new();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(item) = self
                .wpe_items_cache
                .iter()
                .find(|it| it.id == id)
                .cloned()
                .or_else(|| crate::wallpaper_engine::find_item(&id))
            {
                id_set.insert(item.id.clone());
                items.push(item);
            }
        }
        if items.is_empty() {
            return;
        }
        let was_active = id_set.contains(&self.config.wallpaper_engine.bg)
            || self
                .config
                .wallpaper_engine
                .monitors
                .values()
                .any(|v| id_set.contains(v));
        if was_active {
            if id_set.contains(&self.config.wallpaper_engine.bg) {
                self.config.wallpaper_engine.bg.clear();
                self.config.wallpaper_engine.enabled = false;
            }
            self.config
                .wallpaper_engine
                .monitors
                .retain(|_, v| !id_set.contains(v));
            let _ = self.config.save();
            if self.config.wallpaper_engine.bg.is_empty() {
                self.request_wpe_stop();
            } else {
                self.request_wpe_apply();
            }
            self.wallpaper_cache.set_wpe_bg(None);
            self.wallpaper_cache.invalidate();
            self.reusable_overview_bg = None;
        }
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.set_status(crate::i18n::tr("Удаление…", "Deleting…"), false);
            if st.tab == SettingsTab::Wallpapers {
                self.needs_redraw = true;
            }
        }
        std::thread::spawn(move || {
            let mut deleted_on_disk = Vec::new();
            let mut hidden_ids = Vec::new();
            let mut failed = Vec::new();
            for item in items {
                match crate::wallpaper_engine::delete_wallpaper_item(&item) {
                    Ok(true) => deleted_on_disk.push(item.id),
                    Ok(false) => hidden_ids.push(item.id),
                    Err(e) => failed.push((item.id, e)),
                }
            }
            let _ = ev_tx.send(WpeWorkerEvent::BatchDeleted {
                deleted_on_disk,
                hidden_ids,
                failed,
            });
        });
    }

    pub(super) fn sync_wpe_into_settings(&mut self, st: &mut SettingsState) {
        st.wpe_engine_cli_available = self.wpe_engine_installed;
        st.wpe_running = self.wpe_is_running();
        st.wpe_policy_status = policy_status_text(self.wpe_policy_state, self.wpe_policy_reason);
        st.wpe_items = self.visible_wpe_items();
        st.wpe_monitors = self
            .outputs
            .iter()
            .map(|o| o.name.clone())
            .filter(|n| !n.is_empty())
            .collect();
        st.wpe_scanning = self.wpe_scanning;
        st.wpe_loaded = true;
    }

    pub(super) fn sync_wpe_into_active_settings(&mut self) {
        let running = self.wpe_is_running();
        let policy_status = policy_status_text(self.wpe_policy_state, self.wpe_policy_reason);
        let items = self.visible_wpe_items();
        let monitors: Vec<String> = self
            .outputs
            .iter()
            .map(|o| o.name.clone())
            .filter(|n| !n.is_empty())
            .collect();
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.wpe_engine_cli_available = self.wpe_engine_installed;
            st.wpe_running = running;
            st.wpe_policy_status = policy_status;
            st.wpe_items = items;
            st.wpe_monitors = monitors;
            st.wpe_scanning = self.wpe_scanning;
            st.wpe_loaded = true;
        }
    }

    pub(super) fn poll_wpe_worker(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = self.wpe_worker_rx.as_ref() {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return;
        }
        let latest_gen = self.wpe_apply_gen.load(Ordering::Relaxed);
        let mut need_settings_redraw = false;
        let mut any_thumb = false;
        for ev in events {
            match ev {
                WpeWorkerEvent::Applied { gen, bg, result } => {
                    if gen == latest_gen {
                        self.wpe_busy = false;
                    }
                    match result {
                        Ok(pid) => {
                            if gen == latest_gen {
                                self.wpe_child_pid = Some(pid);
                                self.wpe_policy_state = WpePlaybackAction::KeepRunning;
                                self.wpe_policy_reason = None;
                                self.wpe_policy_dirty = true;
                                self.wallpaper_cache.set_wpe_bg(Some(bg.clone()));
                                self.reusable_overview_bg = None;
                                if let ActiveMode::Settings(st) = &mut self.active_mode {
                                    st.wpe_running = true;
                                    st.wpe_policy_status = None;
                                    st.set_status(
                                        format!(
                                            "{}: {bg}",
                                            crate::i18n::tr("Применено", "Applied")
                                        ),
                                        false,
                                    );
                                    if st.tab == SettingsTab::Wallpapers {
                                        need_settings_redraw = true;
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("strawhat: wallpaper apply failed: {err}");
                            if gen == latest_gen {
                                self.wpe_child_pid = None;
                                if let ActiveMode::Settings(st) = &mut self.active_mode {
                                    st.wpe_running = false;
                                    st.set_status(err, true);
                                    if st.tab == SettingsTab::Wallpapers {
                                        need_settings_redraw = true;
                                    }
                                }
                            }
                        }
                    }
                }
                WpeWorkerEvent::Stopped {
                    gen,
                    by_policy,
                    result,
                } => {
                    if gen == latest_gen {
                        self.wpe_busy = false;
                        self.wpe_child_pid = None;
                        if let ActiveMode::Settings(st) = &mut self.active_mode {
                            st.wpe_running = false;
                            if by_policy {
                                st.wpe_policy_status = policy_status_text(
                                    self.wpe_policy_state,
                                    self.wpe_policy_reason,
                                );
                            } else {
                                st.wpe_policy_status = None;
                                match result {
                                    Ok(()) => st.set_status(
                                        crate::i18n::tr("Обои остановлены", "Wallpaper stopped"),
                                        false,
                                    ),
                                    Err(e) => st.set_status(e, true),
                                }
                            }
                            if st.tab == SettingsTab::Wallpapers {
                                need_settings_redraw = true;
                            }
                        }
                    }
                }
                WpeWorkerEvent::LibraryScanned {
                    engine_installed,
                    items,
                } => {
                    self.wpe_engine_installed = engine_installed;
                    self.wpe_items_cache = items;
                    let visible = self.visible_wpe_items();
                    let running = self.wpe_is_running();
                    if let ActiveMode::Settings(st) = &mut self.active_mode {
                        st.wpe_engine_cli_available = engine_installed;
                        st.wpe_running = running;
                        st.wpe_items = visible;
                        st.wpe_monitors = self
                            .outputs
                            .iter()
                            .map(|o| o.name.clone())
                            .filter(|n| !n.is_empty())
                            .collect();
                        st.wpe_loaded = true;
                        if st.tab == SettingsTab::Wallpapers {
                            need_settings_redraw = true;
                        }
                    }
                }
                WpeWorkerEvent::ThumbReady { id, pixmap } => {
                    self.wpe_thumbs.insert(id, pixmap);
                    any_thumb = true;
                }
                WpeWorkerEvent::ScanFinished => {
                    self.wpe_scanning = false;
                    if let ActiveMode::Settings(st) = &mut self.active_mode {
                        st.wpe_scanning = false;
                        if st.tab == SettingsTab::Wallpapers {
                            need_settings_redraw = true;
                        }
                    }
                }
                WpeWorkerEvent::Imported { result } => match result {
                    Ok(item) => {
                        let id = item.id.clone();
                        let title = item.title.clone();
                        self.config.wallpaper_engine.hidden.retain(|h| h != &id);
                        self.config.wallpaper_engine.bg = id.clone();
                        self.config.wallpaper_engine.monitors.clear();
                        self.config.wallpaper_engine.enabled = true;
                        let _ = self.config.save();
                        self.request_wpe_apply();
                        self.request_wpe_scan(false);
                        if let ActiveMode::Settings(st) = &mut self.active_mode {
                            st.set_status(
                                format!("{}: {title}", crate::i18n::tr("Добавлено", "Imported")),
                                false,
                            );
                            if st.tab == SettingsTab::Wallpapers {
                                need_settings_redraw = true;
                            }
                        }
                    }
                    Err(e) => {
                        if let ActiveMode::Settings(st) = &mut self.active_mode {
                            st.set_status(e, true);
                            if st.tab == SettingsTab::Wallpapers {
                                need_settings_redraw = true;
                            }
                        }
                    }
                },
                WpeWorkerEvent::ImportCancelled => {
                    if let ActiveMode::Settings(st) = &mut self.active_mode {
                        st.set_status(crate::i18n::tr("Отменено", "Cancelled"), false);
                        if st.tab == SettingsTab::Wallpapers {
                            need_settings_redraw = true;
                        }
                    }
                }
                WpeWorkerEvent::Deleted {
                    id,
                    deleted_on_disk,
                    result,
                } => match result {
                    Ok(()) => {
                        if !deleted_on_disk && !self.config.wallpaper_engine.hidden.contains(&id) {
                            self.config.wallpaper_engine.hidden.push(id.clone());
                        }
                        self.config.wallpaper_engine.properties.remove(&id);
                        let _ = self.config.save();
                        self.wpe_thumbs.remove(&id);
                        if deleted_on_disk {
                            self.wpe_items_cache.retain(|it| it.id != id);
                        }
                        let visible = self.visible_wpe_items();
                        if let ActiveMode::Settings(st) = &mut self.active_mode {
                            st.wpe_confirm_delete = None;
                            st.wpe_items = visible;
                            st.set_status(
                                if deleted_on_disk {
                                    crate::i18n::tr("Обои удалены", "Wallpaper deleted")
                                } else {
                                    crate::i18n::tr("Обои скрыты", "Wallpaper hidden")
                                },
                                false,
                            );
                            if st.tab == SettingsTab::Wallpapers {
                                need_settings_redraw = true;
                            }
                        }
                    }
                    Err(e) => {
                        if let ActiveMode::Settings(st) = &mut self.active_mode {
                            st.wpe_confirm_delete = None;
                            st.set_status(e, true);
                            if st.tab == SettingsTab::Wallpapers {
                                need_settings_redraw = true;
                            }
                        }
                    }
                },
                WpeWorkerEvent::BatchDeleted {
                    deleted_on_disk,
                    hidden_ids,
                    failed,
                } => {
                    for id in &hidden_ids {
                        if !self.config.wallpaper_engine.hidden.contains(id) {
                            self.config.wallpaper_engine.hidden.push(id.clone());
                        }
                        self.config.wallpaper_engine.properties.remove(id);
                        self.wpe_thumbs.remove(id);
                    }
                    for id in &deleted_on_disk {
                        self.config.wallpaper_engine.properties.remove(id);
                        self.wpe_thumbs.remove(id);
                    }
                    if !deleted_on_disk.is_empty() {
                        let del_set: HashSet<&str> =
                            deleted_on_disk.iter().map(String::as_str).collect();
                        self.wpe_items_cache
                            .retain(|it| !del_set.contains(it.id.as_str()));
                    }
                    let _ = self.config.save();
                    let visible = self.visible_wpe_items();
                    let del_n = deleted_on_disk.len();
                    let hid_n = hidden_ids.len();
                    let fail_n = failed.len();
                    if let ActiveMode::Settings(st) = &mut self.active_mode {
                        st.clear_wpe_selection();
                        st.wpe_items = visible;
                        let mut parts = Vec::new();
                        if del_n > 0 {
                            parts.push(format!(
                                "{}: {del_n}",
                                crate::i18n::tr("Удалено", "Deleted")
                            ));
                        }
                        if hid_n > 0 {
                            parts.push(format!("{}: {hid_n}", crate::i18n::tr("Скрыто", "Hidden")));
                        }
                        if fail_n > 0 {
                            parts
                                .push(format!("{}: {fail_n}", crate::i18n::tr("Ошибок", "Errors")));
                        }
                        if !parts.is_empty() {
                            st.set_status(parts.join(" · "), fail_n > 0);
                        }
                        if st.tab == SettingsTab::Wallpapers {
                            need_settings_redraw = true;
                        }
                    }
                }
            }
        }
        if any_thumb {
            if let ActiveMode::Settings(st) = &self.active_mode {
                if st.tab == SettingsTab::Wallpapers {
                    need_settings_redraw = true;
                }
            }
        }
        if need_settings_redraw {
            self.needs_redraw = true;
        }
    }

    pub(super) fn evaluate_wpe_playback_policy(&mut self) {
        if !self.config.wallpaper_engine.enabled || self.config.wallpaper_engine.bg.is_empty() {
            self.wpe_policy_pending = None;
            self.wpe_policy_state = WpePlaybackAction::KeepRunning;
            self.wpe_policy_reason = None;
            self.wpe_policy_dirty = false;
            return;
        }
        let battery_rule = self.config.wallpaper_engine.on_battery;
        let battery_stale = battery_rule != WpePlaybackAction::KeepRunning
            && self
                .wpe_last_battery_check
                .map(|(t, _)| t.elapsed() >= Duration::from_secs(5))
                .unwrap_or(true);
        if !self.wpe_policy_dirty && !battery_stale {
            return;
        }
        self.wpe_policy_dirty = false;

        // Keep live wallpaper playing while user configures the Wallpapers tab.
        let configuring_wallpapers = matches!(
            &self.active_mode,
            ActiveMode::Settings(st) if st.tab == SettingsTab::Wallpapers
        );
        if configuring_wallpapers {
            if self.wpe_policy_state != WpePlaybackAction::KeepRunning {
                self.wpe_policy_pending =
                    Some((WpePlaybackAction::KeepRunning, None, Instant::now()));
            } else {
                self.wpe_policy_pending = None;
            }
            return;
        }

        let cfg = &self.config.wallpaper_engine;
        let mut desired = WpePlaybackAction::KeepRunning;
        let mut reason: Option<&'static str> = None;
        let mut consider = |act: WpePlaybackAction, why: &'static str| {
            if policy_rank(act) > policy_rank(desired) {
                desired = act;
                reason = Some(why);
            }
        };

        if battery_rule != WpePlaybackAction::KeepRunning {
            let on_bat = if battery_stale {
                let v = crate::wallpaper_engine::is_on_battery();
                self.wpe_last_battery_check = Some((Instant::now(), v));
                v
            } else {
                self.wpe_last_battery_check.map(|(_, v)| v).unwrap_or(false)
            };
            if on_bat {
                consider(battery_rule, "battery");
            }
        }

        if cfg.on_fullscreen != WpePlaybackAction::KeepRunning
            || cfg.on_maximized != WpePlaybackAction::KeepRunning
            || cfg.on_other_focused != WpePlaybackAction::KeepRunning
        {
            let wins = self.current_windows();
            let workspaces = self.current_workspaces(&wins);
            let monitors = self.compositor_backend.monitors();
            let active_ws_ids: Vec<String> = workspaces
                .iter()
                .filter(|w| w.active)
                .map(|w| w.id.clone())
                .collect();
            let on_active = |w: &WindowInfo| {
                !w.minimized
                    && (active_ws_ids.is_empty() || active_ws_ids.contains(&w.workspace_id))
            };
            if cfg.on_fullscreen != WpePlaybackAction::KeepRunning
                && wins.iter().any(|w| w.fullscreen && on_active(w))
            {
                consider(cfg.on_fullscreen, "fullscreen");
            }
            if cfg.on_maximized != WpePlaybackAction::KeepRunning {
                let any_max = wins.iter().any(|w| {
                    if !on_active(w) {
                        return false;
                    }
                    if !w.floating {
                        return true;
                    }
                    let mon = monitors
                        .iter()
                        .find(|m| !w.monitor.is_empty() && m.name == w.monitor)
                        .or_else(|| monitors.iter().find(|m| m.focused))
                        .or_else(|| monitors.first());
                    if let Some(m) = mon {
                        let (_, _, wa_w, wa_h) = m.work_area();
                        let area = (w.width.max(0) as f64) * (w.height.max(0) as f64);
                        let wa_area = (wa_w.max(1) as f64) * (wa_h.max(1) as f64);
                        return area >= 0.85 * wa_area;
                    }
                    false
                });
                if any_max {
                    consider(cfg.on_maximized, "maximized");
                }
            }
            if cfg.on_other_focused != WpePlaybackAction::KeepRunning
                && wins.iter().any(|w| w.focused && on_active(w))
            {
                consider(cfg.on_other_focused, "focused");
            }
        }

        if desired == self.wpe_policy_state && reason == self.wpe_policy_reason {
            self.wpe_policy_pending = None;
            return;
        }
        let delay_ms = match desired {
            WpePlaybackAction::Stop => 350,
            WpePlaybackAction::Pause | WpePlaybackAction::KeepRunning => 150,
        };
        self.wpe_policy_pending = Some((
            desired,
            reason,
            Instant::now() + Duration::from_millis(delay_ms),
        ));
    }

    pub(super) fn flush_wpe_playback_policy(&mut self) {
        let Some((desired, reason, deadline)) = self.wpe_policy_pending else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        self.wpe_policy_pending = None;
        let prev = self.wpe_policy_state;
        self.wpe_policy_state = desired;
        self.wpe_policy_reason = reason;
        match desired {
            WpePlaybackAction::KeepRunning => {
                if prev == WpePlaybackAction::Pause {
                    if let Some(pid) = self.wpe_child_pid {
                        if crate::wallpaper_engine::is_pid_alive(pid) {
                            let _ = crate::wallpaper_engine::resume_process_group(pid);
                        } else {
                            self.wpe_child_pid = None;
                            if self.config.wallpaper_engine.enabled
                                && !self.config.wallpaper_engine.bg.is_empty()
                            {
                                self.request_wpe_apply();
                            }
                        }
                    } else if self.config.wallpaper_engine.enabled
                        && !self.config.wallpaper_engine.bg.is_empty()
                    {
                        self.request_wpe_apply();
                    }
                } else if !self.wpe_is_running()
                    && !self.wpe_busy
                    && self.config.wallpaper_engine.enabled
                    && !self.config.wallpaper_engine.bg.is_empty()
                {
                    self.request_wpe_apply();
                }
            }
            WpePlaybackAction::Pause => {
                if self.wpe_is_running() {
                    if let Some(pid) = self.wpe_child_pid {
                        let _ = crate::wallpaper_engine::pause_process_group(pid);
                    }
                }
            }
            WpePlaybackAction::Stop => {
                if self.wpe_is_running() {
                    self.request_wpe_stop_policy();
                }
            }
        }
        let status_txt = policy_status_text(self.wpe_policy_state, self.wpe_policy_reason);
        if let ActiveMode::Settings(st) = &mut self.active_mode {
            st.wpe_policy_status = status_txt;
            if st.tab == SettingsTab::Wallpapers {
                self.needs_redraw = true;
            }
        }
    }

    pub(super) fn check_wpe_workshop_dirs_changed(&mut self) {
        let on_wallpapers = matches!(
            &self.active_mode,
            ActiveMode::Settings(st) if st.tab == SettingsTab::Wallpapers
        );
        if !on_wallpapers || self.wpe_scanning {
            return;
        }
        if self
            .last_workshop_check
            .map(|t| t.elapsed() < Duration::from_millis(2000))
            .unwrap_or(false)
        {
            return;
        }
        self.last_workshop_check = Some(Instant::now());
        let sig = crate::wallpaper_engine::workshop_dirs_mtime_sig();
        if sig != self.wpe_workshop_sig {
            self.wpe_workshop_sig = sig;
            self.request_wpe_scan(false);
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
        let cfg_path = crate::wallpaper_engine::steam_wpe_config_path().ok_or_else(|| {
            crate::i18n::tr(
                "config.json не найден — откройте Wallpaper Engine и выберите обои",
                "config.json not found — open Wallpaper Engine and pick a wallpaper",
            )
            .to_string()
        })?;
        self.wpe_steam_config_path = Some(cfg_path.clone());
        let meta = std::fs::metadata(&cfg_path).ok();
        let bytes = std::fs::read(&cfg_path).map_err(|_| {
            crate::i18n::tr(
                "Не удалось прочитать config.json Wallpaper Engine",
                "Failed to read Wallpaper Engine config.json",
            )
            .to_string()
        })?;
        let raw = String::from_utf8_lossy(&bytes);
        let st = crate::wallpaper_engine::parse_steam_wpe_config_str(&raw, &install).ok_or_else(
            || {
                crate::i18n::tr(
                    "Не удалось прочитать config.json Wallpaper Engine",
                    "Failed to read Wallpaper Engine config.json",
                )
                .to_string()
            },
        )?;
        if let Some(m) = meta {
            if let Ok(mtime) = m.modified() {
                self.wpe_cfg_sig = Some((mtime, m.len(), fnv1a_64(&bytes)));
            }
        }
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
        let old_enabled = self.config.wallpaper_engine.enabled;
        let old_bg = self.config.wallpaper_engine.bg.clone();
        let old_plan = (
            old_enabled,
            old_bg.clone(),
            self.config.wallpaper_engine.monitors.clone(),
            self.config.wallpaper_engine.fps,
            self.config.wallpaper_engine.volume,
            self.config.wallpaper_engine.silent,
            self.config.wallpaper_engine.scaling.clone(),
            self.config.wallpaper_engine.on_fullscreen,
            self.config
                .wallpaper_engine
                .properties
                .get(&old_bg)
                .cloned()
                .unwrap_or_default(),
        );

        if let Some(bg) = st.selected_bg.clone() {
            self.config.wallpaper_engine.bg = bg;
            self.config.wallpaper_engine.enabled = true;
            self.config.wallpaper_engine.monitors = st.monitors.clone();
        } else if st.has_wallpaperconfig {
            self.config.wallpaper_engine.enabled = false;
            self.config.wallpaper_engine.monitors.clear();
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
            self.config.wallpaper_engine.on_fullscreen = if pfs {
                WpePlaybackAction::Pause
            } else {
                WpePlaybackAction::KeepRunning
            };
        }
        if let Some(scaling) = st.scaling.clone() {
            self.config.wallpaper_engine.scaling = scaling;
        }
        for (k, v) in st.properties.clone() {
            self.config.wallpaper_engine.properties.insert(k, v);
        }

        let new_enabled = self.config.wallpaper_engine.enabled;
        let new_bg = self.config.wallpaper_engine.bg.clone();
        let new_plan = (
            new_enabled,
            new_bg.clone(),
            self.config.wallpaper_engine.monitors.clone(),
            self.config.wallpaper_engine.fps,
            self.config.wallpaper_engine.volume,
            self.config.wallpaper_engine.silent,
            self.config.wallpaper_engine.scaling.clone(),
            self.config.wallpaper_engine.on_fullscreen,
            self.config
                .wallpaper_engine
                .properties
                .get(&new_bg)
                .cloned()
                .unwrap_or_default(),
        );

        let _ = self.config.save();
        let running = self.wpe_is_running();
        if new_plan != old_plan || (new_enabled && !new_bg.is_empty() && !running) {
            if new_enabled && !new_bg.is_empty() {
                self.request_wpe_apply();
            } else {
                self.request_wpe_stop();
            }
        } else if !new_enabled && running {
            self.request_wpe_stop();
        }
        if new_enabled != old_enabled || new_bg != old_bg {
            let hint = if new_enabled && !new_bg.is_empty() {
                Some(new_bg)
            } else {
                None
            };
            self.wallpaper_cache.set_wpe_bg(hint);
            self.wallpaper_cache.invalidate();
            self.reusable_overview_bg = None;
        }
    }

    pub(super) fn check_wpe_steam_sync(&mut self) {
        if self
            .last_wpe_check
            .map(|t| t.elapsed() < Duration::from_millis(2000))
            .unwrap_or(false)
        {
            return;
        }
        self.last_wpe_check = Some(Instant::now());
        if self
            .wpe_steam_config_path
            .as_ref()
            .map(|p| !p.is_file())
            .unwrap_or(true)
        {
            self.wpe_steam_config_path = crate::wallpaper_engine::steam_wpe_config_path();
        }
        let Some(cfg_path) = self.wpe_steam_config_path.clone() else {
            return;
        };
        let Ok(meta) = std::fs::metadata(&cfg_path) else {
            return;
        };
        let Ok(mtime) = meta.modified() else {
            return;
        };
        let len = meta.len();
        if let Some((prev_mtime, prev_len, _)) = self.wpe_cfg_sig {
            if prev_mtime == mtime && prev_len == len {
                return;
            }
        }
        let Ok(bytes) = std::fs::read(&cfg_path) else {
            return;
        };
        let hash = fnv1a_64(&bytes);
        if let Some((_, _, prev_hash)) = self.wpe_cfg_sig {
            if prev_hash == hash {
                self.wpe_cfg_sig = Some((mtime, len, hash));
                return;
            }
        }
        let Some(install) = crate::wallpaper_engine::find_steam_wpe_install_dir() else {
            return;
        };
        let raw = String::from_utf8_lossy(&bytes);
        let Some(st) = crate::wallpaper_engine::parse_steam_wpe_config_str(&raw, &install) else {
            // Leave wpe_cfg_sig unchanged so a mid-write partial file retries on the next tick.
            return;
        };
        self.wpe_cfg_sig = Some((mtime, len, hash));
        self.apply_steam_wpe_state(st);
        let running = self.wpe_is_running();
        if let ActiveMode::Settings(s) = &mut self.active_mode {
            s.wpe_running = running;
            if s.tab == SettingsTab::Wallpapers {
                self.needs_redraw = true;
            }
        }
    }
}
