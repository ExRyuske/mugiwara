use crate::config::Config;
use crate::i18n::tr;
use crate::ui::draw::{
    draw_close_icon, draw_gear_icon, draw_shadow_rounded_rect, fill_rect, fill_rounded_rect,
    stroke_rounded_rect, theme, TextRenderer,
};
use crate::ui::overview::{ease_out_quart, RectF};
use crate::wallpaper_engine::{self, SteamWpeState};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Shortcuts,
    Wallpapers,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsHit {
    Close,
    Tab(SettingsTab),
    Language(String),
    Toggle(String),
    ShortcutRow(String),
    WpeLaunchSteamUi,
    WpeSyncNow,
    WpeStop,
    WpeToggleSteamSync,
    AiModelDropdown,
    AiSelectModel(String),
    AiWakeWordsField,
    AiToggle(String),
    AiOpenPrompt,
    AiOpenOpenCode,
    AiResetChat,
    AiInstallGigaAm,
    AiClearScreen,
    ResetDefaults,
    Done,
}

type OpenCodeFetchResult = (Option<String>, Result<Vec<String>, String>);

pub struct SettingsState {
    pub tab: SettingsTab,
    pub selected_idx: usize,
    pub recording_id: Option<String>,
    pub hover: Option<SettingsHit>,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub status_msg: Option<(String, bool)>,
    pub anim_progress: f32,
    pub panel_rect: Option<RectF>,
    pub hit_regions: Vec<(RectF, SettingsHit)>,
    pub wpe_loaded: bool,
    pub wpe_steam_ui_available: bool,
    pub wpe_engine_cli_available: bool,
    pub wpe_steam_state: Option<SteamWpeState>,
    pub opencode_version: Option<String>,
    pub opencode_checked: bool,
    pub opencode_models: Vec<String>,
    pub opencode_models_loading: bool,
    pub opencode_models_err: Option<String>,
    pub model_dropdown_open: bool,
    pub model_dropdown_scroll_y: f32,
    pub model_dropdown_max_scroll_y: f32,
    pub model_dropdown_rect: Option<RectF>,
    pub wake_field_focused: bool,
    pub wake_field_all_selected: bool,
    pub caret_visible: bool,
    pub wake_words_draft: String,
    opencode_fetch_rx: Option<std::sync::mpsc::Receiver<OpenCodeFetchResult>>,
}

impl SettingsState {
    pub fn new() -> Self {
        Self {
            tab: SettingsTab::General,
            selected_idx: 0,
            recording_id: None,
            hover: None,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            status_msg: None,
            anim_progress: 0.0,
            panel_rect: None,
            hit_regions: Vec::new(),
            wpe_loaded: false,
            wpe_steam_ui_available: false,
            wpe_engine_cli_available: false,
            wpe_steam_state: None,
            opencode_version: None,
            opencode_checked: false,
            opencode_models: Vec::new(),
            opencode_models_loading: false,
            opencode_models_err: None,
            model_dropdown_open: false,
            model_dropdown_scroll_y: 0.0,
            model_dropdown_max_scroll_y: 0.0,
            model_dropdown_rect: None,
            wake_field_focused: false,
            wake_field_all_selected: false,
            caret_visible: true,
            wake_words_draft: String::new(),
            opencode_fetch_rx: None,
        }
    }

    pub fn ensure_opencode_loaded(&mut self, config: &Config) {
        if !self.opencode_checked && !self.opencode_models_loading {
            self.start_opencode_fetch(config);
        }
    }

    pub fn start_opencode_fetch(&mut self, config: &Config) {
        let ai_cfg = config.ai.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.opencode_fetch_rx = Some(rx);
        self.opencode_models_loading = true;
        self.opencode_models_err = None;
        std::thread::spawn(move || {
            let ver = crate::ai::opencode::opencode_version(&ai_cfg.opencode_bin);
            let models = if ver.is_some() {
                crate::ai::opencode::list_opencode_models(&ai_cfg)
            } else {
                Err(tr("OpenCode не установлен", "OpenCode not installed").to_string())
            };
            let _ = tx.send((ver, models));
        });
    }

