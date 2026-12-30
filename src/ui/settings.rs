use crate::config::{Config, WpePlaybackAction};
use crate::i18n::tr;
use crate::ui::draw::{
    draw_check_icon, draw_close_icon, draw_gear_icon, draw_pixmap_cover_rounded_fast,
    draw_search_icon, draw_shadow_rounded_rect, fill_rect, fill_rect_replace, fill_rounded_rect,
    stroke_rounded_rect, theme, TextRenderer,
};
use crate::ui::overview::{ease_out_quart, RectF};
use crate::wallpaper_engine::{self, WpeItem, WpeItemSource, WpeProperty, WpePropertyKind};
use std::collections::{HashMap, HashSet};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

const COLOR_PRESETS: &[(u8, u8, u8)] = &[
    (16, 19, 24),
    (255, 255, 255),
    (74, 144, 226),
    (80, 210, 145),
    (160, 108, 245),
    (255, 165, 62),
    (235, 87, 102),
    (0, 212, 232),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Shortcuts,
    Wallpapers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpeSubView {
    Gallery,
    Properties,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpeTypeFilter {
    All,
    Scene,
    Video,
    Web,
}

#[derive(Debug, Clone)]
pub enum WpeSliderDrag {
    Volume {
        rect: RectF,
    },
    Prop {
        key: String,
        rect: RectF,
        min: f64,
        max: f64,
        step: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsHit {
    Close,
    Tab(SettingsTab),
    Language(String),
    Toggle(String),
    ShortcutRow(String),
    WpeSubView(WpeSubView),
    WpeFilter(WpeTypeFilter),
    WpeSearchBox,
    WpeSearchClear,
    WpeSelectItem(String),
    WpeDeleteItem(String),
    WpeConfirmDelete(String),
    WpeToggleSelectMode,
    WpeToggleSelectItem(String),
    WpeSelectAllFiltered,
    WpeBatchDelete,
    WpeConfirmBatchDelete,
    WpeToggleRun,
    WpeRefresh,
    WpeOpenWorkshop,
    WpeOpenItemWorkshop(String),
    WpeImportLocal,
    WpeSetFps(u32),
    WpeSetScaling(String),
    WpeToggleSilent,
    WpeVolumeTrack,
    WpeSetRule {
        rule: String,
        action: WpePlaybackAction,
    },
    WpeSelectMonitor(String),
    WpePropBool(String),
    WpePropComboToggle(String),
    WpePropComboPick(String, String),
    WpePropSlider(String),
    WpePropColorPreset(String, String),
    WpePropTextEdit(String),
    WpePropResetAll,
    ResetDefaults,
    Done,
}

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
    content_pm: Option<Pixmap>,

    // Built-in Wallpaper Engine state
    pub wpe_loaded: bool,
    pub wpe_scanning: bool,
    pub wpe_engine_cli_available: bool,
    pub wpe_running: bool,
    pub wpe_policy_status: Option<String>,
    pub wpe_confirm_delete: Option<String>,
    pub wpe_select_mode: bool,
    pub wpe_selected_ids: HashSet<String>,
    pub wpe_last_selected_id: Option<String>,
    pub wpe_confirm_batch_delete: bool,
    pub wpe_items: Vec<WpeItem>,
    pub wpe_monitors: Vec<String>,
    pub wpe_subview: WpeSubView,
    pub wpe_filter: WpeTypeFilter,
    pub wpe_search: String,
    pub wpe_prop_search: String,
    pub wpe_search_focused: bool,
    pub wpe_selected_monitor: String,
    pub wpe_open_combo: Option<String>,
    pub wpe_editing_prop: Option<(String, String)>,
    pub wpe_dragging_slider: Option<WpeSliderDrag>,
    pub wpe_volume_rect: Option<RectF>,
    pub wpe_slider_rects: Vec<(String, RectF, f64, f64, f64)>,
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
            content_pm: None,
            wpe_loaded: false,
            wpe_scanning: false,
            wpe_engine_cli_available: false,
            wpe_running: false,
            wpe_policy_status: None,
            wpe_confirm_delete: None,
            wpe_select_mode: false,
            wpe_selected_ids: HashSet::new(),
            wpe_last_selected_id: None,
            wpe_confirm_batch_delete: false,
            wpe_items: Vec::new(),
            wpe_monitors: Vec::new(),
            wpe_subview: WpeSubView::Gallery,
            wpe_filter: WpeTypeFilter::All,
            wpe_search: String::new(),
            wpe_prop_search: String::new(),
            wpe_search_focused: false,
            wpe_selected_monitor: String::new(),
            wpe_open_combo: None,
            wpe_editing_prop: None,
            wpe_dragging_slider: None,
            wpe_volume_rect: None,
            wpe_slider_rects: Vec::new(),
        }
    }

    pub fn set_tab(&mut self, tab: SettingsTab) {
        if self.tab != tab {
            self.tab = tab;
            self.recording_id = None;
            self.selected_idx = 0;
            self.scroll_y = 0.0;
            self.status_msg = None;
            self.wpe_search_focused = false;
            self.wpe_open_combo = None;
            self.wpe_editing_prop = None;
            self.wpe_dragging_slider = None;
            self.wpe_confirm_delete = None;
            self.clear_wpe_selection();
        }
    }

    pub fn set_wpe_subview(&mut self, sub: WpeSubView) {
        if self.wpe_subview != sub {
            self.wpe_subview = sub;
            self.scroll_y = 0.0;
            self.wpe_open_combo = None;
            self.wpe_editing_prop = None;
            self.wpe_search_focused = false;
            self.wpe_dragging_slider = None;
            self.wpe_confirm_delete = None;
            self.clear_wpe_selection();
        }
    }

    pub fn clear_wpe_selection(&mut self) {
        self.wpe_select_mode = false;
        self.wpe_selected_ids.clear();
        self.wpe_last_selected_id = None;
        self.wpe_confirm_batch_delete = false;
    }

    pub fn toggle_wpe_select(&mut self, id: &str, range: bool) {
        self.wpe_confirm_batch_delete = false;
        self.wpe_confirm_delete = None;
        if range {
            if let Some(anchor) = self.wpe_last_selected_id.clone() {
                let ids: Vec<String> = self
                    .filtered_items()
                    .into_iter()
                    .map(|it| it.id.clone())
                    .collect();
                if let (Some(a), Some(b)) = (
                    ids.iter().position(|x| x == &anchor),
                    ids.iter().position(|x| x == id),
                ) {
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    for item_id in &ids[lo..=hi] {
                        self.wpe_selected_ids.insert(item_id.clone());
                    }
                    self.wpe_last_selected_id = Some(id.to_string());
                    self.wpe_select_mode = true;
                    return;
                }
            }
        }
        if !self.wpe_selected_ids.remove(id) {
            self.wpe_selected_ids.insert(id.to_string());
        }
        self.wpe_last_selected_id = Some(id.to_string());
        if !self.wpe_selected_ids.is_empty() {
            self.wpe_select_mode = true;
        }
    }

    pub fn is_text_input_active(&self) -> bool {
        self.tab == SettingsTab::Wallpapers
            && (self.wpe_editing_prop.is_some() || self.wpe_search_focused)
    }

    #[cfg(test)]
    pub fn is_recording(&self) -> bool {
        self.recording_id.is_some()
    }

    pub fn start_recording(&mut self, id: String) {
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

    pub fn current_bg_for_target<'a>(&'a self, config: &'a Config) -> &'a str {
        if !self.wpe_selected_monitor.is_empty() {
            if let Some(m) = config
                .wallpaper_engine
                .monitors
                .get(&self.wpe_selected_monitor)
            {
                if !m.is_empty() {
                    return m.as_str();
                }
            }
        }
        config.wallpaper_engine.bg.as_str()
    }

    pub fn active_item(&self, config: &Config) -> Option<&WpeItem> {
        let bg = self.current_bg_for_target(config);
        if bg.is_empty() {
            return None;
        }
        self.wpe_items.iter().find(|it| {
            it.id == bg || it.dir.to_string_lossy() == bg || it.title.eq_ignore_ascii_case(bg)
        })
    }

    pub fn filtered_items(&self) -> Vec<&WpeItem> {
        let q = self.wpe_search.trim().to_ascii_lowercase();
        self.wpe_items
            .iter()
            .filter(|it| {
                let kind_ok = match self.wpe_filter {
                    WpeTypeFilter::All => true,
                    WpeTypeFilter::Scene => it.kind.eq_ignore_ascii_case("scene"),
                    WpeTypeFilter::Video => it.kind.eq_ignore_ascii_case("video"),
                    WpeTypeFilter::Web => it.kind.eq_ignore_ascii_case("web"),
                };
                if !kind_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                it.title.to_ascii_lowercase().contains(&q)
                    || it.id.to_ascii_lowercase().contains(&q)
                    || it.kind.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn filtered_props<'a>(&'a self, item: &'a WpeItem) -> Vec<&'a WpeProperty> {
        let q = self.wpe_prop_search.trim().to_ascii_lowercase();
        item.properties
            .iter()
            .filter(|p| {
                if q.is_empty() {
                    return true;
                }
                p.label.to_ascii_lowercase().contains(&q) || p.key.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn modal_bounds(&self, sw: f32, sh: f32, s: f32) -> (f32, f32, f32, f32) {
        let base_w = (sw * 0.78)
            .clamp(680.0 * s, 960.0 * s)
            .min((sw - 36.0 * s).max(320.0));
        let base_h = (sh * 0.86)
            .clamp(520.0 * s, 780.0 * s)
            .min((sh - 36.0 * s).max(320.0));
        let ease = ease_out_quart(self.anim_progress.clamp(0.0, 1.0));
        let pop = 0.97 + 0.03 * ease;
        let pw = base_w * pop;
        let ph = base_h * pop;
        let px = (sw - pw) * 0.5;
        let py = (sh - ph) * 0.5;
        (px, py, pw, ph)
    }

    pub fn partial_clear_bounds(&self, sw: f32, sh: f32, s: f32) -> (f32, f32, f32, f32) {
        let (px, py, pw, ph) = self.modal_bounds(sw, sh, s);
        let pad = (24.0 * s.max(1.0)).ceil();
        let x0 = (px - pad).floor().max(0.0);
        let y0 = (py - pad).floor().max(0.0);
        let x1 = (px + pw + pad).ceil().min(sw);
        let y1 = (py + ph + pad).ceil().min(sh);
        (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    pub fn render(
        &mut self,
        pixmap: &mut Pixmap,
        scale: f32,
        text: &mut TextRenderer,
        config: &Config,
        wpe_thumbs: &HashMap<String, Pixmap>,
        partial_panel_only: bool,
    ) {
        self.hit_regions.clear();
        self.wpe_volume_rect = None;
        self.wpe_slider_rects.clear();
        let sw = pixmap.width() as f32;
        let sh = pixmap.height() as f32;
        let s = scale.max(1.0);
        let ease = ease_out_quart(self.anim_progress.clamp(0.0, 1.0));
        let pop = 0.97 + 0.03 * ease;
        let (px, py, pw, ph) = self.modal_bounds(sw, sh, s);
        let ps = s * pop;
        let pr = 18.0 * ps;
        let dim_col = Color::from_rgba8(8, 10, 15, (152.0 * ease).round() as u8);

        if partial_panel_only {
            let (cx, cy, cw, ch) = self.partial_clear_bounds(sw, sh, s);
            fill_rect_replace(pixmap, cx, cy, cw, ch, dim_col);
        } else {
            pixmap.fill(dim_col);
        }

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
        let hdr_h = 54.0 * ps;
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
        let footer_h = 56.0 * ps;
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

        // Two-pass layout: measure total_h first so eff_w accounts for scrollbar cleanly.
        let total_h = self.measure_tab_height(ps, list_w, config);
        self.max_scroll_y = (total_h - list_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        let eff_w = if self.max_scroll_y > 1.0 {
            list_w - 14.0 * ps
        } else {
            list_w
        };
        // Re-measure with eff_w in case scrollbar changed gallery card height / wrap.
        let final_total_h = if self.max_scroll_y > 1.0 {
            self.measure_tab_height(ps, eff_w, config)
        } else {
            total_h
        };
        self.max_scroll_y = (final_total_h - list_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        // Reuse offscreen viewport pixmap across frames (zero per-frame alloc).
        let cw = list_w.ceil().max(1.0) as u32;
        let ch = list_h.ceil().max(1.0) as u32;
        let need_new_pm = self
            .content_pm
            .as_ref()
            .map(|p| p.width() != cw || p.height() != ch)
            .unwrap_or(true);
        if need_new_pm {
            self.content_pm = Pixmap::new(cw, ch);
        }
        if let Some(mut content_pm) = self.content_pm.take() {
            content_pm.fill(Color::TRANSPARENT);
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
                        wpe_thumbs,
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
            self.content_pm = Some(content_pm);
        }

        // Scrollbar inside right gutter
        if self.max_scroll_y > 1.0 {
            let track_w = 5.0 * ps;
            let track_x = list_x + list_w - track_w;
            let thumb_h =
                ((list_h / final_total_h.max(1.0)) * list_h).clamp(28.0 * ps, list_h * 0.8);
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
    }

    fn wpe_engine_card_height(&self, ps: f32) -> f32 {
        let mut rows = 2usize; // FPS+Scaling, Audio
        if self.wpe_monitors.len() > 1 {
            rows += 1;
        }
        // Top padding + rows (each ends with +7*ps) + divider (8*ps) + Playback header (18*ps)
        // + 4 single-column rule rows (26*ps, 4*ps gap) + bottom padding (12*ps)
        12.0 * ps * 2.0
            + rows as f32 * 30.0 * ps
            + rows as f32 * 7.0 * ps
            + 8.0 * ps
            + 18.0 * ps
            + 4.0 * 26.0 * ps
            + 3.0 * 4.0 * ps
    }

    fn wpe_gallery_card_geom(&self, ps: f32, eff_w: f32) -> (usize, f32, f32, f32, f32) {
        let cols = if eff_w < 460.0 * ps { 2 } else { 3 };
        let gap = 12.0 * ps;
        let card_w = ((eff_w - gap * (cols - 1) as f32) / cols as f32).max(120.0 * ps);
        let thumb_h = (card_w * 9.0 / 16.0).round();
        let card_h = thumb_h + 32.0 * ps;
        (cols, gap, card_w, thumb_h, card_h)
    }

    fn measure_tab_height(&self, ps: f32, eff_w: f32, config: &Config) -> f32 {
        let row_h = 42.0 * ps;
        let gap = 6.0 * ps;
        match self.tab {
            SettingsTab::General => {
                let n = 1 + config.toggle_items().len();
                n as f32 * row_h + n.saturating_sub(1) as f32 * gap + 4.0 * ps
            }
            SettingsTab::Shortcuts => {
                let n = config.shortcuts.entries().len();
                26.0 * ps + n as f32 * row_h + n.saturating_sub(1) as f32 * gap + 8.0 * ps
            }
            SettingsTab::Wallpapers => {
                // Status bar + subview switch
                let mut h = 44.0 * ps + 10.0 * ps + 34.0 * ps + 10.0 * ps;
                if !self.wpe_engine_cli_available {
                    h += 34.0 * ps + 10.0 * ps;
                }
                match self.wpe_subview {
                    WpeSubView::Gallery => {
                        h += self.wpe_engine_card_height(ps) + 10.0 * ps;
                        h += 34.0 * ps + 10.0 * ps; // filter + search + Select
                        if self.wpe_select_mode || !self.wpe_selected_ids.is_empty() {
                            h += 38.0 * ps + 10.0 * ps; // selection action bar
                        }
                        let count = self.filtered_items().len();
                        if count == 0 {
                            h += 90.0 * ps;
                        } else {
                            let (cols, cgap, _, _, card_h) = self.wpe_gallery_card_geom(ps, eff_w);
                            let rows = count.div_ceil(cols);
                            h += rows as f32 * card_h
                                + rows.saturating_sub(1) as f32 * cgap
                                + 6.0 * ps;
                        }
                    }
                    WpeSubView::Properties => {
                        if let Some(item) = self.active_item(config) {
                            h += 64.0 * ps + 10.0 * ps; // active header
                            h += 34.0 * ps + 10.0 * ps; // property search
                            let props = self.filtered_props(item);
                            if props.is_empty() {
                                h += 80.0 * ps;
                            } else {
                                for p in &props {
                                    h += row_h + gap;
                                    if p.kind == WpePropertyKind::Combo
                                        && self.wpe_open_combo.as_deref() == Some(p.key.as_str())
                                        && !p.options.is_empty()
                                    {
                                        h += p.options.len() as f32 * 30.0 * ps + 6.0 * ps;
                                    }
                                }
                                h += 4.0 * ps;
                            }
                        } else {
                            h += 90.0 * ps;
                        }
                    }
                }
                h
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
        let row_h = 42.0 * ps;
        let gap = 6.0 * ps;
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
        let row_h = 42.0 * ps;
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
        let row_h = 42.0 * ps;
        let gap = 6.0 * ps;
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
        wpe_thumbs: &HashMap<String, Pixmap>,
    ) {
        // 1. Compact Status + Quick Actions strip
        let strip_h = 44.0 * ps;
        let strip = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: strip_h,
        };
        fill_rounded_rect(
            pm,
            strip.x,
            strip.y,
            strip.w,
            strip.h,
            11.0 * ps,
            theme::surface(),
        );
        stroke_rounded_rect(
            pm,
            strip.x,
            strip.y,
            strip.w,
            strip.h,
            11.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        let dot_col = if self.wpe_policy_status.is_some() {
            Color::from_rgba8(236, 174, 62, 255)
        } else if self.wpe_running {
            Color::from_rgba8(64, 212, 134, 255)
        } else if self.wpe_engine_cli_available {
            theme::accent()
        } else {
            theme::danger()
        };
        draw_circle(pm, 16.0 * ps, y + strip_h * 0.5, 4.5 * ps, dot_col);
        let count_part = if self.wpe_scanning {
            tr("сканирование…", "scanning…").to_string()
        } else {
            format!("{} {}", self.wpe_items.len(), tr("обоев", "items"))
        };
        let status_txt = if !self.wpe_engine_cli_available {
            tr(
                "linux-wallpaperengine не установлен",
                "linux-wallpaperengine missing",
            )
            .to_string()
        } else if let Some(ps_txt) = &self.wpe_policy_status {
            format!("{ps_txt} · {count_part}")
        } else if self.wpe_running {
            format!("{} · {count_part}", tr("Работает", "Running"))
        } else {
            format!("{} · {count_part}", tr("Остановлен", "Stopped"))
        };

        let bh = 28.0 * ps;
        let by = y + (strip_h - bh) * 0.5;
        let mut rx = eff_w - 8.0 * ps;

        {
            let lbl = tr("Обновить", "Refresh");
            let bw = (text.measure(lbl, 10.6 * ps, false) + 16.0 * ps).clamp(62.0 * ps, 92.0 * ps);
            rx -= bw;
            let br = RectF {
                x: rx,
                y: by,
                w: bw,
                h: bh,
            };
            let hov = matches!(self.hover, Some(SettingsHit::WpeRefresh));
            draw_compact_button(pm, ps, br, lbl, false, false, hov, text);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                br,
                SettingsHit::WpeRefresh,
            );
            rx -= 6.0 * ps;
        }
        {
            let lbl = tr("+ Файл", "+ File");
            let bw = (text.measure(lbl, 10.6 * ps, false) + 16.0 * ps).clamp(58.0 * ps, 88.0 * ps);
            rx -= bw;
            let br = RectF {
                x: rx,
                y: by,
                w: bw,
                h: bh,
            };
            let hov = matches!(self.hover, Some(SettingsHit::WpeImportLocal));
            draw_compact_button(pm, ps, br, lbl, false, false, hov, text);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                br,
                SettingsHit::WpeImportLocal,
            );
            rx -= 6.0 * ps;
        }
        {
            let lbl = tr("+ Мастерская", "+ Workshop");
            let bw = (text.measure(lbl, 10.6 * ps, false) + 16.0 * ps).clamp(84.0 * ps, 122.0 * ps);
            rx -= bw;
            let br = RectF {
                x: rx,
                y: by,
                w: bw,
                h: bh,
            };
            let hov = matches!(self.hover, Some(SettingsHit::WpeOpenWorkshop));
            draw_compact_button(pm, ps, br, lbl, false, false, hov, text);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                br,
                SettingsHit::WpeOpenWorkshop,
            );
            rx -= 6.0 * ps;
        }
        {
            let lbl = if self.wpe_running {
                tr("Остановить", "Stop")
            } else {
                tr("Запустить", "Start")
            };
            let bw = (text.measure(lbl, 10.6 * ps, true) + 18.0 * ps).clamp(70.0 * ps, 104.0 * ps);
            rx -= bw;
            let br = RectF {
                x: rx,
                y: by,
                w: bw,
                h: bh,
            };
            let hov = matches!(self.hover, Some(SettingsHit::WpeToggleRun));
            draw_compact_button(
                pm,
                ps,
                br,
                lbl,
                !self.wpe_running,
                self.wpe_running,
                hov,
                text,
            );
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                br,
                SettingsHit::WpeToggleRun,
            );
        }
        let s_disp = text.ellipsize(&status_txt, (rx - 36.0 * ps).max(60.0), 12.2 * ps, true);
        text.draw(
            pm,
            &s_disp,
            28.0 * ps,
            y + strip_h * 0.5 + 4.2 * ps,
            12.2 * ps,
            theme::text(),
            true,
        );
        y += strip_h + 10.0 * ps;

        // 2. Sub-view Switch: Gallery | Properties
        let prop_count = self
            .active_item(config)
            .map(|it| it.properties.len())
            .unwrap_or(0);
        let sub_h = 34.0 * ps;
        let sub_pad = 3.0 * ps;
        fill_rounded_rect(pm, 0.0, y, eff_w, sub_h, 9.0 * ps, theme::card_bg());
        stroke_rounded_rect(
            pm,
            0.0,
            y,
            eff_w,
            sub_h,
            9.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        let sub_tabs = [
            (
                WpeSubView::Gallery,
                format!("{} ({})", tr("Галерея", "Gallery"), self.wpe_items.len()),
            ),
            (
                WpeSubView::Properties,
                format!(
                    "{} ({prop_count})",
                    tr("Параметры обоев", "Wallpaper settings")
                ),
            ),
        ];
        let sw_half = (eff_w - sub_pad * 2.0) * 0.5;
        for (i, (sv, lbl)) in sub_tabs.iter().enumerate() {
            let sr = RectF {
                x: sub_pad + i as f32 * sw_half,
                y: y + sub_pad,
                w: sw_half,
                h: sub_h - sub_pad * 2.0,
            };
            let active = self.wpe_subview == *sv;
            let hov = matches!(self.hover, Some(SettingsHit::WpeSubView(v)) if v == *sv);
            if active || hov {
                fill_rounded_rect(
                    pm,
                    sr.x,
                    sr.y,
                    sr.w,
                    sr.h,
                    6.5 * ps,
                    if active {
                        theme::accent_soft()
                    } else {
                        theme::surface_hover()
                    },
                );
            }
            if active {
                stroke_rounded_rect(
                    pm,
                    sr.x,
                    sr.y,
                    sr.w,
                    sr.h,
                    6.5 * ps,
                    1.0 * ps,
                    theme::accent(),
                );
            }
            let disp = text.ellipsize(lbl, sr.w - 14.0 * ps, 11.8 * ps, active);
            text.draw_centered(
                pm,
                &disp,
                sr.x + sr.w * 0.5,
                sr.y + sr.h * 0.5 + 4.0 * ps,
                11.8 * ps,
                if active {
                    theme::accent()
                } else {
                    theme::text_muted()
                },
                active,
            );
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                sr,
                SettingsHit::WpeSubView(*sv),
            );
        }
        y += sub_h + 10.0 * ps;

        // Optional warning banner if engine binary missing
        if !self.wpe_engine_cli_available {
            let wh = 34.0 * ps;
            fill_rounded_rect(
                pm,
                0.0,
                y,
                eff_w,
                wh,
                9.0 * ps,
                Color::from_rgba8(220, 148, 42, 34),
            );
            stroke_rounded_rect(
                pm,
                0.0,
                y,
                eff_w,
                wh,
                9.0 * ps,
                1.0 * ps,
                Color::from_rgba8(220, 148, 42, 130),
            );
            let msg = tr(
                "Установите движок: mugiwara wallpaper install-engine",
                "Install engine: mugiwara wallpaper install-engine",
            );
            let disp = text.ellipsize(msg, eff_w - 24.0 * ps, 11.5 * ps, false);
            text.draw(
                pm,
                &disp,
                12.0 * ps,
                y + wh * 0.5 + 4.0 * ps,
                11.5 * ps,
                theme::text(),
                false,
            );
            y += wh + 10.0 * ps;
        }

        match self.wpe_subview {
            WpeSubView::Gallery => {
                self.render_wpe_gallery(
                    pm, ps, eff_w, list_x, list_top, list_h, y, text, config, wpe_thumbs,
                );
            }
            WpeSubView::Properties => {
                self.render_wpe_properties(
                    pm, ps, eff_w, list_x, list_top, list_h, y, text, config, wpe_thumbs,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_wpe_gallery(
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
        wpe_thumbs: &HashMap<String, Pixmap>,
    ) {
        // Engine Settings Card
        let card_h = self.wpe_engine_card_height(ps);
        fill_rounded_rect(pm, 0.0, y, eff_w, card_h, 12.0 * ps, theme::surface());
        stroke_rounded_rect(
            pm,
            0.0,
            y,
            eff_w,
            card_h,
            12.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        let mut ry = y + 12.0 * ps;
        let row_h = 30.0 * ps;
        let pad = 12.0 * ps;

        // Row 1: FPS + Scaling
        text.draw(
            pm,
            "FPS",
            pad,
            ry + row_h * 0.5 + 3.8 * ps,
            11.0 * ps,
            theme::text_muted(),
            true,
        );
        let mut cx = pad + 34.0 * ps;
        for fps in [15u32, 24, 30, 45, 60] {
            let lbl = fps.to_string();
            let pw = 34.0 * ps;
            let pr = RectF {
                x: cx,
                y: ry + 2.0 * ps,
                w: pw,
                h: row_h - 4.0 * ps,
            };
            let active = config.wallpaper_engine.fps == fps;
            let hov = matches!(self.hover, Some(SettingsHit::WpeSetFps(v)) if v == fps);
            draw_pill(pm, ps, pr, &lbl, active, hov, text, 10.8 * ps);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                pr,
                SettingsHit::WpeSetFps(fps),
            );
            cx += pw + 4.0 * ps;
        }
        let scalings = [
            ("fill", tr("Заполнить", "Fill")),
            ("fit", tr("Вместить", "Fit")),
            ("stretch", tr("Растянуть", "Stretch")),
        ];
        let mut sx = eff_w - pad;
        for (code, lbl) in scalings.iter().rev() {
            let pw = (text.measure(lbl, 10.8 * ps, true) + 16.0 * ps).max(46.0 * ps);
            sx -= pw;
            let pr = RectF {
                x: sx,
                y: ry + 2.0 * ps,
                w: pw,
                h: row_h - 4.0 * ps,
            };
            let active = config.wallpaper_engine.scaling.eq_ignore_ascii_case(code);
            let hov = matches!(&self.hover, Some(SettingsHit::WpeSetScaling(v)) if v == code);
            draw_pill(pm, ps, pr, lbl, active, hov, text, 10.8 * ps);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                pr,
                SettingsHit::WpeSetScaling((*code).to_string()),
            );
            sx -= 4.0 * ps;
        }
        let sc_lbl = tr("Масштаб", "Scale");
        let sc_w = text.measure(sc_lbl, 11.0 * ps, true);
        if sx - sc_w - 8.0 * ps > cx + 8.0 * ps {
            text.draw(
                pm,
                sc_lbl,
                sx - sc_w - 6.0 * ps,
                ry + row_h * 0.5 + 3.8 * ps,
                11.0 * ps,
                theme::text_muted(),
                true,
            );
        }
        ry += row_h + 7.0 * ps;

        // Row 2: Audio Mute + Volume Bar
        let mute_lbl = if config.wallpaper_engine.silent {
            tr("Без звука", "Muted")
        } else {
            tr("Звук", "Audio")
        };
        let mute_w = (text.measure(mute_lbl, 10.8 * ps, true) + 18.0 * ps).max(62.0 * ps);
        let mute_r = RectF {
            x: pad,
            y: ry + 2.0 * ps,
            w: mute_w,
            h: row_h - 4.0 * ps,
        };
        let mute_hov = matches!(self.hover, Some(SettingsHit::WpeToggleSilent));
        draw_pill(
            pm,
            ps,
            mute_r,
            mute_lbl,
            !config.wallpaper_engine.silent,
            mute_hov,
            text,
            10.8 * ps,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            mute_r,
            SettingsHit::WpeToggleSilent,
        );

        let vol_pct = format!("{}%", config.wallpaper_engine.volume.min(100));
        let vol_x = mute_r.x + mute_r.w + 12.0 * ps;
        let vol_w = (eff_w - pad - vol_x - 46.0 * ps).clamp(90.0 * ps, 360.0 * ps);
        let track_h = 6.0 * ps;
        let track_y = ry + (row_h - track_h) * 0.5;
        let vol_frac = if config.wallpaper_engine.silent {
            0.0
        } else {
            config.wallpaper_engine.volume.min(100) as f32 / 100.0
        };
        let hit_vol = RectF {
            x: vol_x,
            y: ry,
            w: vol_w,
            h: row_h,
        };
        draw_slider_track(pm, ps, vol_x, track_y, vol_w, track_h, vol_frac);
        if list_top + ry + row_h > list_top && list_top + ry < list_top + list_h {
            self.wpe_volume_rect = Some(RectF {
                x: list_x + vol_x,
                y: list_top + ry,
                w: vol_w,
                h: row_h,
            });
        }
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            hit_vol,
            SettingsHit::WpeVolumeTrack,
        );
        text.draw(
            pm,
            &vol_pct,
            vol_x + vol_w + 10.0 * ps,
            ry + row_h * 0.5 + 3.8 * ps,
            10.8 * ps,
            theme::text_muted(),
            false,
        );
        ry += row_h + 7.0 * ps;

        // Row 3: Monitor selector (only if multiple monitors)
        if self.wpe_monitors.len() > 1 {
            text.draw(
                pm,
                tr("Монитор", "Monitor"),
                pad,
                ry + row_h * 0.5 + 3.8 * ps,
                11.0 * ps,
                theme::text_muted(),
                true,
            );
            let mut mx = pad + 64.0 * ps;
            let all_lbl = tr("Все", "All").to_string();
            let monitors = self.wpe_monitors.clone();
            let mut items: Vec<(String, String)> = vec![(String::new(), all_lbl)];
            for m in monitors {
                items.push((m.clone(), m));
            }
            for (code, lbl) in items {
                let pw =
                    (text.measure(&lbl, 10.8 * ps, true) + 16.0 * ps).clamp(44.0 * ps, 140.0 * ps);
                if mx + pw > eff_w - pad {
                    break;
                }
                let pr = RectF {
                    x: mx,
                    y: ry + 2.0 * ps,
                    w: pw,
                    h: row_h - 4.0 * ps,
                };
                let active = self.wpe_selected_monitor == code;
                let hov =
                    matches!(&self.hover, Some(SettingsHit::WpeSelectMonitor(m)) if m == &code);
                let disp = text.ellipsize(&lbl, pw - 10.0 * ps, 10.8 * ps, active);
                draw_pill(pm, ps, pr, &disp, active, hov, text, 10.8 * ps);
                push_clipped_hit(
                    &mut self.hit_regions,
                    list_x,
                    list_top,
                    list_h,
                    pr,
                    SettingsHit::WpeSelectMonitor(code),
                );
                mx += pw + 5.0 * ps;
            }
            ry += row_h + 7.0 * ps;
        }

        // Subtle divider + Playback section (official Wallpaper Engine wording)
        fill_rect(pm, pad, ry, eff_w - pad * 2.0, 1.0, theme::border_subtle());
        ry += 8.0 * ps;
        text.draw(
            pm,
            tr("Воспроизведение", "Playback"),
            pad,
            ry + 11.0 * ps,
            10.8 * ps,
            theme::text_muted(),
            true,
        );
        ry += 18.0 * ps;
        let rule_h = 26.0 * ps;
        let rules = [
            (
                "focused",
                tr("Другое приложение выбрано:", "Other application focused:"),
                config.wallpaper_engine.on_other_focused,
            ),
            (
                "maximized",
                tr(
                    "Другое приложение развёрнуто:",
                    "Other application maximized:",
                ),
                config.wallpaper_engine.on_maximized,
            ),
            (
                "fullscreen",
                tr(
                    "Другое приложение в полный экран:",
                    "Other application fullscreen:",
                ),
                config.wallpaper_engine.on_fullscreen,
            ),
            (
                "battery",
                tr("Ноутбук от батареи:", "Laptop on battery:"),
                config.wallpaper_engine.on_battery,
            ),
        ];
        let act_opts = [
            (
                WpePlaybackAction::KeepRunning,
                tr("Продолжать работу", "Keep running"),
            ),
            (WpePlaybackAction::Pause, tr("Пауза", "Pause")),
            (
                WpePlaybackAction::Stop,
                tr("Остановить (освободить память)", "Stop (free memory)"),
            ),
        ];
        for (idx, (rule_id, rule_lbl, cur_act)) in rules.iter().enumerate() {
            let rx0 = pad;
            let ry0 = ry + idx as f32 * (rule_h + 4.0 * ps);
            let mut ax = eff_w - pad;
            for (act, albl) in act_opts.iter().rev() {
                let pw = (text.measure(albl, 10.0 * ps, true) + 20.0 * ps).max(46.0 * ps);
                ax -= pw;
                let ar = RectF {
                    x: ax,
                    y: ry0 + 2.0 * ps,
                    w: pw,
                    h: rule_h - 4.0 * ps,
                };
                let hit = SettingsHit::WpeSetRule {
                    rule: (*rule_id).to_string(),
                    action: *act,
                };
                let active = *cur_act == *act;
                let hov = self.hover.as_ref() == Some(&hit);
                draw_pill(pm, ps, ar, albl, active, hov, text, 10.0 * ps);
                push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, ar, hit);
                ax -= 4.0 * ps;
            }
            let ldisp = text.ellipsize(rule_lbl, (ax - rx0 - 8.0 * ps).max(40.0), 10.6 * ps, false);
            text.draw(
                pm,
                &ldisp,
                rx0,
                ry0 + rule_h * 0.5 + 3.6 * ps,
                10.6 * ps,
                theme::text_muted(),
                false,
            );
        }

        y += card_h + 10.0 * ps;

        // Filter pills + Search box + Select toggle
        let in_select = self.wpe_select_mode || !self.wpe_selected_ids.is_empty();
        let fh = 34.0 * ps;
        let filters = [
            (WpeTypeFilter::All, tr("Все", "All")),
            (WpeTypeFilter::Scene, "Scene"),
            (WpeTypeFilter::Video, "Video"),
            (WpeTypeFilter::Web, "Web"),
        ];
        let mut fx = 0.0f32;
        for (fk, lbl) in filters {
            let fw = (text.measure(lbl, 11.2 * ps, true) + 18.0 * ps).max(48.0 * ps);
            let fr = RectF {
                x: fx,
                y: y + 2.0 * ps,
                w: fw,
                h: fh - 4.0 * ps,
            };
            let active = self.wpe_filter == fk;
            let hov = matches!(self.hover, Some(SettingsHit::WpeFilter(v)) if v == fk);
            draw_pill(pm, ps, fr, lbl, active, hov, text, 11.2 * ps);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                fr,
                SettingsHit::WpeFilter(fk),
            );
            fx += fw + 5.0 * ps;
        }
        let sel_btn_lbl = tr("Выбрать", "Select");
        let sel_btn_w = (text.measure(sel_btn_lbl, 10.8 * ps, true) + 22.0 * ps).max(74.0 * ps);
        let sel_btn_r = RectF {
            x: eff_w - sel_btn_w,
            y: y + 2.0 * ps,
            w: sel_btn_w,
            h: fh - 4.0 * ps,
        };
        let sel_btn_hov = matches!(self.hover, Some(SettingsHit::WpeToggleSelectMode));
        draw_pill(
            pm,
            ps,
            sel_btn_r,
            sel_btn_lbl,
            in_select,
            sel_btn_hov,
            text,
            10.8 * ps,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            sel_btn_r,
            SettingsHit::WpeToggleSelectMode,
        );
        let search_x = fx + 8.0 * ps;
        let search_w = (sel_btn_r.x - 8.0 * ps - search_x).max(120.0 * ps);
        let search_r = RectF {
            x: search_x,
            y,
            w: search_w,
            h: fh,
        };
        let search_val = self.wpe_search.clone();
        self.draw_search_input(
            pm,
            ps,
            search_r,
            &search_val,
            tr("Поиск обоев…", "Search wallpapers…"),
            self.wpe_search_focused,
            list_x,
            list_top,
            list_h,
            text,
        );
        y += fh + 10.0 * ps;

        let filtered_items_data: Vec<(String, String, String)> = self
            .filtered_items()
            .into_iter()
            .map(|it| (it.id.clone(), it.title.clone(), it.kind.clone()))
            .collect();

        // Selection Action Bar (shown in multi-select mode)
        if in_select {
            let bar_h = 38.0 * ps;
            fill_rounded_rect(pm, 0.0, y, eff_w, bar_h, 10.0 * ps, theme::accent_soft());
            stroke_rounded_rect(
                pm,
                0.0,
                y,
                eff_w,
                bar_h,
                10.0 * ps,
                1.0 * ps,
                theme::accent(),
            );
            let sel_n = self.wpe_selected_ids.len();
            let bar_txt = if sel_n > 0 {
                format!("{}: {sel_n}", tr("Выбрано", "Selected"))
            } else {
                tr("Выберите обои для удаления", "Select wallpapers to delete").to_string()
            };
            let bbh = 26.0 * ps;
            let bby = y + (bar_h - bbh) * 0.5;
            let mut bx = eff_w - 8.0 * ps;

            // Cancel button
            {
                let lbl = tr("Отмена", "Cancel");
                let bw = (text.measure(lbl, 10.6 * ps, true) + 18.0 * ps).max(66.0 * ps);
                bx -= bw;
                let br = RectF {
                    x: bx,
                    y: bby,
                    w: bw,
                    h: bbh,
                };
                let hov = matches!(self.hover, Some(SettingsHit::WpeToggleSelectMode));
                draw_compact_button(pm, ps, br, lbl, false, false, hov, text);
                push_clipped_hit(
                    &mut self.hit_regions,
                    list_x,
                    list_top,
                    list_h,
                    br,
                    SettingsHit::WpeToggleSelectMode,
                );
                bx -= 6.0 * ps;
            }
            // Batch Delete / Confirm Delete button
            {
                if sel_n > 0 {
                    let confirming = self.wpe_confirm_batch_delete;
                    let lbl = if confirming {
                        format!("{} ({sel_n})?", tr("Точно удалить", "Confirm delete"))
                    } else {
                        format!("{} ({sel_n})", tr("Удалить", "Delete"))
                    };
                    let bw = (text.measure(&lbl, 10.6 * ps, true) + 20.0 * ps).max(86.0 * ps);
                    bx -= bw;
                    let br = RectF {
                        x: bx,
                        y: bby,
                        w: bw,
                        h: bbh,
                    };
                    let hit = if confirming {
                        SettingsHit::WpeConfirmBatchDelete
                    } else {
                        SettingsHit::WpeBatchDelete
                    };
                    let hov = self.hover.as_ref() == Some(&hit);
                    draw_compact_button(pm, ps, br, &lbl, false, true, hov, text);
                    push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, br, hit);
                } else {
                    let lbl = tr("Удалить", "Delete");
                    let bw = (text.measure(lbl, 10.6 * ps, true) + 20.0 * ps).max(74.0 * ps);
                    bx -= bw;
                    let br = RectF {
                        x: bx,
                        y: bby,
                        w: bw,
                        h: bbh,
                    };
                    fill_rounded_rect(pm, br.x, br.y, br.w, br.h, 7.0 * ps, theme::surface());
                    stroke_rounded_rect(
                        pm,
                        br.x,
                        br.y,
                        br.w,
                        br.h,
                        7.0 * ps,
                        1.0 * ps,
                        theme::border_subtle(),
                    );
                    text.draw_centered(
                        pm,
                        lbl,
                        br.x + br.w * 0.5,
                        br.y + br.h * 0.5 + 3.6 * ps,
                        10.6 * ps,
                        theme::text_muted(),
                        false,
                    );
                }
                bx -= 6.0 * ps;
            }
            // Select All / Deselect All filtered
            {
                let all_selected = !filtered_items_data.is_empty()
                    && filtered_items_data
                        .iter()
                        .all(|(id, _, _)| self.wpe_selected_ids.contains(id));
                let lbl = if all_selected {
                    tr("Снять все", "Deselect all")
                } else {
                    tr("Выбрать все", "Select all")
                };
                let bw = (text.measure(lbl, 10.6 * ps, true) + 18.0 * ps).max(82.0 * ps);
                bx -= bw;
                let br = RectF {
                    x: bx,
                    y: bby,
                    w: bw,
                    h: bbh,
                };
                let hov = matches!(self.hover, Some(SettingsHit::WpeSelectAllFiltered));
                draw_compact_button(pm, ps, br, lbl, false, false, hov, text);
                push_clipped_hit(
                    &mut self.hit_regions,
                    list_x,
                    list_top,
                    list_h,
                    br,
                    SettingsHit::WpeSelectAllFiltered,
                );
                bx -= 8.0 * ps;
            }
            let txt_disp = text.ellipsize(&bar_txt, (bx - 12.0 * ps).max(40.0), 11.4 * ps, true);
            text.draw(
                pm,
                &txt_disp,
                12.0 * ps,
                y + bar_h * 0.5 + 4.0 * ps,
                11.4 * ps,
                theme::text(),
                true,
            );
            y += bar_h + 10.0 * ps;
        }

        // Visual 3-Column Gallery Grid (viewport-culled!)
        let active_bg = self.current_bg_for_target(config).to_string();
        let items = filtered_items_data;
        if items.is_empty() {
            let empty_msg = if self.wpe_items.is_empty() && !self.wpe_scanning {
                tr("Обои Workshop не найдены", "No Workshop wallpapers found")
            } else if self.wpe_scanning {
                tr("Загрузка библиотеки…", "Loading library…")
            } else {
                tr("Ничего не найдено", "No matches")
            };
            text.draw_centered(
                pm,
                empty_msg,
                eff_w * 0.5,
                y + 44.0 * ps,
                13.0 * ps,
                theme::text_muted(),
                false,
            );
            return;
        }

        let (cols, cgap, card_w, thumb_h, card_h) = self.wpe_gallery_card_geom(ps, eff_w);
        for (idx, (id, title, kind)) in items.into_iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let cx = col as f32 * (card_w + cgap);
            let cy = y + row as f32 * (card_h + cgap);
            if cy + card_h < -4.0 || cy > list_h + 4.0 {
                continue;
            }
            let rect = RectF {
                x: cx,
                y: cy,
                w: card_w,
                h: card_h,
            };
            let is_active = config.wallpaper_engine.enabled && active_bg == id;
            let is_selected = self.wpe_selected_ids.contains(&id);
            let chk_hit = SettingsHit::WpeToggleSelectItem(id.clone());
            let card_hit = if in_select {
                chk_hit.clone()
            } else {
                SettingsHit::WpeSelectItem(id.clone())
            };
            let hov = self.hover.as_ref() == Some(&card_hit);
            let chk_hov = self.hover.as_ref() == Some(&chk_hit);
            let show_checkbox = in_select || is_selected || hov || chk_hov;
            fill_rounded_rect(
                pm,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                10.0 * ps,
                if is_selected {
                    theme::surface_selected()
                } else if hov {
                    theme::surface_hover()
                } else {
                    theme::surface()
                },
            );
            if let Some(thumb) = wpe_thumbs.get(&id) {
                draw_pixmap_cover_rounded_fast(
                    pm,
                    thumb,
                    rect.x + 2.0 * ps,
                    rect.y + 2.0 * ps,
                    rect.w - 4.0 * ps,
                    thumb_h - 2.0 * ps,
                    8.5 * ps,
                );
            } else {
                fill_rounded_rect(
                    pm,
                    rect.x + 2.0 * ps,
                    rect.y + 2.0 * ps,
                    rect.w - 4.0 * ps,
                    thumb_h - 2.0 * ps,
                    8.5 * ps,
                    theme::card_bg(),
                );
                let kind_up = kind.to_ascii_uppercase();
                text.draw_centered(
                    pm,
                    &kind_up,
                    rect.x + rect.w * 0.5,
                    rect.y + thumb_h * 0.5 + 4.0 * ps,
                    11.0 * ps,
                    theme::text_muted(),
                    true,
                );
            }
            if is_selected {
                fill_rounded_rect(
                    pm,
                    rect.x + 2.0 * ps,
                    rect.y + 2.0 * ps,
                    rect.w - 4.0 * ps,
                    thumb_h - 2.0 * ps,
                    8.5 * ps,
                    theme::accent_alpha(48),
                );
            }
            // Top-right type badge
            let badge = kind.to_ascii_uppercase();
            let bw = text.measure(&badge, 9.0 * ps, true) + 10.0 * ps;
            let bx = rect.x + rect.w - bw - 7.0 * ps;
            let by = rect.y + 7.0 * ps;
            fill_rounded_rect(
                pm,
                bx,
                by,
                bw,
                16.0 * ps,
                8.0 * ps,
                Color::from_rgba8(10, 12, 18, 200),
            );
            text.draw_centered(
                pm,
                &badge,
                bx + bw * 0.5,
                by + 11.2 * ps,
                9.0 * ps,
                Color::from_rgba8(230, 236, 245, 255),
                true,
            );
            // Active badge (shifted right when checkbox is shown)
            if is_active {
                let ab_lbl = tr("Активно", "Active");
                let abw = text.measure(ab_lbl, 9.0 * ps, true) + 12.0 * ps;
                let abx = if show_checkbox {
                    rect.x + 31.0 * ps
                } else {
                    rect.x + 7.0 * ps
                };
                fill_rounded_rect(
                    pm,
                    abx,
                    rect.y + 7.0 * ps,
                    abw,
                    16.0 * ps,
                    8.0 * ps,
                    theme::accent(),
                );
                text.draw_centered(
                    pm,
                    ab_lbl,
                    abx + abw * 0.5,
                    rect.y + 18.2 * ps,
                    9.0 * ps,
                    theme::accent_fg(),
                    true,
                );
            }
            // Multi-select checkbox (top-left)
            let chk_r = RectF {
                x: rect.x + 7.0 * ps,
                y: rect.y + 7.0 * ps,
                w: 20.0 * ps,
                h: 20.0 * ps,
            };
            if show_checkbox {
                if is_selected {
                    fill_rounded_rect(
                        pm,
                        chk_r.x,
                        chk_r.y,
                        chk_r.w,
                        chk_r.h,
                        5.5 * ps,
                        theme::accent(),
                    );
                    draw_check_icon(
                        pm,
                        chk_r.x + chk_r.w * 0.5,
                        chk_r.y + chk_r.h * 0.5,
                        5.4 * ps,
                        2.0 * ps,
                        theme::accent_fg(),
                    );
                } else {
                    fill_rounded_rect(
                        pm,
                        chk_r.x,
                        chk_r.y,
                        chk_r.w,
                        chk_r.h,
                        5.5 * ps,
                        Color::from_rgba8(14, 16, 22, 195),
                    );
                    stroke_rounded_rect(
                        pm,
                        chk_r.x,
                        chk_r.y,
                        chk_r.w,
                        chk_r.h,
                        5.5 * ps,
                        1.4 * ps,
                        Color::from_rgba8(230, 236, 245, if chk_hov { 255 } else { 190 }),
                    );
                }
            }
            // Bottom title strip + hover/confirm delete action (hidden in multi-select mode)
            let confirming = !in_select && self.wpe_confirm_delete.as_deref() == Some(id.as_str());
            let del_hit = SettingsHit::WpeDeleteItem(id.clone());
            let conf_hit = SettingsHit::WpeConfirmDelete(id.clone());
            let del_hov = !in_select && self.hover.as_ref() == Some(&del_hit);
            let conf_hov = !in_select && self.hover.as_ref() == Some(&conf_hit);
            let show_del = !in_select && (hov || del_hov || confirming);
            let title_max = if confirming {
                rect.w - 86.0 * ps
            } else if show_del {
                rect.w - 38.0 * ps
            } else {
                rect.w - 16.0 * ps
            };
            let t_disp = text.ellipsize(
                &title,
                title_max.max(40.0),
                11.2 * ps,
                is_active || is_selected,
            );
            text.draw(
                pm,
                &t_disp,
                rect.x + 8.0 * ps,
                rect.y + thumb_h + 19.5 * ps,
                11.2 * ps,
                if is_active || is_selected {
                    theme::accent()
                } else {
                    theme::text()
                },
                is_active || is_selected,
            );
            stroke_rounded_rect(
                pm,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                10.0 * ps,
                if is_selected || is_active {
                    2.0 * ps
                } else {
                    1.0 * ps
                },
                if is_selected || is_active {
                    theme::accent()
                } else if hov || chk_hov || del_hov || conf_hov {
                    theme::border()
                } else {
                    theme::border_subtle()
                },
            );
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                rect,
                card_hit,
            );
            // Push checkbox hit AFTER card hit so clicking the checkbox always toggles selection.
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                chk_r,
                chk_hit,
            );
            if confirming {
                let clbl = tr("Удалить?", "Delete?");
                let cw = (text.measure(clbl, 9.8 * ps, true) + 14.0 * ps).max(58.0 * ps);
                let ch = 20.0 * ps;
                let cr = RectF {
                    x: rect.x + rect.w - cw - 6.0 * ps,
                    y: rect.y + thumb_h + 6.0 * ps,
                    w: cw,
                    h: ch,
                };
                fill_rounded_rect(pm, cr.x, cr.y, cr.w, cr.h, 6.0 * ps, theme::danger());
                text.draw_centered(
                    pm,
                    clbl,
                    cr.x + cr.w * 0.5,
                    cr.y + cr.h * 0.5 + 3.4 * ps,
                    9.8 * ps,
                    theme::danger_fg(),
                    true,
                );
                push_clipped_hit(
                    &mut self.hit_regions,
                    list_x,
                    list_top,
                    list_h,
                    cr,
                    conf_hit,
                );
            } else if show_del {
                let dr_sz = 20.0 * ps;
                let dr = RectF {
                    x: rect.x + rect.w - dr_sz - 6.0 * ps,
                    y: rect.y + thumb_h + 6.0 * ps,
                    w: dr_sz,
                    h: dr_sz,
                };
                fill_rounded_rect(
                    pm,
                    dr.x,
                    dr.y,
                    dr.w,
                    dr.h,
                    6.0 * ps,
                    if del_hov {
                        theme::danger()
                    } else {
                        theme::card_bg()
                    },
                );
                draw_close_icon(
                    pm,
                    dr.x + dr.w * 0.5,
                    dr.y + dr.h * 0.5,
                    3.6 * ps,
                    1.5 * ps,
                    if del_hov {
                        theme::danger_fg()
                    } else {
                        theme::text_muted()
                    },
                );
                push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, dr, del_hit);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_wpe_properties(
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
        wpe_thumbs: &HashMap<String, Pixmap>,
    ) {
        let Some(item) = self.active_item(config).cloned() else {
            text.draw_centered(
                pm,
                tr(
                    "Сначала выберите обои в галерее",
                    "Select a wallpaper in the Gallery first",
                ),
                eff_w * 0.5,
                y + 44.0 * ps,
                13.0 * ps,
                theme::text_muted(),
                false,
            );
            return;
        };

        // Active wallpaper header card
        let hdr_h = 64.0 * ps;
        fill_rounded_rect(pm, 0.0, y, eff_w, hdr_h, 11.0 * ps, theme::surface());
        stroke_rounded_rect(
            pm,
            0.0,
            y,
            eff_w,
            hdr_h,
            11.0 * ps,
            1.0 * ps,
            theme::border_subtle(),
        );
        let tw = 88.0 * ps;
        let th = 48.0 * ps;
        if let Some(thumb) = wpe_thumbs.get(&item.id) {
            draw_pixmap_cover_rounded_fast(pm, thumb, 8.0 * ps, y + 8.0 * ps, tw, th, 7.0 * ps);
        } else {
            fill_rounded_rect(
                pm,
                8.0 * ps,
                y + 8.0 * ps,
                tw,
                th,
                7.0 * ps,
                theme::card_bg(),
            );
        }
        let rst_lbl = tr("Сбросить параметры", "Reset properties");
        let rst_w =
            (text.measure(rst_lbl, 11.0 * ps, false) + 18.0 * ps).clamp(112.0 * ps, 175.0 * ps);
        let rst_r = RectF {
            x: eff_w - rst_w - 10.0 * ps,
            y: y + (hdr_h - 30.0 * ps) * 0.5,
            w: rst_w,
            h: 30.0 * ps,
        };
        let rst_hov = matches!(self.hover, Some(SettingsHit::WpePropResetAll));
        draw_compact_button(pm, ps, rst_r, rst_lbl, false, true, rst_hov, text);
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            rst_r,
            SettingsHit::WpePropResetAll,
        );
        let mut left_btn_x = rst_r.x;
        if item.source == WpeItemSource::Workshop {
            let ws_lbl = tr("Мастерская", "Workshop");
            let ws_w =
                (text.measure(ws_lbl, 10.8 * ps, false) + 18.0 * ps).clamp(80.0 * ps, 128.0 * ps);
            let ws_r = RectF {
                x: rst_r.x - ws_w - 8.0 * ps,
                y: rst_r.y,
                w: ws_w,
                h: rst_r.h,
            };
            let ws_hov = matches!(self.hover, Some(SettingsHit::WpeOpenItemWorkshop(_)));
            draw_compact_button(pm, ps, ws_r, ws_lbl, false, false, ws_hov, text);
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                ws_r,
                SettingsHit::WpeOpenItemWorkshop(item.id.clone()),
            );
            left_btn_x = ws_r.x;
        }
        let tx = 8.0 * ps + tw + 12.0 * ps;
        let tmax = (left_btn_x - tx - 12.0 * ps).max(60.0);
        let tdisp = text.ellipsize(&item.title, tmax, 13.5 * ps, true);
        text.draw(
            pm,
            &tdisp,
            tx,
            y + 26.5 * ps,
            13.5 * ps,
            theme::text(),
            true,
        );
        let meta = format!("{} · {}", item.id, item.kind.to_ascii_uppercase());
        let mdisp = text.ellipsize(&meta, tmax, 11.0 * ps, false);
        text.draw(
            pm,
            &mdisp,
            tx,
            y + 44.5 * ps,
            11.0 * ps,
            theme::text_muted(),
            false,
        );
        y += hdr_h + 10.0 * ps;

        // Property search bar
        let sr = RectF {
            x: 0.0,
            y,
            w: eff_w,
            h: 34.0 * ps,
        };
        let psearch = self.wpe_prop_search.clone();
        self.draw_search_input(
            pm,
            ps,
            sr,
            &psearch,
            tr("Фильтр параметров…", "Filter properties…"),
            self.wpe_search_focused,
            list_x,
            list_top,
            list_h,
            text,
        );
        y += 34.0 * ps + 10.0 * ps;

        let props: Vec<WpeProperty> = self.filtered_props(&item).into_iter().cloned().collect();
        if props.is_empty() {
            let msg = if item.properties.is_empty() {
                tr(
                    "У этих обоев нет настраиваемых параметров",
                    "This wallpaper has no configurable properties",
                )
            } else {
                tr("Совпадений не найдено", "No matching properties")
            };
            text.draw_centered(
                pm,
                msg,
                eff_w * 0.5,
                y + 38.0 * ps,
                12.5 * ps,
                theme::text_muted(),
                false,
            );
            return;
        }

        let overrides = config.wallpaper_engine.properties.get(&item.id);
        let row_h = 42.0 * ps;
        let gap = 6.0 * ps;

        for prop in props {
            let cur_val = overrides
                .and_then(|m| m.get(&prop.key))
                .map(String::as_str)
                .unwrap_or(&prop.value);
            let is_open_combo = prop.kind == WpePropertyKind::Combo
                && self.wpe_open_combo.as_deref() == Some(prop.key.as_str())
                && !prop.options.is_empty();
            let extra_h = if is_open_combo {
                prop.options.len() as f32 * 30.0 * ps + 6.0 * ps
            } else {
                0.0
            };

            if y + row_h + extra_h >= -4.0 && y <= list_h + 4.0 {
                let r = RectF {
                    x: 0.0,
                    y,
                    w: eff_w,
                    h: row_h,
                };
                match prop.kind {
                    WpePropertyKind::Bool => {
                        let on = matches!(
                            cur_val.trim().to_ascii_lowercase().as_str(),
                            "true" | "1" | "yes"
                        );
                        let hit = SettingsHit::WpePropBool(prop.key.clone());
                        let hov = self.hover.as_ref() == Some(&hit);
                        draw_toggle_card(pm, ps, r, &prop.label, on, hov, false, text);
                        push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, r, hit);
                    }
                    WpePropertyKind::Slider => {
                        let min = prop.min.unwrap_or(0.0);
                        let max = prop.max.unwrap_or(100.0).max(min + 1e-6);
                        let step = prop
                            .step
                            .unwrap_or(if max - min <= 5.0 { 0.01 } else { 1.0 });
                        let val = cur_val.parse::<f64>().unwrap_or(min).clamp(min, max);
                        let frac = ((val - min) / (max - min)).clamp(0.0, 1.0) as f32;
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
                        let val_txt = format_slider_val(val, step);
                        let track_w = (eff_w * 0.30).clamp(110.0 * ps, 210.0 * ps);
                        let val_w = 54.0 * ps;
                        let track_x = r.x + r.w - track_w - val_w - 14.0 * ps;
                        let lbl_disp = text.ellipsize(
                            &prop.label,
                            (track_x - r.x - 24.0 * ps).max(60.0),
                            12.4 * ps,
                            false,
                        );
                        text.draw(
                            pm,
                            &lbl_disp,
                            r.x + 14.0 * ps,
                            r.y + r.h * 0.5 + 4.3 * ps,
                            12.4 * ps,
                            theme::text(),
                            false,
                        );
                        let track_h = 6.0 * ps;
                        let track_y = r.y + (r.h - track_h) * 0.5;
                        draw_slider_track(pm, ps, track_x, track_y, track_w, track_h, frac);
                        text.draw(
                            pm,
                            &val_txt,
                            track_x + track_w + 10.0 * ps,
                            r.y + r.h * 0.5 + 4.0 * ps,
                            11.5 * ps,
                            theme::text_muted(),
                            false,
                        );
                        let sl_local = RectF {
                            x: track_x,
                            y: r.y,
                            w: track_w,
                            h: r.h,
                        };
                        if list_top + r.y + r.h > list_top && list_top + r.y < list_top + list_h {
                            self.wpe_slider_rects.push((
                                prop.key.clone(),
                                RectF {
                                    x: list_x + track_x,
                                    y: list_top + r.y,
                                    w: track_w,
                                    h: r.h,
                                },
                                min,
                                max,
                                step,
                            ));
                        }
                        push_clipped_hit(
                            &mut self.hit_regions,
                            list_x,
                            list_top,
                            list_h,
                            sl_local,
                            SettingsHit::WpePropSlider(prop.key.clone()),
                        );
                    }
                    WpePropertyKind::Combo => {
                        let hit = SettingsHit::WpePropComboToggle(prop.key.clone());
                        let hov = self.hover.as_ref() == Some(&hit);
                        fill_rounded_rect(
                            pm,
                            r.x,
                            r.y,
                            r.w,
                            r.h,
                            11.0 * ps,
                            if hov {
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
                            if is_open_combo { 1.4 * ps } else { 1.0 * ps },
                            if is_open_combo {
                                theme::accent()
                            } else {
                                theme::border_subtle()
                            },
                        );
                        let cur_lbl = prop
                            .options
                            .iter()
                            .find(|(_, v)| v == cur_val)
                            .map(|(l, _)| l.as_str())
                            .unwrap_or(cur_val);
                        let btn_w = (eff_w * 0.36).clamp(130.0 * ps, 240.0 * ps);
                        let btn_h = 28.0 * ps;
                        let btn_x = r.x + r.w - btn_w - 10.0 * ps;
                        let btn_y = r.y + (r.h - btn_h) * 0.5;
                        let lbl_disp = text.ellipsize(
                            &prop.label,
                            (btn_x - r.x - 24.0 * ps).max(60.0),
                            12.4 * ps,
                            false,
                        );
                        text.draw(
                            pm,
                            &lbl_disp,
                            r.x + 14.0 * ps,
                            r.y + r.h * 0.5 + 4.3 * ps,
                            12.4 * ps,
                            theme::text(),
                            false,
                        );
                        fill_rounded_rect(
                            pm,
                            btn_x,
                            btn_y,
                            btn_w,
                            btn_h,
                            7.5 * ps,
                            theme::card_bg(),
                        );
                        stroke_rounded_rect(
                            pm,
                            btn_x,
                            btn_y,
                            btn_w,
                            btn_h,
                            7.5 * ps,
                            1.0 * ps,
                            if is_open_combo {
                                theme::accent()
                            } else {
                                theme::border()
                            },
                        );
                        let arrow = if is_open_combo { "▴" } else { "▾" };
                        let val_disp = text.ellipsize(cur_lbl, btn_w - 28.0 * ps, 11.2 * ps, false);
                        text.draw(
                            pm,
                            &val_disp,
                            btn_x + 10.0 * ps,
                            btn_y + btn_h * 0.5 + 3.9 * ps,
                            11.2 * ps,
                            theme::text(),
                            false,
                        );
                        text.draw(
                            pm,
                            arrow,
                            btn_x + btn_w - 18.0 * ps,
                            btn_y + btn_h * 0.5 + 3.9 * ps,
                            11.2 * ps,
                            theme::text_muted(),
                            false,
                        );
                        push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, r, hit);
                    }
                    WpePropertyKind::Color => {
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
                        let sw_sz = 20.0 * ps;
                        let sw_gap = 5.0 * ps;
                        let total_sw = (COLOR_PRESETS.len() + 1) as f32 * (sw_sz + sw_gap);
                        let cur_x_start = r.x + r.w - total_sw - 10.0 * ps;
                        let lbl_disp = text.ellipsize(
                            &prop.label,
                            (cur_x_start - r.x - 42.0 * ps).max(60.0),
                            12.4 * ps,
                            false,
                        );
                        text.draw(
                            pm,
                            &lbl_disp,
                            r.x + 14.0 * ps,
                            r.y + r.h * 0.5 + 4.3 * ps,
                            12.4 * ps,
                            theme::text(),
                            false,
                        );
                        // Live swatch
                        let cur_rgb =
                            wallpaper_engine::parse_color_rgb(cur_val).unwrap_or((128, 128, 128));
                        let mut sx = cur_x_start;
                        let sy = r.y + (r.h - sw_sz) * 0.5;
                        fill_rounded_rect(
                            pm,
                            sx - 28.0 * ps,
                            sy - 1.0 * ps,
                            sw_sz + 2.0 * ps,
                            sw_sz + 2.0 * ps,
                            6.0 * ps,
                            Color::from_rgba8(cur_rgb.0, cur_rgb.1, cur_rgb.2, 255),
                        );
                        stroke_rounded_rect(
                            pm,
                            sx - 28.0 * ps,
                            sy - 1.0 * ps,
                            sw_sz + 2.0 * ps,
                            sw_sz + 2.0 * ps,
                            6.0 * ps,
                            1.2 * ps,
                            theme::border(),
                        );
                        // Default swatch first
                        let def_r = RectF {
                            x: sx,
                            y: sy,
                            w: sw_sz,
                            h: sw_sz,
                        };
                        let def_rgb =
                            wallpaper_engine::parse_color_rgb(&prop.value).unwrap_or((0, 0, 0));
                        fill_rounded_rect(
                            pm,
                            def_r.x,
                            def_r.y,
                            def_r.w,
                            def_r.h,
                            sw_sz * 0.5,
                            Color::from_rgba8(def_rgb.0, def_rgb.1, def_rgb.2, 255),
                        );
                        stroke_rounded_rect(
                            pm,
                            def_r.x,
                            def_r.y,
                            def_r.w,
                            def_r.h,
                            sw_sz * 0.5,
                            if cur_val == prop.value {
                                1.8 * ps
                            } else {
                                1.0 * ps
                            },
                            if cur_val == prop.value {
                                theme::accent()
                            } else {
                                theme::border()
                            },
                        );
                        push_clipped_hit(
                            &mut self.hit_regions,
                            list_x,
                            list_top,
                            list_h,
                            def_r,
                            SettingsHit::WpePropColorPreset(prop.key.clone(), prop.value.clone()),
                        );
                        sx += sw_sz + sw_gap;
                        for &(cr, cg, cb) in COLOR_PRESETS {
                            let val_str = wallpaper_engine::format_color_float(cr, cg, cb);
                            let sr = RectF {
                                x: sx,
                                y: sy,
                                w: sw_sz,
                                h: sw_sz,
                            };
                            let active = cur_val == val_str;
                            fill_rounded_rect(
                                pm,
                                sr.x,
                                sr.y,
                                sr.w,
                                sr.h,
                                sw_sz * 0.5,
                                Color::from_rgba8(cr, cg, cb, 255),
                            );
                            stroke_rounded_rect(
                                pm,
                                sr.x,
                                sr.y,
                                sr.w,
                                sr.h,
                                sw_sz * 0.5,
                                if active { 1.8 * ps } else { 1.0 * ps },
                                if active {
                                    theme::accent()
                                } else {
                                    theme::border()
                                },
                            );
                            push_clipped_hit(
                                &mut self.hit_regions,
                                list_x,
                                list_top,
                                list_h,
                                sr,
                                SettingsHit::WpePropColorPreset(prop.key.clone(), val_str),
                            );
                            sx += sw_sz + sw_gap;
                        }
                    }
                    WpePropertyKind::Text => {
                        let editing = self
                            .wpe_editing_prop
                            .as_ref()
                            .filter(|(k, _)| k == &prop.key)
                            .map(|(_, draft)| draft.as_str());
                        let is_edit = editing.is_some();
                        let shown = editing.unwrap_or(cur_val);
                        fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 11.0 * ps, theme::surface());
                        stroke_rounded_rect(
                            pm,
                            r.x,
                            r.y,
                            r.w,
                            r.h,
                            11.0 * ps,
                            if is_edit { 1.5 * ps } else { 1.0 * ps },
                            if is_edit {
                                theme::accent()
                            } else {
                                theme::border_subtle()
                            },
                        );
                        let box_w = (eff_w * 0.42).clamp(140.0 * ps, 280.0 * ps);
                        let box_h = 28.0 * ps;
                        let box_x = r.x + r.w - box_w - 10.0 * ps;
                        let box_y = r.y + (r.h - box_h) * 0.5;
                        let lbl_disp = text.ellipsize(
                            &prop.label,
                            (box_x - r.x - 24.0 * ps).max(60.0),
                            12.4 * ps,
                            false,
                        );
                        text.draw(
                            pm,
                            &lbl_disp,
                            r.x + 14.0 * ps,
                            r.y + r.h * 0.5 + 4.3 * ps,
                            12.4 * ps,
                            theme::text(),
                            false,
                        );
                        let box_r = RectF {
                            x: box_x,
                            y: box_y,
                            w: box_w,
                            h: box_h,
                        };
                        fill_rounded_rect(
                            pm,
                            box_r.x,
                            box_r.y,
                            box_r.w,
                            box_r.h,
                            7.5 * ps,
                            theme::card_bg(),
                        );
                        stroke_rounded_rect(
                            pm,
                            box_r.x,
                            box_r.y,
                            box_r.w,
                            box_r.h,
                            7.5 * ps,
                            1.0 * ps,
                            if is_edit {
                                theme::accent()
                            } else {
                                theme::border()
                            },
                        );
                        let disp_txt = if shown.is_empty() && !is_edit {
                            tr("Пусто…", "Empty…").to_string()
                        } else if is_edit {
                            format!("{shown}|")
                        } else {
                            shown.to_string()
                        };
                        let vdisp = text.ellipsize(&disp_txt, box_w - 16.0 * ps, 11.2 * ps, false);
                        text.draw(
                            pm,
                            &vdisp,
                            box_x + 8.0 * ps,
                            box_y + box_h * 0.5 + 3.9 * ps,
                            11.2 * ps,
                            if shown.is_empty() && !is_edit {
                                theme::text_muted()
                            } else {
                                theme::text()
                            },
                            false,
                        );
                        push_clipped_hit(
                            &mut self.hit_regions,
                            list_x,
                            list_top,
                            list_h,
                            box_r,
                            SettingsHit::WpePropTextEdit(prop.key.clone()),
                        );
                    }
                }
            }
            y += row_h + gap;

            if is_open_combo {
                let dd_x = eff_w - (eff_w * 0.36).clamp(130.0 * ps, 240.0 * ps) - 10.0 * ps;
                let dd_w = (eff_w * 0.36).clamp(130.0 * ps, 240.0 * ps);
                let dd_h = prop.options.len() as f32 * 30.0 * ps;
                if y + dd_h >= -4.0 && y <= list_h + 4.0 {
                    fill_rounded_rect(
                        pm,
                        dd_x,
                        y - 2.0 * ps,
                        dd_w,
                        dd_h,
                        9.0 * ps,
                        theme::card_bg(),
                    );
                    stroke_rounded_rect(
                        pm,
                        dd_x,
                        y - 2.0 * ps,
                        dd_w,
                        dd_h,
                        9.0 * ps,
                        1.0 * ps,
                        theme::accent(),
                    );
                    for (oi, (olbl, oval)) in prop.options.iter().enumerate() {
                        let or = RectF {
                            x: dd_x + 3.0 * ps,
                            y: y - 2.0 * ps + oi as f32 * 30.0 * ps + 2.0 * ps,
                            w: dd_w - 6.0 * ps,
                            h: 26.0 * ps,
                        };
                        let active = cur_val == oval;
                        let hit = SettingsHit::WpePropComboPick(prop.key.clone(), oval.clone());
                        let hov = self.hover.as_ref() == Some(&hit);
                        if active || hov {
                            fill_rounded_rect(
                                pm,
                                or.x,
                                or.y,
                                or.w,
                                or.h,
                                6.0 * ps,
                                if active {
                                    theme::accent_soft()
                                } else {
                                    theme::surface_hover()
                                },
                            );
                        }
                        let odisp = text.ellipsize(olbl, or.w - 14.0 * ps, 11.2 * ps, active);
                        text.draw(
                            pm,
                            &odisp,
                            or.x + 8.0 * ps,
                            or.y + or.h * 0.5 + 3.8 * ps,
                            11.2 * ps,
                            if active {
                                theme::accent()
                            } else {
                                theme::text()
                            },
                            active,
                        );
                        push_clipped_hit(&mut self.hit_regions, list_x, list_top, list_h, or, hit);
                    }
                }
                y += dd_h + 6.0 * ps;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_search_input(
        &mut self,
        pm: &mut Pixmap,
        ps: f32,
        r: RectF,
        value: &str,
        placeholder: &str,
        focused: bool,
        list_x: f32,
        list_top: f32,
        list_h: f32,
        text: &mut TextRenderer,
    ) {
        fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 9.0 * ps, theme::card_bg());
        stroke_rounded_rect(
            pm,
            r.x,
            r.y,
            r.w,
            r.h,
            9.0 * ps,
            if focused { 1.4 * ps } else { 1.0 * ps },
            if focused {
                theme::accent()
            } else {
                theme::border()
            },
        );
        draw_search_icon(
            pm,
            r.x + 16.0 * ps,
            r.y + r.h * 0.5,
            5.8 * ps,
            if focused {
                theme::accent()
            } else {
                theme::text_muted()
            },
        );
        let max_tw = (r.w
            - if value.is_empty() {
                38.0 * ps
            } else {
                58.0 * ps
            })
        .max(40.0);
        let shown = if value.is_empty() {
            placeholder.to_string()
        } else if focused {
            format!("{value}|")
        } else {
            value.to_string()
        };
        let disp = text.ellipsize(&shown, max_tw, 11.5 * ps, false);
        text.draw(
            pm,
            &disp,
            r.x + 29.0 * ps,
            r.y + r.h * 0.5 + 3.9 * ps,
            11.5 * ps,
            if value.is_empty() {
                theme::text_muted()
            } else {
                theme::text()
            },
            false,
        );
        push_clipped_hit(
            &mut self.hit_regions,
            list_x,
            list_top,
            list_h,
            r,
            SettingsHit::WpeSearchBox,
        );
        if !value.is_empty() {
            let cr = 10.0 * ps;
            let cx = r.x + r.w - 15.0 * ps;
            let cy = r.y + r.h * 0.5;
            let crect = RectF {
                x: cx - cr,
                y: cy - cr,
                w: cr * 2.0,
                h: cr * 2.0,
            };
            draw_close_icon(pm, cx, cy, 3.6 * ps, 1.5 * ps, theme::text_muted());
            push_clipped_hit(
                &mut self.hit_regions,
                list_x,
                list_top,
                list_h,
                crect,
                SettingsHit::WpeSearchClear,
            );
        }
    }
}

pub fn slider_value_at_x(px: f32, rect: RectF, min: f64, max: f64, step: f64) -> f64 {
    let frac = ((px - rect.x) / rect.w.max(1.0)).clamp(0.0, 1.0) as f64;
    let raw = min + frac * (max - min);
    let snapped = if step > 0.0 {
        min + ((raw - min) / step).round() * step
    } else {
        raw
    };
    snapped.clamp(min, max)
}

pub fn format_slider_val(val: f64, step: f64) -> String {
    if step >= 1.0 {
        format!("{:.0}", val.round())
    } else if step >= 0.1 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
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
fn draw_slider_track(pm: &mut Pixmap, ps: f32, x: f32, y: f32, w: f32, h: f32, frac: f32) {
    let f = frac.clamp(0.0, 1.0);
    fill_rounded_rect(pm, x, y, w, h, h * 0.5, theme::card_bg());
    stroke_rounded_rect(pm, x, y, w, h, h * 0.5, 0.8 * ps, theme::border());
    let fill_w = (w * f).max(if f > 0.0 { h } else { 0.0 });
    if fill_w > 0.5 {
        fill_rounded_rect(pm, x, y, fill_w, h, h * 0.5, theme::accent());
    }
    let kx = x + w * f;
    let ky = y + h * 0.5;
    draw_circle(pm, kx, ky, 6.8 * ps, theme::accent_fg());
    stroke_rounded_rect(
        pm,
        kx - 6.8 * ps,
        ky - 6.8 * ps,
        13.6 * ps,
        13.6 * ps,
        6.8 * ps,
        1.4 * ps,
        theme::accent(),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    pm: &mut Pixmap,
    ps: f32,
    r: RectF,
    label: &str,
    active: bool,
    hov: bool,
    text: &mut TextRenderer,
    fs: f32,
) {
    let bg = if active {
        theme::accent()
    } else if hov {
        theme::surface_hover()
    } else {
        theme::card_bg()
    };
    fill_rounded_rect(pm, r.x, r.y, r.w, r.h, r.h * 0.5, bg);
    if !active {
        stroke_rounded_rect(pm, r.x, r.y, r.w, r.h, r.h * 0.5, 1.0 * ps, theme::border());
    }
    text.draw_centered(
        pm,
        label,
        r.x + r.w * 0.5,
        r.y + r.h * 0.5 + fs * 0.34,
        fs,
        if active {
            theme::accent_fg()
        } else {
            theme::text()
        },
        active,
    );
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
fn draw_compact_button(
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
        theme::card_bg()
    };
    fill_rounded_rect(pm, r.x, r.y, r.w, r.h, 8.0 * ps, bg);
    if !accent || (danger_hov && hov) {
        stroke_rounded_rect(
            pm,
            r.x,
            r.y,
            r.w,
            r.h,
            8.0 * ps,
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
    let disp = text.ellipsize(label, r.w - 12.0 * ps, 10.8 * ps, accent);
    text.draw_centered(
        pm,
        &disp,
        r.x + r.w * 0.5,
        r.y + r.h * 0.5 + 3.7 * ps,
        10.8 * ps,
        fg,
        accent,
    );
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
    use std::path::PathBuf;

    #[test]
    fn settings_renders_all_tabs() {
        let mut st = SettingsState::new();
        st.anim_progress = 1.0;
        let mut cfg = Config::default();
        let mut pm = Pixmap::new(1280, 800).unwrap();
        let mut text = TextRenderer::new();
        let mut thumbs = HashMap::new();

        // General tab
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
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
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::ShortcutRow(id) if id == "switcher_next")));
        st.start_recording("switcher_next".to_string());
        assert!(st.is_recording());
        assert!(st.cancel_recording());

        // Wallpapers tab -> Gallery view
        let mut fake_thumb = Pixmap::new(320, 180).unwrap();
        fake_thumb.fill(Color::from_rgba8(60, 110, 180, 255));
        thumbs.insert("3235505289".to_string(), fake_thumb);
        st.wpe_loaded = true;
        st.wpe_engine_cli_available = true;
        st.wpe_items = vec![
            WpeItem {
                id: "3235505289".into(),
                dir: PathBuf::from("/tmp/3235505289"),
                title: "Galactic Map".into(),
                kind: "web".into(),
                source: WpeItemSource::Workshop,
                preview_path: None,
                file_path: None,
                properties: vec![
                    WpeProperty {
                        key: "spin".into(),
                        label: "Map Spin".into(),
                        kind: WpePropertyKind::Bool,
                        value: "false".into(),
                        min: None,
                        max: None,
                        step: None,
                        options: Vec::new(),
                    },
                    WpeProperty {
                        key: "speed".into(),
                        label: "Speed".into(),
                        kind: WpePropertyKind::Slider,
                        value: "1.5".into(),
                        min: Some(0.0),
                        max: Some(4.0),
                        step: Some(0.5),
                        options: Vec::new(),
                    },
                    WpeProperty {
                        key: "theme".into(),
                        label: "Theme".into(),
                        kind: WpePropertyKind::Combo,
                        value: "default".into(),
                        min: None,
                        max: None,
                        step: None,
                        options: vec![
                            ("Default".into(), "default".into()),
                            ("Retro".into(), "retro".into()),
                        ],
                    },
                    WpeProperty {
                        key: "color".into(),
                        label: "Scheme Color".into(),
                        kind: WpePropertyKind::Color,
                        value: "0.2 0.4 0.8".into(),
                        min: None,
                        max: None,
                        step: None,
                        options: Vec::new(),
                    },
                    WpeProperty {
                        key: "caption".into(),
                        label: "Caption".into(),
                        kind: WpePropertyKind::Text,
                        value: "Hello".into(),
                        min: None,
                        max: None,
                        step: None,
                        options: Vec::new(),
                    },
                ],
            },
            WpeItem {
                id: "111".into(),
                dir: PathBuf::from("/tmp/111"),
                title: "Second".into(),
                kind: "scene".into(),
                source: WpeItemSource::Workshop,
                preview_path: None,
                file_path: None,
                properties: Vec::new(),
            },
            WpeItem {
                id: "222".into(),
                dir: PathBuf::from("/tmp/222"),
                title: "Third".into(),
                kind: "video".into(),
                source: WpeItemSource::Custom,
                preview_path: None,
                file_path: None,
                properties: Vec::new(),
            },
        ];
        cfg.wallpaper_engine.enabled = true;
        cfg.wallpaper_engine.bg = "3235505289".into();

        st.set_tab(SettingsTab::Wallpapers);
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSelectItem(id) if id == "3235505289")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeToggleSelectMode)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeToggleSelectItem(id) if id == "3235505289")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeOpenWorkshop)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeImportLocal)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSetRule { rule, action } if rule == "fullscreen" && *action == WpePlaybackAction::Pause)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSetRule { rule, action } if rule == "focused" && *action == WpePlaybackAction::KeepRunning)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSetFps(30))));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSetScaling(s) if s == "fill")));
        assert!(st.wpe_volume_rect.is_some());

        // Scroll down to expose card footer and verify inline delete confirmation hit
        st.wpe_confirm_delete = Some("3235505289".into());
        st.scroll_by(180.0);
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeConfirmDelete(id) if id == "3235505289")));
        st.scroll_y = 0.0;

        // Multi-select single toggle + Shift range select + batch delete confirmation hits
        st.toggle_wpe_select("3235505289", false);
        assert!(st.wpe_select_mode);
        assert!(st.wpe_selected_ids.contains("3235505289"));
        st.toggle_wpe_select("222", true);
        assert_eq!(st.wpe_selected_ids.len(), 3);
        assert!(st.wpe_selected_ids.contains("111"));
        assert!(st.wpe_selected_ids.contains("222"));
        st.toggle_wpe_select("111", false);
        assert_eq!(st.wpe_selected_ids.len(), 2);
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeSelectAllFiltered)));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeBatchDelete)));
        st.wpe_confirm_batch_delete = true;
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeConfirmBatchDelete)));
        st.clear_wpe_selection();
        assert!(!st.wpe_select_mode);
        assert!(st.wpe_selected_ids.is_empty());

        // Wallpapers tab -> Properties sub-view with open combo dropdown
        st.set_wpe_subview(WpeSubView::Properties);
        st.wpe_open_combo = Some("theme".into());
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, true);
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpeOpenItemWorkshop(id) if id == "3235505289")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpePropBool(k) if k == "spin")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpePropSlider(k) if k == "speed")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpePropComboPick(k, v) if k == "theme" && v == "retro")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpePropColorPreset(k, _) if k == "color")));
        assert!(st
            .hit_regions
            .iter()
            .any(|(_, h)| matches!(h, SettingsHit::WpePropTextEdit(k) if k == "caption")));
        assert!(!st.wpe_slider_rects.is_empty());

        let v = slider_value_at_x(
            150.0,
            RectF {
                x: 100.0,
                y: 0.0,
                w: 200.0,
                h: 20.0,
            },
            0.0,
            4.0,
            0.5,
        );
        assert!((v - 1.0).abs() < 1e-6);
        assert_eq!(format_slider_val(1.5, 0.5), "1.5");
        assert_eq!(format_slider_val(2.0, 1.0), "2");
    }

    #[test]
    fn settings_tabs_keep_fixed_bounds_and_partial_redraw_does_not_darken_backdrop() {
        let cfg = Config::default();
        let mut text = TextRenderer::new();
        let thumbs = HashMap::new();
        let mut st = SettingsState::new();
        st.anim_progress = 1.0;

        for (sw, sh) in [(1280.0, 800.0), (1920.0, 1080.0)] {
            st.set_tab(SettingsTab::General);
            let b_gen = st.modal_bounds(sw, sh, 1.0);
            st.set_tab(SettingsTab::Shortcuts);
            let b_sc = st.modal_bounds(sw, sh, 1.0);
            st.set_tab(SettingsTab::Wallpapers);
            let b_wp = st.modal_bounds(sw, sh, 1.0);
            assert_eq!(b_gen, b_sc);
            assert_eq!(b_gen, b_wp);
        }

        st.set_tab(SettingsTab::General);
        let mut pm = Pixmap::new(1280, 800).unwrap();
        st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, false);
        let (cx, cy, _, _) = st.partial_clear_bounds(1280.0, 800.0, 1.0);
        let (px, py, _, ph) = st.modal_bounds(1280.0, 800.0, 1.0);
        let corner_before = pm.pixel(cx as u32 + 1, cy as u32 + 1).unwrap();
        let shadow_before = pm.pixel(px as u32 - 6, (py + ph * 0.5) as u32).unwrap();

        for _ in 0..10 {
            st.render(&mut pm, 1.0, &mut text, &cfg, &thumbs, true);
        }

        let corner_after = pm.pixel(cx as u32 + 1, cy as u32 + 1).unwrap();
        let shadow_after = pm.pixel(px as u32 - 6, (py + ph * 0.5) as u32).unwrap();
        assert_eq!(corner_after, corner_before);
        assert_eq!(shadow_after, shadow_before);
    }
}
