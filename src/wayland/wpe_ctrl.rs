use super::*;
use std::time::{Duration, Instant};

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

impl AppState {
    pub(super) fn apply_wpe_config_now(&mut self) -> Result<(), String> {
        if !self.config.wallpaper_engine.enabled || self.config.wallpaper_engine.bg.is_empty() {
            let _ = crate::wallpaper_engine::stop_wallpaper();
            return Ok(());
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
                Ok(())
            }
            Err(err) => {
                eprintln!("strawhat: wallpaper apply failed: {err}");
                Err(err)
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
        self.apply_steam_wpe_state(st)?;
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

    fn apply_steam_wpe_state(
        &mut self,
        st: crate::wallpaper_engine::SteamWpeState,
    ) -> Result<(), String> {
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
            self.config.wallpaper_engine.pause_on_fullscreen,
            self.config
                .wallpaper_engine
                .properties
                .get(&old_bg)
                .cloned()
                .unwrap_or_default(),
        );

        if let Some(bg) = st.selected_bg {
            self.config.wallpaper_engine.bg = bg;
            self.config.wallpaper_engine.enabled = true;
            self.config.wallpaper_engine.monitors = st.monitors;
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
            self.config.wallpaper_engine.pause_on_fullscreen = pfs;
        }
        if let Some(scaling) = st.scaling {
            self.config.wallpaper_engine.scaling = scaling;
        }
        for (k, v) in st.properties {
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
            self.config.wallpaper_engine.pause_on_fullscreen,
            self.config
                .wallpaper_engine
                .properties
                .get(&new_bg)
                .cloned()
                .unwrap_or_default(),
        );

        let _ = self.config.save();
        let running = crate::wallpaper_engine::is_running();
        let need_apply = new_plan != old_plan
            || (new_enabled && !new_bg.is_empty() && !running)
            || (!new_enabled && running);
        let res = if need_apply {
            self.apply_wpe_config_now()
        } else {
            Ok(())
        };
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
        res
    }

    pub(super) fn check_wpe_steam_sync(&mut self) {
        if !self.config.wallpaper_engine.sync_steam_ui {
            return;
        }
        if self
            .last_wpe_check
            .map(|t| t.elapsed() < Duration::from_millis(450))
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
        let res = self.apply_steam_wpe_state(st.clone());
        if let ActiveMode::Settings(s) = &mut self.active_mode {
            s.wpe_steam_state = Some(st);
            s.refresh_wpe();
            if let Err(err) = res {
                s.set_status(err, true);
            }
            if s.tab == SettingsTab::Wallpapers {
                self.needs_redraw = true;
            }
        }
    }
}
