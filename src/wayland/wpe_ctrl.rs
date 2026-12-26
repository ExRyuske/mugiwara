use super::*;
use std::time::{Duration, Instant};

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
        self.wpe_cfg_mtime = std::fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
        let st = crate::wallpaper_engine::parse_steam_wpe_config(&cfg_path, &install).ok_or_else(
            || {
                crate::i18n::tr(
                    "Не удалось прочитать config.json Wallpaper Engine",
                    "Failed to read Wallpaper Engine config.json",
                )
                .to_string()
            },
        )?;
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
        let res = self.apply_wpe_config_now();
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
        res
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
        let Ok(mtime) = std::fs::metadata(&cfg_path).and_then(|m| m.modified()) else {
            return;
        };
        if self.wpe_cfg_mtime == Some(mtime) {
            return;
        }
        self.wpe_cfg_mtime = Some(mtime);
        let Some(install) = crate::wallpaper_engine::find_steam_wpe_install_dir() else {
            return;
        };
        if let Some(st) = crate::wallpaper_engine::parse_steam_wpe_config(&cfg_path, &install) {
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
}