    pub fn poll_opencode_fetch(&mut self) -> bool {
        let Some(rx) = self.opencode_fetch_rx.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok((ver, models_res)) => {
                self.opencode_version = ver;
                self.opencode_checked = true;
                self.opencode_models_loading = false;
                match models_res {
                    Ok(models) => {
                        self.opencode_models = models;
                        self.opencode_models_err = None;
                    }
                    Err(err) => {
                        self.opencode_models_err = Some(err);
                    }
                }
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.opencode_fetch_rx = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.opencode_checked = true;
                self.opencode_models_loading = false;
                false
            }
        }
    }

    pub fn is_opencode_loading(&self) -> bool {
        self.opencode_fetch_rx.is_some()
    }

    pub fn ensure_wpe_loaded(&mut self) {
        if !self.wpe_loaded {
            self.refresh_wpe();
        }
    }

    pub fn refresh_wpe(&mut self) {
        self.wpe_engine_cli_available = wallpaper_engine::is_installed();
        if let Some(install) = wallpaper_engine::find_steam_wpe_install_dir() {
            self.wpe_steam_ui_available = true;
            let cfg_path = install.join("config.json");
            self.wpe_steam_state = wallpaper_engine::parse_steam_wpe_config(&cfg_path, &install);
        } else {
            self.wpe_steam_ui_available = false;
            self.wpe_steam_state = None;
        }
        self.wpe_loaded = true;
    }

    pub fn set_tab(&mut self, tab: SettingsTab) {
        if self.tab != tab {
            self.tab = tab;
            self.recording_id = None;
            self.model_dropdown_open = false;
            self.model_dropdown_scroll_y = 0.0;
            self.model_dropdown_rect = None;
            self.wake_field_focused = false;
            self.wake_field_all_selected = false;
            self.selected_idx = 0;
            self.scroll_y = 0.0;
            self.status_msg = None;
            if tab == SettingsTab::Wallpapers {
                self.ensure_wpe_loaded();
            }
        }
    }

    #[cfg(test)]
    pub fn is_recording(&self) -> bool {
        self.recording_id.is_some()
    }

    pub fn start_recording(&mut self, id: String) {
        self.model_dropdown_open = false;
        self.wake_field_focused = false;
        self.wake_field_all_selected = false;
        self.recording_id = Some(id);
        self.status_msg = None;
    }

    pub fn cancel_recording(&mut self) -> bool {
        self.recording_id.take().is_some()
    }

    pub fn scroll_by(&mut self, dy: f32) {
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, self.max_scroll_y);
    }

    pub fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        self.status_msg = Some((msg.into(), is_err));
    }

    pub fn hit_test(&self, px: f32, py: f32) -> Option<SettingsHit> {
        for (rect, hit) in self.hit_regions.iter().rev() {
            if rect.contains(px, py) {
                return Some(hit.clone());
            }
        }
        None
    }

    pub fn render(
        &mut self,
        pixmap: &mut Pixmap,
        scale: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        if self.tab == SettingsTab::Wallpapers {
            self.ensure_wpe_loaded();
        }
        if self.tab == SettingsTab::Assistant {
            self.ensure_opencode_loaded(config);
        }
        self.hit_regions.clear();
        self.model_dropdown_rect = None;
        let sw = pixmap.width() as f32;
        let sh = pixmap.height() as f32;
        let s = scale.max(1.0);
        let ease = ease_out_quart(self.anim_progress.clamp(0.0, 1.0));
        let pop = 0.97 + 0.03 * ease;

        // Soft dimmed modal backdrop
        pixmap.fill(Color::from_rgba8(8, 10, 15, (152.0 * ease).round() as u8));

        let base_w = (sw * 0.68)
            .clamp(620.0 * s, 820.0 * s)
            .min((sw - 36.0 * s).max(320.0));
        let base_h = (sh * 0.82)
            .clamp(480.0 * s, 720.0 * s)
            .min((sh - 36.0 * s).max(320.0));
        let pw = base_w * pop;
        let ph = base_h * pop;
        let px = (sw - pw) * 0.5;
        let py = (sh - ph) * 0.5;
        let ps = s * pop;
        let pr = 18.0 * ps;
        self.panel_rect = Some(RectF {
            x: px,
            y: py,
            w: pw,
            h: ph,
        });

        draw_shadow_rounded_rect(pixmap, px, py, pw, ph, pr, 5);
        fill_rounded_rect(pixmap, px, py, pw, ph, pr, theme::dock_bg());
        stroke_rounded_rect(pixmap, px, py, pw, ph, pr, 1.2 * ps, theme::border());

        // Header
        let pad_x = 24.0 * ps;
        let hdr_h = 56.0 * ps;
        draw_gear_icon(
            pixmap,
            px + pad_x + 10.0 * ps,
            py + hdr_h * 0.5,
            9.5 * ps,
            theme::accent(),
        );
        let title_str = tr("Настройки", "Settings");
        let title_x = px + pad_x + 28.0 * ps;
        let title_w = text.measure(title_str, 18.0 * ps, true);
        text.draw(
            pixmap,
            title_str,
            title_x,
            py + hdr_h * 0.5 + 6.0 * ps,
            18.0 * ps,
            theme::text(),
            true,
        );

        let ver_txt = concat!("v", env!("CARGO_PKG_VERSION"));
        let ver_w = text.measure(ver_txt, 10.5 * ps, true) + 12.0 * ps;
        let ver_x = title_x + title_w + 10.0 * ps;
        let ver_y = py + hdr_h * 0.5 - 9.0 * ps;
        fill_rounded_rect(
            pixmap,
            ver_x,
            ver_y,
            ver_w,
            18.0 * ps,
            9.0 * ps,
            theme::surface(),
        );
        stroke_rounded_rect(
            pixmap,
            ver_x,
            ver_y,
            ver_w,
            18.0 * ps,
            9.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        text.draw_centered(
            pixmap,
            ver_txt,
            ver_x + ver_w * 0.5,
            ver_y + 12.6 * ps,
            10.5 * ps,
            theme::text_muted(),
            true,
        );

        // Close button
        let cr = 14.0 * ps;
        let ccx = px + pw - pad_x - cr;
        let ccy = py + hdr_h * 0.5;
        let crect = RectF {
            x: ccx - cr,
            y: ccy - cr,
            w: cr * 2.0,
            h: cr * 2.0,
        };
        let close_hov = matches!(self.hover, Some(SettingsHit::Close));
        fill_rounded_rect(
            pixmap,
            crect.x,
            crect.y,
            crect.w,
            crect.h,
            cr,
            if close_hov {
                theme::danger()
            } else {
                theme::surface_hover()
            },
        );
        draw_close_icon(
            pixmap,
            ccx,
            ccy,
            4.5 * ps,
            1.7 * ps,
            if close_hov {
                theme::danger_fg()
            } else {
                theme::text()
            },
        );
        self.hit_regions.push((crect, SettingsHit::Close));

        // Full-width segmented tab bar
        let tray_x = px + pad_x;
        let tray_y = py + hdr_h;
        let tray_w = pw - pad_x * 2.0;
        let tray_h = 36.0 * ps;
        let tray_pad = 3.0 * ps;
        fill_rounded_rect(
            pixmap,
            tray_x,
            tray_y,
            tray_w,
            tray_h,
            10.0 * ps,
            theme::card_bg(),
        );
        stroke_rounded_rect(
            pixmap,
            tray_x,
            tray_y,
            tray_w,
            tray_h,
            10.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        let tabs = [
            (SettingsTab::General, tr("Общие", "General")),
            (SettingsTab::Shortcuts, tr("Горячие клавиши", "Shortcuts")),
            (SettingsTab::Wallpapers, tr("Обои", "Wallpapers")),
            (SettingsTab::Assistant, tr("ИИ-ассистент", "AI Assistant")),
        ];
        let seg_w = (tray_w - tray_pad * 2.0) / tabs.len() as f32;
        let seg_h = tray_h - tray_pad * 2.0;
        for (idx, (tab_kind, tab_lbl)) in tabs.iter().enumerate() {
            let active = self.tab == *tab_kind;
            let hov = matches!(self.hover, Some(SettingsHit::Tab(t)) if t == *tab_kind);
            let trect = RectF {
                x: tray_x + tray_pad + idx as f32 * seg_w,
                y: tray_y + tray_pad,
                w: seg_w,
                h: seg_h,
            };
            if active || hov {
                fill_rounded_rect(
                    pixmap,
                    trect.x,
                    trect.y,
                    trect.w,
                    trect.h,
                    7.5 * ps,
                    if active {
                        theme::accent_soft()
                    } else {
                        theme::surface_hover()
                    },
                );
            }
            if active {
                stroke_rounded_rect(
                    pixmap,
                    trect.x,
                    trect.y,
                    trect.w,
                    trect.h,
                    7.5 * ps,
                    1.1 * ps,
                    theme::accent(),
                );
            }
            let disp = text.ellipsize(tab_lbl, trect.w - 14.0 * ps, 12.5 * ps, active);
            text.draw_centered(
                pixmap,
                &disp,
                trect.x + trect.w * 0.5,
                trect.y + trect.h * 0.5 + 4.3 * ps,
                12.5 * ps,
                if active {
                    theme::accent()
                } else {
                    theme::text_muted()
                },
                active,
            );
            self.hit_regions.push((trect, SettingsHit::Tab(*tab_kind)));
        }

        // Viewport bounds + crisp divider lines
        let div_top_y = tray_y + tray_h + 12.0 * ps;
        let footer_h = 60.0 * ps;
        let foot_y = py + ph - footer_h;
        fill_rect(
            pixmap,
            px + pad_x,
            div_top_y,
            tray_w,
            1.0,
            theme::border_subtle(),
        );
        fill_rect(
            pixmap,
            px + pad_x,
            foot_y,
            tray_w,
            1.0,
            theme::border_subtle(),
        );

        let list_x = px + pad_x;
        let list_top = div_top_y + 10.0 * ps;
        let list_w = tray_w;
        let list_h = (foot_y - 10.0 * ps - list_top).max(80.0 * ps);

        // Two-pass layout helper: measure total_h first so eff_w accounts for scrollbar cleanly.
        let total_h = self.measure_tab_height(ps, config);
        self.max_scroll_y = (total_h - list_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        let eff_w = if self.max_scroll_y > 1.0 {
            list_w - 14.0 * ps
        } else {
            list_w
        };

        // Pixel-perfect offscreen viewport clipping: rows can NEVER bleed into tabs or footer!
        let mut model_dropdown_anchor: Option<RectF> = None;
        let cw = list_w.ceil().max(1.0) as u32;
        let ch = list_h.ceil().max(1.0) as u32;
        if let Some(mut content_pm) = Pixmap::new(cw, ch) {
            let sy = -self.scroll_y;
            match self.tab {
                SettingsTab::General => {
                    self.render_general_tab(
                        &mut content_pm,
                        ps,
                        eff_w,
                        list_x,
                        list_top,
                        list_h,
                        sy,
                        text,
                        config,
                    );
                }
                SettingsTab::Shortcuts => {
                    self.render_shortcuts_tab(
                        &mut content_pm,
                        ps,
                        eff_w,
                        list_x,
                        list_top,
                        list_h,
                        sy,
                        text,
                        config,
                    );
                }
                SettingsTab::Wallpapers => {
                    self.render_wallpapers_tab(
                        &mut content_pm,
                        ps,
                        eff_w,
                        list_x,
                        list_top,
                        list_h,
                        sy,
                        text,
                        config,
                    );
                }
                SettingsTab::Assistant => {
                    model_dropdown_anchor = self.render_assistant_tab(
                        &mut content_pm,
                        ps,
                        eff_w,
                        list_x,
                        list_top,
                        list_h,
                        sy,
                        text,
                        config,
                    );
                }
            }
            pixmap.draw_pixmap(
                list_x.round() as i32,
                list_top.round() as i32,
                content_pm.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }

        // Scrollbar inside right gutter
        if self.max_scroll_y > 1.0 {
            let track_w = 5.0 * ps;
            let track_x = list_x + list_w - track_w;
            let thumb_h = ((list_h / total_h.max(1.0)) * list_h).clamp(28.0 * ps, list_h * 0.8);
            let thumb_y = list_top + (self.scroll_y / self.max_scroll_y) * (list_h - thumb_h);
            fill_rounded_rect(
                pixmap,
                track_x,
                list_top,
                track_w,
                list_h,
                track_w * 0.5,
                Color::from_rgba8(255, 255, 255, 18),
            );
            fill_rounded_rect(
                pixmap,
                track_x,
                thumb_y,
                track_w,
                thumb_h,
                track_w * 0.5,
                theme::text_muted(),
            );
        }

        // Footer
        let btn_h = 34.0 * ps;
        let btn_y = foot_y + (footer_h - btn_h) * 0.5;
        let reset_lbl = tr("Сбросить по умолчанию", "Reset to defaults");
        let reset_w = text.measure(reset_lbl, 12.0 * ps, false) + 26.0 * ps;
        let reset_rect = RectF {
            x: px + pad_x,
            y: btn_y,
            w: reset_w,
            h: btn_h,
        };
        let reset_hov = matches!(self.hover, Some(SettingsHit::ResetDefaults));
        fill_rounded_rect(
            pixmap,
            reset_rect.x,
            reset_rect.y,
            reset_rect.w,
            reset_rect.h,
            9.0 * ps,
            if reset_hov {
                theme::surface_hover()
            } else {
                theme::surface()
            },
        );
        stroke_rounded_rect(
            pixmap,
            reset_rect.x,
            reset_rect.y,
            reset_rect.w,
            reset_rect.h,
            9.0 * ps,
            1.0 * ps,
            theme::border(),
        );
        text.draw_centered(
            pixmap,
            reset_lbl,
            reset_rect.x + reset_rect.w * 0.5,
            reset_rect.y + reset_rect.h * 0.5 + 4.1 * ps,
            12.0 * ps,
            theme::text(),
            false,
        );
        self.hit_regions
            .push((reset_rect, SettingsHit::ResetDefaults));

        let done_lbl = tr("Готово", "Done");
        let done_w = (text.measure(done_lbl, 12.5 * ps, true) + 34.0 * ps).max(98.0 * ps);
        let done_rect = RectF {
            x: px + pw - pad_x - done_w,
            y: btn_y,
            w: done_w,
            h: btn_h,
        };
        let done_hov = matches!(self.hover, Some(SettingsHit::Done));
        fill_rounded_rect(
            pixmap,
            done_rect.x,
            done_rect.y,
            done_rect.w,
            done_rect.h,
            9.0 * ps,
            if done_hov {
                theme::accent_alpha(225)
            } else {
                theme::accent()
            },
        );
        text.draw_centered(
            pixmap,
            done_lbl,
            done_rect.x + done_rect.w * 0.5,
            done_rect.y + done_rect.h * 0.5 + 4.3 * ps,
            12.5 * ps,
            theme::accent_fg(),
            true,
        );
        self.hit_regions.push((done_rect, SettingsHit::Done));

        if let Some((msg, is_err)) = &self.status_msg {
            let sx = reset_rect.x + reset_rect.w + 14.0 * ps;
            let smax = (done_rect.x - sx - 14.0 * ps).max(40.0);
            let mdisp = text.ellipsize(msg, smax, 12.0 * ps, false);
            text.draw_centered(
                pixmap,
                &mdisp,
                sx + smax * 0.5,
                btn_y + btn_h * 0.5 + 4.2 * ps,
                12.0 * ps,
                if *is_err {
                    theme::danger()
                } else {
                    theme::accent()
                },
                false,
            );
        }

        if let Some(anchor) = model_dropdown_anchor {
            self.render_model_dropdown_popup(pixmap, ps, py, ph, anchor, text, config);
        }
    }

    fn measure_tab_height(&self, ps: f32, config: &Config) -> f32 {
        let row_h = 46.0 * ps;
        let gap = 7.0 * ps;
        match self.tab {
            SettingsTab::General => {
                // Language + 8 toggles = 9 rows
                let n = 1 + config.toggle_items().len();
                n as f32 * row_h + n.saturating_sub(1) as f32 * gap + 6.0 * ps
            }
            SettingsTab::Shortcuts => {
                let n = config.shortcuts.entries().len();
                26.0 * ps + n as f32 * row_h + n.saturating_sub(1) as f32 * gap + 8.0 * ps
            }
            SettingsTab::Wallpapers => {
                112.0 * ps + 10.0 * ps + 38.0 * ps + 10.0 * ps + row_h + 34.0 * ps
            }
            SettingsTab::Assistant => {
                // OpenCode status card + Model dropdown + 4 toggles + Wake words + 2 button rows
                76.0 * ps
                    + 10.0 * ps
                    + (row_h + gap)
                    + 4.0 * (row_h + gap)
                    + (row_h + 12.0 * ps)
                    + 36.0 * ps
                    + 8.0 * ps
                    + 34.0 * ps
                    + 8.0 * ps
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_general_tab(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        eff_w: f32,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        mut y: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        let row_h = 46.0 * ps;
        let gap = 7.0 * ps;
        let toggles = config.toggle_items();
        let find_toggle = |id: &str| {
            toggles
                .iter()
                .find(|(eid, _, _)| *eid == id)
                .map(|(_, lbl, on)| (*lbl, *on))
        };

        self.draw_language_row(pm, ps, eff_w, list_x, list_top, list_h, y, text, config);
        y += row_h + gap;

        for (idx, id) in [
            "follow_system_theme",
            "floating_mode",
            "window_titlebar",
            "opaque_windows",
            "focus_on_activate",
            "dock_enabled",
            "dock_autohide",
            "show_notifications",
        ]
        .iter()
        .enumerate()
        {
            if let Some((lbl, on)) = find_toggle(id) {
                let r = RectF {
                    x: 0.0,
                    y,
                    w: eff_w,
                    h: row_h,
                };
                let hit = SettingsHit::Toggle((*id).to_string());
                let hov = self.hover.as_ref() == Some(&hit);
                let sel = self.selected_idx == idx + 1;
                draw_toggle_card(pm, ps, r, lbl, on, hov, sel, text);
                push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, r, hit);
                y += row_h + gap;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_language_row(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        eff_w: f32,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        y: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        let row_h = 46.0 * ps;
        let r = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: row_h,
        };
        let is_sel = self.selected_idx == 0;
        fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 11.0 * ps, theme::surface());
        stroke_rounded_rect(
            pm,
            r.x,
            r.y,
            r.w,
            r.h,
            11.0 * ps,
            if is_sel { 1.5 * ps } else { 1.0 * ps },
            if is_sel {
                theme::accent()
            } else {
                theme::border_subtle()
            },
        );
        let norm_lang = match config.language.trim().to_ascii_lowercase().as_str() {
            "ru" | "rus" | "russian" => "ru",
            "en" | "eng" | "english" => "en",
            _ => "auto",
        };
        let langs = [("auto", tr("Авто", "Auto")), ("en", "EN"), ("ru", "RU")];
        let seg_fs = 11.5 * ps;
        let seg_h = 24.0 * ps;
        let seg_pad = 3.0 * ps;
        let seg_ws: Vec<f32> = langs
            .iter()
            .map(|(_, lbl)| (text.measure(lbl, seg_fs, true) + 18.0 * ps).max(42.0 * ps))
            .collect();
        let pill_w = seg_ws.iter().sum::<f32>() + seg_pad * 2.0;
        let pill_h = seg_h + seg_pad * 2.0;
        let pill_x = r.x + r.w - pill_w - 10.0 * ps;
        let pill_y = r.y + (r.h - pill_h) * 0.5;
        let lbl_disp = text.ellipsize(
            tr("Язык интерфейса", "Interface language"),
            (pill_x - r.x - 24.0 * ps).max(60.0),
            13.0 * ps,
            false,
        );
        text.draw(
            pm,
            &lbl_disp,
            r.x + 14.0 * ps,
            r.y + r.h * 0.5 + 4.6 * ps,
            13.0 * ps,
            theme::text(),
            false,
        );
        fill_rounded_rect(
            pm,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            pill_h * 0.5,
            theme::card_bg(),
        );
        stroke_rounded_rect(
            pm,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            pill_h * 0.5,
            1.0 * ps,
            theme::border(),
        );
        let mut sx = pill_x + seg_pad;
        for ((code, lbl), sw_i) in langs.iter().zip(seg_ws.iter()) {
            let srect = RectF {
                x: sx,
                y: pill_y + seg_pad,
                w: *sw_i,
                h: seg_h,
            };
            let active = norm_lang == *code;
            let hov = matches!(&self.hover, Some(SettingsHit::Language(h)) if h == code);
            if active || hov {
                fill_rounded_rect(
                    pm,
                    srect.x,
                    srect.y,
                    srect.w,
                    srect.h,
                    seg_h * 0.5,
                    if active {
                        theme::accent()
                    } else {
                        theme::surface_hover()
                    },
                );
            }
            text.draw_centered(
                pm,
                lbl,
                srect.x + srect.w * 0.5,
                srect.y + srect.h * 0.5 + 3.9 * ps,
                seg_fs,
                if active {
                    theme::accent_fg()
                } else {
                    theme::text()
                },
                active,
            );
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                srect,
                SettingsHit::Language((*code).to_string()),
            );
            sx += *sw_i;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_shortcuts_tab(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        eff_w: f32,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        mut y: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        let row_h = 46.0 * ps;
        let gap = 7.0 * ps;
        text.draw(
            pm,
            tr(
                "Нажмите на строку, чтобы переназначить сочетание (Esc — отмена)",
                "Click a row to rebind its shortcut (Esc to cancel)",
            ),
            2.0 * ps,
            y + 15.0 * ps,
            11.5 * ps,
            theme::text_muted(),
            false,
        );
        y += 26.0 * ps;

        for (i, (id, label, binding)) in config.shortcuts.entries().iter().enumerate() {
            let r = RectF {
                x: 0.0,
                y,
                w: eff_w,
                h: row_h,
            };
            let is_rec = self.recording_id.as_deref() == Some(*id);
            let is_sel = i == self.selected_idx;
            let hit = SettingsHit::ShortcutRow((*id).to_string());
            let is_hov = self.hover.as_ref() == Some(&hit);

            fill_rounded_rect(
                pm,
                r.x,
                r.y,
                r.w,
                r.h,
                11.0 * ps,
                if is_rec {
                    theme::accent_alpha(44)
                } else if is_hov {
                    theme::surface_hover()
                } else {
                    theme::surface()
                },
            );
            stroke_rounded_rect(
                pm,
                r.x,
                r.y,
                r.w,
                r.h,
                11.0 * ps,
                if is_rec || is_sel { 1.5 * ps } else { 1.0 * ps },
                if is_rec || is_sel {
                    theme::accent()
                } else {
                    theme::border_subtle()
                },
            );

            let key_label = if is_rec {
                tr("Нажмите клавиши…", "Press keys…").to_string()
            } else {
                (*binding).to_string()
            };
            let key_fs = 11.5 * ps;
            let pill_w =
                (text.measure(&key_label, key_fs, true) + 24.0 * ps).clamp(98.0 * ps, eff_w * 0.48);
            let pill_h = 28.0 * ps;
            let pill_x = r.x + r.w - pill_w - 10.0 * ps;
            let pill_y = r.y + (r.h - pill_h) * 0.5;
            let lbl_disp = text.ellipsize(
                label,
                (pill_x - r.x - 24.0 * ps).max(60.0),
                13.0 * ps,
                false,
            );
            text.draw(
                pm,
                &lbl_disp,
                r.x + 14.0 * ps,
                r.y + r.h * 0.5 + 4.6 * ps,
                13.0 * ps,
                theme::text(),
                false,
            );
            fill_rounded_rect(
                pm,
                pill_x,
                pill_y,
                pill_w,
                pill_h,
                8.0 * ps,
                if is_rec {
                    theme::accent()
                } else {
                    theme::card_bg()
                },
            );
            stroke_rounded_rect(
                pm,
                pill_x,
                pill_y,
                pill_w,
                pill_h,
                8.0 * ps,
                1.0 * ps,
                if is_rec {
                    theme::accent()
                } else {
                    theme::border()
                },
            );
            let key_disp = text.ellipsize(&key_label, pill_w - 14.0 * ps, key_fs, true);
            text.draw_centered(
                pm,
                &key_disp,
                pill_x + pill_w * 0.5,
                pill_y + pill_h * 0.5 + 4.0 * ps,
                key_fs,
                if is_rec {
                    theme::accent_fg()
                } else {
                    theme::text()
                },
                true,
            );
            push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, r, hit);
            y += row_h + gap;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_wallpapers_tab(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        eff_w: f32,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        mut y: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        let row_h = 46.0 * ps;

        // Status card showing live values read straight from Steam WE config.json
        let card_h = 112.0 * ps;
        let card = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: card_h,
        };
        fill_rounded_rect(
            pm,
            card.x,
            card.y,
            card.w,
            card.h,
            12.0 * ps,
            theme::surface(),
        );
        stroke_rounded_rect(
            pm,
            card.x,
            card.y,
            card.w,
            card.h,
            12.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );

        let dot_col = if self.wpe_steam_ui_available {
            Color::from_rgba8(64, 212, 134, 255)
        } else {
            theme::text_muted()
        };
        draw_circle(
            pm,
            card.x + 18.0 * ps,
            card.y + 20.0 * ps,
            4.5 * ps,
            dot_col,
        );
        let st_title = if self.wpe_steam_ui_available {
            tr(
                "Steam Wallpaper Engine найден",
                "Steam Wallpaper Engine detected",
            )
        } else {
            tr(
                "Steam Wallpaper Engine не установлен",
                "Steam Wallpaper Engine not found",
            )
        };
        text.draw(
            pm,
            st_title,
            card.x + 30.0 * ps,
            card.y + 24.5 * ps,
            13.0 * ps,
            theme::text(),
            true,
        );

        let cli_badge = if self.wpe_engine_cli_available {
            tr("linux-wallpaperengine: OK", "linux-wallpaperengine: OK")
        } else {
            tr(
                "linux-wallpaperengine не установлен",
                "linux-wallpaperengine missing",
            )
        };
        let bw = text.measure(cli_badge, 10.5 * ps, false) + 14.0 * ps;
        fill_rounded_rect(
            pm,
            card.x + card.w - bw - 12.0 * ps,
            card.y + 10.0 * ps,
            bw,
            20.0 * ps,
            10.0 * ps,
            theme::card_bg(),
        );
        text.draw_centered(
            pm,
            cli_badge,
            card.x + card.w - bw * 0.5 - 12.0 * ps,
            card.y + 23.5 * ps,
            10.5 * ps,
            theme::text_muted(),
            false,
        );

        let we = self.wpe_steam_state.as_ref();
        let active_bg = we
            .and_then(|s| s.selected_bg.as_deref())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (config.wallpaper_engine.enabled && !config.wallpaper_engine.bg.is_empty())
                    .then_some(config.wallpaper_engine.bg.as_str())
            })
            .unwrap_or("—");
        let fps = we
            .and_then(|s| s.fps)
            .unwrap_or(config.wallpaper_engine.fps);
        let scaling = we
            .and_then(|s| s.scaling.as_deref())
            .unwrap_or(&config.wallpaper_engine.scaling);
        let silent = we
            .and_then(|s| s.silent)
            .unwrap_or(config.wallpaper_engine.silent);
        let volume = we
            .and_then(|s| s.volume)
            .unwrap_or(config.wallpaper_engine.volume);
        let pause_fs = we
            .and_then(|s| s.pause_on_fullscreen)
            .unwrap_or(config.wallpaper_engine.pause_on_fullscreen);
        let mon_cnt = we
            .map(|s| s.monitors.len())
            .filter(|n| *n > 0)
            .unwrap_or(config.wallpaper_engine.monitors.len());

        let audio_val = if silent || volume == 0 {
            tr("Без звука", "Muted").to_string()
        } else {
            format!("{volume}%")
        };
        let pause_val = if pause_fs {
            tr("Пауза", "Pause")
        } else {
            tr("Не останавливать", "Keep running")
        };
        let cells = [
            (
                tr("Активные обои", "Active wallpaper"),
                active_bg.to_string(),
            ),
            (
                tr("FPS / Масштаб", "FPS / Scaling"),
                format!("{fps} FPS · {scaling}"),
            ),
            (tr("Звук", "Audio"), audio_val),
            (
                tr("Полноэкранный / Мониторов", "Fullscreen / Monitors"),
                if mon_cnt > 0 {
                    format!("{pause_val} · {mon_cnt}")
                } else {
                    pause_val.to_string()
                },
            ),
        ];
        let col_w = (card.w - 28.0 * ps) / 2.0;
        let cell_h = 30.0 * ps;
        for (i, (k, v)) in cells.iter().enumerate() {
            let cx = card.x + 14.0 * ps + (i % 2) as f32 * col_w;
            let cy = card.y + 42.0 * ps + (i / 2) as f32 * (cell_h + 4.0 * ps);
            text.draw(
                pm,
                k,
                cx,
                cy + 11.0 * ps,
                10.5 * ps,
                theme::text_muted(),
                false,
            );
            let vdisp = text.ellipsize(v, col_w - 14.0 * ps, 12.0 * ps, true);
            text.draw(
                pm,
                &vdisp,
                cx,
                cy + 25.5 * ps,
                12.0 * ps,
                theme::text(),
                true,
            );
        }
        y += card_h + 10.0 * ps;

        // 3 equal action buttons
        let btn_h = 38.0 * ps;
        let bgap = 8.0 * ps;
        let bw3 = (eff_w - bgap * 2.0) / 3.0;
        let btns = [
            (
                tr("Открыть Wallpaper Engine", "Open Wallpaper Engine"),
                SettingsHit::WpeLaunchSteamUi,
                true,
                false,
            ),
            (
                tr("Синхронизировать", "Sync now"),
                SettingsHit::WpeSyncNow,
                false,
                false,
            ),
            (
                tr("Остановить фон", "Stop background"),
                SettingsHit::WpeStop,
                false,
                true,
            ),
        ];
        for (i, (lbl, hit, is_accent, danger_hov)) in btns.into_iter().enumerate() {
            let br = RectF {
                x: i as f32 * (bw3 + bgap),
                y,
                w: bw3,
                h: btn_h,
            };
            let hov = self.hover.as_ref() == Some(&hit);
            draw_action_button(pm, ps, br, lbl, is_accent, danger_hov, hov, text);
            push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, br, hit);
        }
        y += btn_h + 12.0 * ps;

        // Toggle: Auto-sync with Wallpaper Engine config.json
        let r_sync = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: row_h,
        };
        let hov_sync = matches!(self.hover, Some(SettingsHit::WpeToggleSteamSync));
        draw_toggle_card(
            pm,
            ps,
            r_sync,
            tr(
                "Автосинхронизация с настройками Wallpaper Engine",
                "Auto-sync with Wallpaper Engine settings",
            ),
            config.wallpaper_engine.sync_steam_ui,
            hov_sync,
            false,
            text,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            r_sync,
            SettingsHit::WpeToggleSteamSync,
        );
        y += row_h + 12.0 * ps;

        let note = if self.wpe_engine_cli_available {
            tr(
                "Рендеринг через linux-wallpaperengine. Обои, FPS, громкость, масштаб и сцены настраиваются в Steam Wallpaper Engine.",
                "Rendered via linux-wallpaperengine. Wallpapers, FPS, audio, scaling, and scene properties are read from Steam Wallpaper Engine.",
            )
        } else {
            tr(
                "Установите linux-wallpaperengine командой: strawhat wallpaper install-engine",
                "Install linux-wallpaperengine via: strawhat wallpaper install-engine",
            )
        };
        let ndisp = text.ellipsize(note, eff_w - 8.0 * ps, 11.2 * ps, false);
        text.draw(
            pm,
            &ndisp,
            4.0 * ps,
            y + 14.0 * ps,
            11.2 * ps,
            theme::text_muted(),
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_assistant_tab(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        eff_w: f32,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        mut y: f32,
        text: &mut TextRenderer,
        config: &Config,
    ) -> Option<RectF> {
        let mut dropdown_anchor = None;
        let row_h = 46.0 * ps;
        let gap = 7.0 * ps;

        // OpenCode backend status card
        let card_h = 76.0 * ps;
        let card = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: card_h,
        };
        fill_rounded_rect(
            pm,
            card.x,
            card.y,
            card.w,
            card.h,
            12.0 * ps,
            theme::surface(),
        );
        stroke_rounded_rect(
            pm,
            card.x,
            card.y,
            card.w,
            card.h,
            12.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );

        let oc_ok = self.opencode_version.is_some();
        let dot_col = if oc_ok {
            Color::from_rgba8(64, 212, 134, 255)
        } else {
            theme::danger()
        };
        draw_circle(
            pm,
            card.x + 18.0 * ps,
            card.y + 22.0 * ps,
            4.5 * ps,
            dot_col,
        );
        let oc_title = match &self.opencode_version {
            Some(ver) => {
                let clean = ver
                    .strip_prefix("opencode ")
                    .or_else(|| ver.strip_prefix("OpenCode "))
                    .unwrap_or(ver);
                format!("OpenCode {clean}")
            }
            None => tr("OpenCode не установлен", "OpenCode not installed").to_string(),
        };
        text.draw(
            pm,
            &oc_title,
            card.x + 30.0 * ps,
            card.y + 26.5 * ps,
            13.0 * ps,
            theme::text(),
            true,
        );
        let sid = crate::ai::opencode::load_session_id().unwrap_or_else(|| "—".to_string());
        let badge = format!(
            "MCP: strawhat · session: {}",
            sid.chars().take(18).collect::<String>()
        );
        let bw = text.measure(&badge, 10.0 * ps, false) + 14.0 * ps;
        fill_rounded_rect(
            pm,
            card.x + card.w - bw - 12.0 * ps,
            card.y + 12.0 * ps,
            bw,
            20.0 * ps,
            10.0 * ps,
            theme::card_bg(),
        );
        text.draw_centered(
            pm,
            &badge,
            card.x + card.w - bw * 0.5 - 12.0 * ps,
            card.y + 25.5 * ps,
            10.0 * ps,
            theme::text_muted(),
            false,
        );
        let sub = if oc_ok {
            tr(
                "Все модели, ключи, авторизация и история хранятся в OpenCode (единая скрытая сессия).",
                "Models, keys, auth, and conversation history are managed by OpenCode (single hidden session).",
            )
        } else {
            tr(
                "Установите OpenCode: sudo pacman -S opencode (или https://opencode.ai)",
                "Install OpenCode: sudo pacman -S opencode (or https://opencode.ai)",
            )
        };
        let sub_disp = text.ellipsize(sub, card.w - 28.0 * ps, 11.0 * ps, false);
        text.draw(
            pm,
            &sub_disp,
            card.x + 14.0 * ps,
            card.y + 56.0 * ps,
            11.0 * ps,
            theme::text_muted(),
            false,
        );
        y += card_h + 10.0 * ps;

        // OpenCode model droplist (auto-fetched from `opencode models`)
        let r_model = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: row_h,
        };
        let sel_label =
            if let Some(m) = crate::ai::opencode::valid_opencode_model_arg(&config.ai.model) {
                m.to_string()
            } else if self.opencode_models_loading && self.opencode_models.is_empty() {
                tr("Загрузка моделей…", "Loading models…").to_string()
            } else {
                tr("По умолчанию (OpenCode)", "Default (OpenCode)").to_string()
            };
        let m_hov = matches!(self.hover, Some(SettingsHit::AiModelDropdown));
        let m_trig = draw_dropdown_row(
            pm,
            ps,
            r_model,
            tr("Модель OpenCode", "OpenCode model"),
            &sel_label,
            self.model_dropdown_open,
            m_hov,
            text,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            m_trig,
            SettingsHit::AiModelDropdown,
        );
        if self.model_dropdown_open {
            dropdown_anchor = Some(RectF {
                x: list_x + m_trig.x,
                y: list_top + m_trig.y,
                w: m_trig.w,
                h: m_trig.h,
            });
        }
        y += row_h + gap;

        for (id, lbl, on) in [
            (
                "computer_use_enabled",
                tr(
                    "Управление мышью и клавиатурой (MCP strawhat)",
                    "Virtual mouse & keyboard (MCP strawhat)",
                ),
                config.ai.computer_use_enabled,
            ),
            (
                "restore_cursor",
                tr(
                    "Возвращать мой курсор после действий ИИ",
                    "Restore my cursor after AI actions",
                ),
                config.ai.restore_cursor,
            ),
            (
                "voice_enabled",
                tr(
                    "Голосовой режим (GigaAM v4 + GigaAM-VAD)",
                    "Voice listening (GigaAM v4 + GigaAM-VAD)",
                ),
                config.ai.voice_enabled,
            ),
            (
                "wake_word_enabled",
                tr(
                    "Активация по ключевому слову (openWakeWord)",
                    "Wake word activation (openWakeWord)",
                ),
                config.ai.wake_word_enabled,
            ),
        ] {
            let r = RectF {
                x: 0.0,
                y,
                w: eff_w,
                h: row_h,
            };
            let hit = SettingsHit::AiToggle(id.to_string());
            let hov = self.hover.as_ref() == Some(&hit);
            draw_toggle_card(pm, ps, r, lbl, on, hov, false, text);
            push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, r, hit);
            y += row_h + gap;
        }
        let wake_joined = config.ai.wake_words.join(", ");
        let wake_val = if self.wake_field_focused {
            self.wake_words_draft.as_str()
        } else {
            wake_joined.as_str()
        };
        let r_wake = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: row_h,
        };
        let wake_hov = matches!(self.hover, Some(SettingsHit::AiWakeWordsField));
        let wake_in = draw_text_field_row(
            pm,
            ps,
            r_wake,
            tr("Wake words", "Wake words"),
            wake_val,
            "hey_jarvis, alexa, hey_mycroft, /path/model.onnx",
            self.wake_field_focused,
            wake_hov,
            self.wake_field_all_selected && self.wake_field_focused,
            self.caret_visible,
            text,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            wake_in,
            SettingsHit::AiWakeWordsField,
        );
        y += row_h + 12.0 * ps;

        // Row 1: Open AI / Open OpenCode TUI / Reset conversation
        let btn_h = 36.0 * ps;
        let bgap = 8.0 * ps;
        let bw3 = (eff_w - bgap * 2.0) / 3.0;
        for (i, (lbl, hit, accent)) in [
            (
                tr("Открыть строку ИИ", "Open AI Bar"),
                SettingsHit::AiOpenPrompt,
                true,
            ),
            (
                tr("Открыть OpenCode", "Open OpenCode"),
                SettingsHit::AiOpenOpenCode,
                false,
            ),
            (
                tr("Новый диалог", "New conversation"),
                SettingsHit::AiResetChat,
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let br = RectF {
                x: i as f32 * (bw3 + bgap),
                y,
                w: bw3,
                h: btn_h,
            };
            let hov = self.hover.as_ref() == Some(&hit);
            draw_action_button(pm, ps, br, lbl, accent, false, hov, text);
            push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, br, hit);
        }
        y += btn_h + 8.0 * ps;

        // Row 2: Voice stack + Clear overlay
        let bw2 = (eff_w - bgap) / 2.0;
        let giga_lbl = if crate::ai::voice::is_gigaam_installed()
            && crate::ai::voice::is_gigaam_vad_installed()
        {
            tr("GigaAM v4 + VAD готовы", "GigaAM v4 + VAD Ready")
        } else {
            tr("Установить GigaAM v4 + VAD", "Install GigaAM v4 + VAD")
        };
        for (i, (lbl, hit)) in [
            (giga_lbl, SettingsHit::AiInstallGigaAm),
            (
                tr("Очистить экран", "Clear Screen"),
                SettingsHit::AiClearScreen,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let br = RectF {
                x: i as f32 * (bw2 + bgap),
                y,
                w: bw2,
                h: 34.0 * ps,
            };
            let hov = self.hover.as_ref() == Some(&hit);
            draw_action_button(pm, ps, br, lbl, false, false, hov, text);
            push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, br, hit);
        }
        dropdown_anchor
    }

    #[allow(clippy::too_many_arguments)]
    fn render_model_dropdown_popup(
        &mut self,
        pixmap: &mut Pixmap,
        ps: f32,
        panel_y: f32,
        panel_h: f32,
        anchor: RectF,
        text: &mut TextRenderer,
        config: &Config,
    ) {
        let active_valid = crate::ai::opencode::valid_opencode_model_arg(&config.ai.model);
        let mut items: Vec<(String, String, bool)> = vec![(
            String::new(),
            tr("По умолчанию (OpenCode)", "Default (OpenCode)").to_string(),
            active_valid.is_none(),
        )];
        for m in &self.opencode_models {
            items.push((m.clone(), m.clone(), active_valid == Some(m.as_str())));
        }
        if let Some(cur) = active_valid {
            if !self.opencode_models.iter().any(|m| m == cur) {
                items.push((cur.to_string(), cur.to_string(), true));
            }
        }

        let item_h = 30.0 * ps;
        let pad = 5.0 * ps;
        let notice_h = if self.opencode_models.is_empty()
            && (self.opencode_models_loading || self.opencode_models_err.is_some())
        {
            26.0 * ps
        } else {
            0.0
        };
        let total_content_h = items.len() as f32 * item_h + notice_h;
        let popup_h = (total_content_h + pad * 2.0).min(240.0 * ps);
        let popup_w = anchor.w.max(300.0 * ps);
        let popup_x = (anchor.x + anchor.w - popup_w).max(16.0);
        let below_space = (panel_y + panel_h - 14.0 * ps) - (anchor.y + anchor.h + 4.0 * ps);
        let popup_y = if below_space >= popup_h || anchor.y - panel_y < popup_h {
            anchor.y + anchor.h + 4.0 * ps
        } else {
            anchor.y - popup_h - 4.0 * ps
        };
        self.model_dropdown_rect = Some(RectF {
            x: popup_x,
            y: popup_y,
            w: popup_w,
            h: popup_h,
        });

        draw_shadow_rounded_rect(pixmap, popup_x, popup_y, popup_w, popup_h, 11.0 * ps, 4);
        fill_rounded_rect(
            pixmap,
            popup_x,
            popup_y,
            popup_w,
            popup_h,
            11.0 * ps,
            theme::dock_bg(),
        );
        stroke_rounded_rect(
            pixmap,
            popup_x,
            popup_y,
            popup_w,
            popup_h,
            11.0 * ps,
            1.2 * ps,
            theme::border(),
        );

        let view_h = (popup_h - pad * 2.0).max(item_h);
        self.model_dropdown_max_scroll_y = (total_content_h - view_h).max(0.0);
        self.model_dropdown_scroll_y = self
            .model_dropdown_scroll_y
            .clamp(0.0, self.model_dropdown_max_scroll_y);
        let has_sb = self.model_dropdown_max_scroll_y > 1.0;
        let inner_w = (popup_w - pad * 2.0 - if has_sb { 8.0 * ps } else { 0.0 }).max(40.0);

        if let Some(mut ppm) = Pixmap::new(
            (popup_w - pad * 2.0).ceil().max(1.0) as u32,
            view_h.ceil().max(1.0) as u32,
        ) {
            let mut iy = -self.model_dropdown_scroll_y;
            for (id, lbl, active) in items {
                let ir = RectF {
                    x: 0.0,
                    y: iy,
                    w: inner_w,
                    h: item_h,
                };
                if iy + item_h >= 0.0 && iy <= view_h {
                    let hit = SettingsHit::AiSelectModel(id);
                    let hov = self.hover.as_ref() == Some(&hit);
                    if hov || active {
                        fill_rounded_rect(
                            &mut ppm,
                            ir.x,
                            ir.y,
                            ir.w,
                            ir.h,
                            7.0 * ps,
                            if hov {
                                theme::accent_soft()
                            } else {
                                theme::surface()
                            },
                        );
                    }
                    let disp = text.ellipsize(&lbl, ir.w - 34.0 * ps, 11.6 * ps, active);
                    text.draw(
                        &mut ppm,
                        &disp,
                        ir.x + 12.0 * ps,
                        ir.y + ir.h * 0.5 + 3.9 * ps,
                        11.6 * ps,
                        if active {
                            theme::accent()
                        } else {
                            theme::text()
                        },
                        active,
                    );
                    if active {
                        draw_check(
                            &mut ppm,
                            ir.x + ir.w - 16.0 * ps,
                            ir.y + ir.h * 0.5,
                            4.5 * ps,
                            theme::accent(),
                        );
                    }
                    push_clipped_hit(
                        &mut self.hit_regions,
                        popup_x + pad,
                        popup_y + pad,
                        view_h,
                        ir,
                        hit,
                    );
                }
                iy += item_h;
            }
            if notice_h > 0.0 && iy + notice_h >= 0.0 && iy <= view_h {
                let msg = if self.opencode_models_loading {
                    tr(
                        "Загрузка моделей из OpenCode…",
                        "Fetching models from OpenCode…",
                    )
                    .to_string()
                } else {
                    self.opencode_models_err.clone().unwrap_or_default()
                };
                let is_err = !self.opencode_models_loading && self.opencode_models_err.is_some();
                let mdisp = text.ellipsize(&msg, inner_w - 20.0 * ps, 10.6 * ps, false);
                text.draw(
                    &mut ppm,
                    &mdisp,
                    12.0 * ps,
                    iy + notice_h * 0.5 + 3.5 * ps,
                    10.6 * ps,
                    if is_err {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    },
                    false,
                );
            }
            pixmap.draw_pixmap(
                (popup_x + pad).round() as i32,
                (popup_y + pad).round() as i32,
                ppm.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }

        if has_sb {
            let track_w = 4.0 * ps;
            let track_x = popup_x + popup_w - pad - track_w;
            let thumb_h =
                ((view_h / total_content_h.max(1.0)) * view_h).clamp(22.0 * ps, view_h * 0.8);
            let thumb_y = popup_y
                + pad
                + (self.model_dropdown_scroll_y / self.model_dropdown_max_scroll_y)
                    * (view_h - thumb_h);
            fill_rounded_rect(
                pixmap,
                track_x,
                popup_y + pad,
                track_w,
                view_h,
                track_w * 0.5,
                Color::from_rgba8(255, 255, 255, 18),
            );
            fill_rounded_rect(
                pixmap,
                track_x,
                thumb_y,
                track_w,
                thumb_h,
                track_w * 0.5,
                theme::text_muted(),
            );
        }
    }
}

fn push_clipped_hit(
    hits: &mut Vec<(RectF, SettingsHit)>,
    list_x: f32,
    list_top: f32,
    list_h: f32,
    local: RectF,
    hit: SettingsHit,
) {
    let sy0 = (list_top + local.y).max(list_top);
    let sy1 = (list_top + local.y + local.h).min(list_top + list_h);
    if sy1 - sy0 > 1.0 {
        hits.push((
            RectF {
                x: list_x + local.x,
                y: sy0,
                w: local.w,
                h: sy1 - sy0,
            },
            hit,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_card(
    pm: &mut Pixmap,
    ps: f32,
    r: RectF,
    label: &str,
    enabled: bool,
    hovered: bool,
    selected: bool,
    text: &mut TextRenderer,
) {
    fill_rounded_rect(
        pm,
        r.x,
        r.y,
        r.w,
        r.h,
        11.0 * ps,
        if hovered {
            theme::surface_hover()
        } else {
            theme::surface()
        },
    );
    stroke_rounded_rect(
        pm,
        r.x,
        r.y,
        r.w,
        r.h,
        11.0 * ps,
        if selected { 1.5 * ps } else { 1.0 * ps },
        if selected {
            theme::accent()
        } else {
            theme::border_subtle()
        },
    );
    let sw_w = 42.0 * ps;
    let sw_h = 24.0 * ps;
    let sw_x = r.x + r.w - sw_w - 12.0 * ps;
    let sw_y = r.y + (r.h - sw_h) * 0.5;
    let lbl_disp = text.ellipsize(label, (sw_x - r.x - 24.0 * ps).max(60.0), 13.0 * ps, false);
    text.draw(
        pm,
        &lbl_disp,
        r.x + 14.0 * ps,
        r.y + r.h * 0.5 + 4.6 * ps,
        13.0 * ps,
        theme::text(),
        false,
    );
    fill_rounded_rect(
        pm,
        sw_x,
        sw_y,
        sw_w,
        sw_h,
        sw_h * 0.5,
        if enabled {
            theme::accent()
        } else {
            theme::card_bg()
        },
    );
    if !enabled {
        stroke_rounded_rect(
            pm,
            sw_x,
            sw_y,
            sw_w,
            sw_h,
            sw_h * 0.5,
            1.1 * ps,
            theme::border(),
        );
    }
    let kx = if enabled {
        sw_x + sw_w - sw_h * 0.5
    } else {
        sw_x + sw_h * 0.5
    };
    draw_circle(
        pm,
        kx,
        sw_y + sw_h * 0.5,
        8.5 * ps,
        if enabled {
            theme::accent_fg()
        } else {
            theme::text_muted()
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_action_button(
    pm: &mut Pixmap,
    ps: f32,
    r: RectF,
    label: &str,
    accent: bool,
    danger_hov: bool,
    hov: bool,
    text: &mut TextRenderer,
) {
    let bg = if danger_hov && hov {
        theme::danger()
    } else if accent {
        if hov {
            theme::accent_alpha(225)
        } else {
            theme::accent()
        }
    } else if hov {
        theme::surface_hover()
    } else {
        theme::surface()
    };
    fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 9.0 * ps, bg);
    if !accent || (danger_hov && hov) {
        stroke_rounded_rect(
            pm,
            r.x,
            r.y,
            r.w,
            r.h,
            9.0 * ps,
            1.0 * ps,
            if danger_hov && hov {
                theme::danger()
            } else {
                theme::border()
            },
        );
    }
    let fg = if danger_hov && hov {
        theme::danger_fg()
    } else if accent {
        theme::accent_fg()
    } else {
        theme::text()
    };
    let disp = text.ellipsize(label, r.w - 16.0 * ps, 11.8 * ps, accent);
    text.draw_centered(
        pm,
        &disp,
        r.x + r.w * 0.5,
        r.y + r.h * 0.5 + 4.0 * ps,
        11.8 * ps,
        fg,
        accent,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_dropdown_row(
    pm: &mut Pixmap,
    ps: f32,
    r: RectF,
    label: &str,
    selected_text: &str,
    open: bool,
    hovered: bool,
    text: &mut TextRenderer,
) -> RectF {
    fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 11.0 * ps, theme::surface());
    stroke_rounded_rect(
        pm,
        r.x,
        r.y,
        r.w,
        r.h,
        11.0 * ps,
        1.0 * ps,
        theme::border_subtle(),
    );
    let trig_w = (r.w * 0.56).clamp(220.0 * ps, 390.0 * ps);
    let trig_h = 30.0 * ps;
    let trig = RectF {
        x: r.x + r.w - trig_w - 8.0 * ps,
        y: r.y + (r.h - trig_h) * 0.5,
        w: trig_w,
        h: trig_h,
    };
    let ldisp = text.ellipsize(
        label,
        (trig.x - r.x - 22.0 * ps).max(60.0),
        13.0 * ps,
        false,
    );
    text.draw(
        pm,
        &ldisp,
        r.x + 14.0 * ps,
        r.y + r.h * 0.5 + 4.6 * ps,
        13.0 * ps,
        theme::text(),
        false,
    );
    fill_rounded_rect(
        pm,
        trig.x,
        trig.y,
        trig.w,
        trig.h,
        8.0 * ps,
        if hovered || open {
            theme::surface_hover()
        } else {
            theme::card_bg()
        },
    );
    stroke_rounded_rect(
        pm,
        trig.x,
        trig.y,
        trig.w,
        trig.h,
        8.0 * ps,
        if open { 1.5 * ps } else { 1.0 * ps },
        if open {
            theme::accent()
        } else {
            theme::border()
        },
    );
    let vdisp = text.ellipsize(selected_text, trig.w - 34.0 * ps, 11.8 * ps, false);
    text.draw(
        pm,
        &vdisp,
        trig.x + 12.0 * ps,
        trig.y + trig.h * 0.5 + 4.0 * ps,
        11.8 * ps,
        theme::text(),
        false,
    );
    draw_chevron(
        pm,
        trig.x + trig.w - 15.0 * ps,
        trig.y + trig.h * 0.5,
        4.0 * ps,
        open,
        if open {
            theme::accent()
        } else {
            theme::text_muted()
        },
    );
    trig
}

fn draw_chevron(pm: &mut Pixmap, cx: f32, cy: f32, size: f32, up: bool, color: Color) {
    let mut pb = PathBuilder::new();
    let dy = if up { -size * 0.55 } else { size * 0.55 };
    pb.move_to(cx - size, cy - dy);
    pb.line_to(cx, cy + dy);
    pb.line_to(cx + size, cy - dy);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (size * 0.42).max(1.4),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_check(pm: &mut Pixmap, cx: f32, cy: f32, size: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - size, cy);
    pb.line_to(cx - size * 0.2, cy + size * 0.72);
    pb.line_to(cx + size, cy - size * 0.65);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (size * 0.36).max(1.5),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_field_row(
    pm: &mut Pixmap,
    ps: f32,
    r: RectF,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    hovered: bool,
    all_selected: bool,
    caret_visible: bool,
    text: &mut TextRenderer,
) -> RectF {
    fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 11.0 * ps, theme::surface());
    stroke_rounded_rect(
        pm,
        r.x,
        r.y,
        r.w,
        r.h,
        11.0 * ps,
        1.0 * ps,
        theme::border_subtle(),
    );
    let box_w = (r.w * 0.56).clamp(220.0 * ps, 390.0 * ps);
    let box_h = 30.0 * ps;
    let bx = r.x + r.w - box_w - 8.0 * ps;
    let by = r.y + (r.h - box_h) * 0.5;
    let box_r = RectF {
        x: bx,
        y: by,
        w: box_w,
        h: box_h,
    };

    let ldisp = text.ellipsize(label, (bx - r.x - 22.0 * ps).max(60.0), 13.0 * ps, false);
    text.draw(
        pm,
        &ldisp,
        r.x + 14.0 * ps,
        r.y + r.h * 0.5 + 4.6 * ps,
        13.0 * ps,
        theme::text(),
        false,
    );

    fill_rounded_rect(pm, bx, by, box_w, box_h, 8.0 * ps, theme::card_bg());
    stroke_rounded_rect(
        pm,
        bx,
        by,
        box_w,
        box_h,
        8.0 * ps,
        if focused { 1.5 * ps } else { 1.0 * ps },
        if focused {
            theme::accent()
        } else if hovered {
            theme::text_muted()
        } else {
            theme::border()
        },
    );

    let inner_pad = 10.0 * ps;
    let text_max = (box_w - inner_pad * 2.0 - 4.0 * ps).max(40.0);
    let showing_val = !value.is_empty();
    let raw = if showing_val { value } else { placeholder };
    let disp = tail_fit(text, raw, text_max, 11.8 * ps, focused && showing_val);
    let tw = text.measure(&disp, 11.8 * ps, false);
    if all_selected && showing_val {
        fill_rounded_rect(
            pm,
            bx + inner_pad - 2.0 * ps,
            by + 6.0 * ps,
            (tw + 4.0 * ps).min(text_max + 4.0 * ps),
            box_h - 12.0 * ps,
            4.0 * ps,
            theme::accent_alpha(90),
        );
    }
    text.draw(
        pm,
        &disp,
        bx + inner_pad,
        by + box_h * 0.5 + 4.0 * ps,
        11.8 * ps,
        if showing_val {
            theme::text()
        } else {
            theme::text_muted()
        },
        false,
    );
    if focused && caret_visible {
        let cx = bx + inner_pad + if showing_val { tw } else { 0.0 } + 1.0 * ps;
        fill_rect(
            pm,
            cx,
            by + 7.0 * ps,
            1.6 * ps,
            box_h - 14.0 * ps,
            theme::accent(),
        );
    }
    box_r
}

fn tail_fit(text: &mut TextRenderer, s: &str, max_w: f32, size: f32, prefer_tail: bool) -> String {
    if !prefer_tail || text.measure(s, size, false) <= max_w {
        return text.ellipsize(s, max_w, size, false);
    }
    let chars: Vec<char> = s.chars().collect();
    for start in 0..chars.len() {
        let cand: String = std::iter::once('…')
            .chain(chars[start..].iter().copied())
            .collect();
        if text.measure(&cand, size, false) <= max_w {
            return cand;
        }
    }
    "…".to_string()
}

fn draw_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_renders_all_tabs_with_opencode_backend() {
        let mut st = SettingsState::new();
        st.anim_progress = 1.0;
        st.opencode_checked = true;
        st.opencode_version = Some("v2.6.7".to_string());
        let mut cfg = Config::default();
        cfg.ai.model = "opencode/deepseek-v4.1-flash-free".to_string();
        let mut pm = Pixmap::new(1280, 800).unwrap();
        let mut text = TextRenderer::new();

        // General tab
        st.render(&mut pm, 1.0, &mut text, &cfg);
        assert!(st.panel_rect.is_some());
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::Tab(SettingsTab::Wallpapers))));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::Language(code) if code == "en")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::Toggle(id) if id == "floating_mode")));

        // Shortcuts tab
        st.set_tab(SettingsTab::Shortcuts);
        st.render(&mut pm, 1.0, &mut text, &cfg);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::ShortcutRow(id) if id == "switcher_next")));
        st.start_recording("switcher_next".to_string());
        assert!(st.is_recording());
        assert!(st.cancel_recording());

        // Wallpapers tab (compatibility layer)
        st.wpe_loaded = true;
        st.set_tab(SettingsTab::Wallpapers);
        st.render(&mut pm, 1.0, &mut text, &cfg);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeLaunchSteamUi)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSyncNow)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeToggleSteamSync)));

        // AI tab (OpenCode backend + model droplist)
        st.opencode_models = vec![
            "opencode/big-pickle".to_string(),
            "opencode/deepseek-v4.1-flash-free".to_string(),
        ];
        st.set_tab(SettingsTab::Assistant);
        st.render(&mut pm, 1.0, &mut text, &cfg);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::AiModelDropdown)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::AiWakeWordsField)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::AiOpenOpenCode)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::AiResetChat)));

        st.model_dropdown_open = true;
        st.render(&mut pm, 1.0, &mut text, &cfg);
        assert!(st.model_dropdown_rect.is_some());
        assert!(st.hit_regions.iter().any(
            |(_, h)| matches!(h, SettingsHit::AiSelectModel(m) if m == "opencode/big-pickle")
        ));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::AiSelectModel(m) if m.is_empty())));
    }
}
