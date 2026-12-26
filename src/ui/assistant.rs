use crate::ai::annotations::{parse_hex_color, AiHudState, AnnotationItem};
use crate::i18n::tr;
use crate::ui::draw::{
    draw_close_icon, draw_shadow_rounded_rect, fill_rounded_rect, stroke_rounded_rect, theme,
    TextRenderer,
};
use crate::ui::overview::RectF;
use tiny_skia::{
    Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiPromptHit {
    Drag,
    Expand,
    Input,
    Send,
    Stop,
    Mic,
    NewChat,
    Close,
}

fn ai_card_bg() -> Color {
    let d = theme::dock_bg();
    Color::from_rgba8(
        (d.red() * 255.0).round() as u8,
        (d.green() * 255.0).round() as u8,
        (d.blue() * 255.0).round() as u8,
        248,
    )
}

/// Wraps prompt text cleanly across lines while preserving spaces and explicit newlines.
/// Never truncates with ellipsis.
pub fn wrap_prompt_lines(text: &mut TextRenderer, input: &str, max_w: f32, fs: f32) -> Vec<String> {
    let limit = max_w.max(24.0);
    let mut lines: Vec<String> = Vec::new();
    for para in input.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut tokens: Vec<&str> = Vec::new();
        let mut start = 0usize;
        let mut iter = para.char_indices();
        if let Some((_, first)) = iter.next() {
            let mut in_ws = first.is_whitespace();
            for (idx, ch) in iter {
                let ws = ch.is_whitespace();
                if ws != in_ws {
                    tokens.push(&para[start..idx]);
                    start = idx;
                    in_ws = ws;
                }
            }
            tokens.push(&para[start..]);
        }

        let mut cur = String::new();
        for tok in tokens {
            let cand = format!("{cur}{tok}");
            if text.measure(&cand, fs, false) <= limit {
                cur = cand;
                continue;
            }
            if !cur.is_empty() {
                lines.push(cur);
                cur = String::new();
            }
            if text.measure(tok, fs, false) <= limit {
                cur.push_str(tok);
            } else {
                for ch in tok.chars() {
                    let mut next = cur.clone();
                    next.push(ch);
                    if !cur.is_empty() && text.measure(&next, fs, false) > limit {
                        lines.push(cur);
                        cur = String::new();
                    }
                    cur.push(ch);
                }
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn wrap_reply_lines(text: &mut TextRenderer, input: &str, max_w: f32, fs: f32) -> Vec<String> {
    wrap_prompt_lines(text, input, max_w, fs)
        .into_iter()
        .map(|l| l.trim_start().to_string())
        .collect()
}

fn short_status_label(hud: &AiHudState) -> String {
    if hud.wake_active {
        tr("Слушаю…", "Listening…").to_string()
    } else if hud.busy {
        let st = hud.status_line.trim();
        if !st.is_empty() {
            st.to_string()
        } else {
            tr("Думаю…", "Thinking…").to_string()
        }
    } else {
        hud.status_line.trim().to_string()
    }
}

/// Computes `(width, height)` in logical px for the ultra-compact `tiny-skia` AI window (or `24px` pill).
/// No chat history is rendered — only header, optional compact latest reply (<= 76px), and full input.
pub fn compute_ai_prompt_size(
    text: &mut TextRenderer,
    hud: &AiHudState,
    out_w: u32,
    out_h: u32,
) -> (u32, u32) {
    if !hud.prompt_open {
        let label = short_status_label(hud);
        if label.is_empty() {
            return (38, 24);
        }
        let tw = text.measure(&label, 10.5, true);
        let w = ((tw + 44.0).ceil() as u32)
            .clamp(68, 176)
            .min(out_w.saturating_sub(16).max(68));
        return (w, 24);
    }

    let bar_w = 268u32.min(out_w.saturating_sub(16)).max(220);
    let hdr_h = 24.0f32;
    let reply = hud.latest_reply.trim();
    let reply_h = if !reply.is_empty() {
        let lines = wrap_reply_lines(text, reply, (bar_w as f32 - 24.0).max(100.0), 10.5);
        let raw_h = lines.len().max(1) as f32 * 14.0 + 10.0;
        raw_h.clamp(24.0, 76.0) + 1.0 // 1px divider
    } else {
        0.0
    };

    let input_iw = (bar_w as f32 - 46.0).max(100.0);
    let input_lines = if hud.prompt_text.is_empty() {
        1
    } else {
        wrap_prompt_lines(text, &hud.prompt_text, input_iw, 11.0).len()
    };
    let input_h = (input_lines as f32 * 15.0 + 15.0).clamp(30.0, 88.0);
    let max_h = out_h.saturating_sub(16).max(58) as f32;
    let total_h = (4.0 + hdr_h + 1.0 + reply_h + input_h).min(max_h).ceil() as u32;
    (bar_w, total_h)
}

/// Renders the 100% click-through full-screen AI overlay (drawings & AI cursor ONLY).
pub fn render_ai_overlay(
    pixmap: &mut Pixmap,
    scale: f32,
    text: &mut TextRenderer,
    hud: &AiHudState,
    _hud_text_enabled: bool,
) {
    pixmap.fill(Color::TRANSPARENT);
    let s = scale.max(1.0);
    let default_col = theme::accent();

    for item in &hud.annotations {
        match item {
            AnnotationItem::Highlight {
                x,
                y,
                w,
                h,
                color,
                label,
            } => {
                let col = parse_hex_color(color.as_deref(), default_col);
                let fill = Color::from_rgba8(
                    (col.red() * 255.0) as u8,
                    (col.green() * 255.0) as u8,
                    (col.blue() * 255.0) as u8,
                    48,
                );
                let rx = *x * s;
                let ry = *y * s;
                let rw = (*w * s).max(4.0);
                let rh = (*h * s).max(4.0);
                fill_rounded_rect(pixmap, rx, ry, rw, rh, 10.0 * s, fill);
                stroke_rounded_rect(pixmap, rx, ry, rw, rh, 10.0 * s, 2.8 * s, col);
                if let Some(lbl) = label.as_deref().filter(|l| !l.trim().is_empty()) {
                    draw_label_pill(pixmap, text, lbl, rx, (ry - 26.0 * s).max(6.0 * s), s, col);
                }
            }
            AnnotationItem::Underline {
                x1,
                y1,
                x2,
                y2,
                color,
                thickness,
            } => {
                let col = parse_hex_color(color.as_deref(), Color::from_rgba8(255, 204, 62, 255));
                draw_line(
                    pixmap,
                    *x1 * s,
                    *y1 * s,
                    *x2 * s,
                    *y2 * s,
                    (*thickness * s).max(2.0),
                    col,
                );
            }
            AnnotationItem::Arrow {
                x1,
                y1,
                x2,
                y2,
                color,
                label,
            } => {
                let col = parse_hex_color(color.as_deref(), default_col);
                let (ax, ay, bx, by) = (*x1 * s, *y1 * s, *x2 * s, *y2 * s);
                draw_line(pixmap, ax, ay, bx, by, 3.2 * s, col);
                let ang = (by - ay).atan2(bx - ax);
                let head = 13.0 * s;
                let mut pb = PathBuilder::new();
                pb.move_to(bx, by);
                pb.line_to(
                    bx - head * (ang - 0.45).cos(),
                    by - head * (ang - 0.45).sin(),
                );
                pb.line_to(
                    bx - head * (ang + 0.45).cos(),
                    by - head * (ang + 0.45).sin(),
                );
                pb.close();
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(col);
                    paint.anti_alias = true;
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                if let Some(lbl) = label.as_deref().filter(|l| !l.trim().is_empty()) {
                    draw_label_pill(pixmap, text, lbl, ax, (ay - 26.0 * s).max(6.0 * s), s, col);
                }
            }
            AnnotationItem::Circle {
                cx,
                cy,
                r,
                color,
                label,
            } => {
                let col = parse_hex_color(color.as_deref(), default_col);
                let mut pb = PathBuilder::new();
                pb.push_circle(*cx * s, *cy * s, (*r * s).max(6.0));
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(Color::from_rgba8(
                        (col.red() * 255.0) as u8,
                        (col.green() * 255.0) as u8,
                        (col.blue() * 255.0) as u8,
                        38,
                    ));
                    paint.anti_alias = true;
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                    paint.set_color(col);
                    let stroke = Stroke {
                        width: 3.0 * s,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
                if let Some(lbl) = label.as_deref().filter(|l| !l.trim().is_empty()) {
                    draw_label_pill(
                        pixmap,
                        text,
                        lbl,
                        (*cx - *r) * s,
                        ((*cy - *r) * s - 28.0 * s).max(6.0 * s),
                        s,
                        col,
                    );
                }
            }
            AnnotationItem::Path {
                points,
                color,
                thickness,
            } => {
                if points.len() >= 2 {
                    let col = parse_hex_color(color.as_deref(), default_col);
                    let mut pb = PathBuilder::new();
                    pb.move_to(points[0].0 * s, points[0].1 * s);
                    for p in &points[1..] {
                        pb.line_to(p.0 * s, p.1 * s);
                    }
                    if let Some(path) = pb.finish() {
                        let mut paint = Paint::default();
                        paint.set_color(col);
                        paint.anti_alias = true;
                        let stroke = Stroke {
                            width: (*thickness * s).max(2.0),
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
            AnnotationItem::Text {
                x,
                y,
                text: note,
                color,
                size,
            } => {
                let col = parse_hex_color(color.as_deref(), theme::text());
                let fs = (*size * s).clamp(11.0 * s, 32.0 * s);
                let pad_x = 12.0 * s;
                let pad_y = 7.0 * s;
                let tw = text.measure(note, fs, true);
                let rx = *x * s;
                let ry = *y * s;
                let rw = tw + pad_x * 2.0;
                let rh = fs + pad_y * 2.0;
                draw_shadow_rounded_rect(pixmap, rx, ry, rw, rh, 10.0 * s, 3);
                fill_rounded_rect(pixmap, rx, ry, rw, rh, 10.0 * s, theme::dock_bg());
                stroke_rounded_rect(pixmap, rx, ry, rw, rh, 10.0 * s, 1.3 * s, col);
                text.draw(
                    pixmap,
                    note,
                    rx + pad_x,
                    ry + pad_y + fs * 0.84,
                    fs,
                    col,
                    true,
                );
            }
        }
    }

    if hud.ai_cursor.visible {
        let cx = hud.ai_cursor.x * s;
        let cy = hud.ai_cursor.y * s;
        let col = theme::accent();
        if hud.ai_cursor.clicking {
            let mut pb = PathBuilder::new();
            pb.push_circle(cx, cy, 18.0 * s);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(theme::accent_alpha(70));
                paint.anti_alias = true;
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                paint.set_color(col);
                let stroke = Stroke {
                    width: 2.0 * s,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        let mut pb = PathBuilder::new();
        pb.move_to(cx, cy);
        pb.line_to(cx, cy + 20.0 * s);
        pb.line_to(cx + 6.0 * s, cy + 15.0 * s);
        pb.line_to(cx + 14.0 * s, cy + 14.0 * s);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col);
            paint.anti_alias = true;
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
            paint.set_color(Color::WHITE);
            let stroke = Stroke {
                width: 1.5 * s,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        let tag = if hud.ai_cursor.label.is_empty() {
            "AI"
        } else {
            &hud.ai_cursor.label
        };
        draw_label_pill(
            pixmap,
            text,
            tag,
            cx + 16.0 * s,
            cy + 12.0 * s,
            s * 0.85,
            col,
        );
    }
}

/// Renders the ultra-compact `tiny-skia` AI bar (or `24px` collapsed mic pill when closed).
/// Conversation history lives strictly inside OpenCode's session and is never shown here.
pub fn render_ai_prompt_bar(
    pixmap: &mut Pixmap,
    scale: f32,
    text: &mut TextRenderer,
    hud: &mut AiHudState,
    hover: Option<AiPromptHit>,
) -> Vec<(RectF, AiPromptHit)> {
    let mut hits = Vec::new();
    pixmap.fill(Color::TRANSPARENT);
    let s = scale.max(1.0);
    let w = pixmap.width() as f32;
    let h = pixmap.height() as f32;

    if !hud.prompt_open {
        let pad = 1.5 * s;
        let r = (h - pad * 2.0) * 0.5;
        draw_shadow_rounded_rect(pixmap, pad, pad, w - pad * 2.0, h - pad * 2.0, r, 1);
        fill_rounded_rect(
            pixmap,
            pad,
            pad,
            w - pad * 2.0,
            h - pad * 2.0,
            r,
            if hover == Some(AiPromptHit::Expand) {
                theme::surface_hover()
            } else {
                ai_card_bg()
            },
        );
        stroke_rounded_rect(
            pixmap,
            pad,
            pad,
            w - pad * 2.0,
            h - pad * 2.0,
            r,
            1.0 * s,
            if hud.busy || hud.wake_active {
                theme::accent()
            } else {
                theme::border()
            },
        );
        let grip_col = if hover == Some(AiPromptHit::Drag) {
            theme::text()
        } else {
            theme::text_muted()
        };
        let dot_col = if hud.wake_active {
            Color::from_rgba8(64, 212, 134, 255)
        } else if hud.busy {
            theme::accent()
        } else if hud.listening {
            Color::from_rgba8(64, 212, 134, 230)
        } else {
            theme::text_muted()
        };
        let lbl = short_status_label(hud);
        if lbl.is_empty() {
            draw_drag_grip(pixmap, pad + 10.0 * s, h * 0.5, 2.5 * s, 0.9 * s, grip_col);
            hits.push((
                RectF {
                    x: 0.0,
                    y: 0.0,
                    w: 17.0 * s,
                    h,
                },
                AiPromptHit::Drag,
            ));
            draw_dot(pixmap, pad + 24.5 * s, h * 0.5, 3.2 * s, dot_col);
            hits.push((
                RectF {
                    x: 17.0 * s,
                    y: 0.0,
                    w: (w - 17.0 * s).max(16.0),
                    h,
                },
                AiPromptHit::Expand,
            ));
        } else {
            draw_drag_grip(pixmap, pad + 9.0 * s, h * 0.5, 2.5 * s, 0.9 * s, grip_col);
            hits.push((
                RectF {
                    x: 0.0,
                    y: 0.0,
                    w: 20.0 * s,
                    h,
                },
                AiPromptHit::Drag,
            ));
            draw_dot(pixmap, pad + 20.0 * s, h * 0.5, 3.0 * s, dot_col);
            let fs = 10.2 * s;
            let disp = text.ellipsize(&lbl, (w - pad * 2.0 - 36.0 * s).max(36.0), fs, true);
            text.draw(
                pixmap,
                &disp,
                pad + 27.0 * s,
                h * 0.5 + 3.4 * s,
                fs,
                theme::text(),
                true,
            );
            hits.push((
                RectF {
                    x: 20.0 * s,
                    y: 0.0,
                    w: (w - 20.0 * s).max(20.0),
                    h,
                },
                AiPromptHit::Expand,
            ));
        }
        return hits;
    }

    // Expanded ultra-compact card (268px wide, NO chat history)
    let pad = 2.0 * s;
    let r = 10.0 * s;
    draw_shadow_rounded_rect(pixmap, pad, pad, w - pad * 2.0, h - pad * 2.0, r, 2);
    fill_rounded_rect(
        pixmap,
        pad,
        pad,
        w - pad * 2.0,
        h - pad * 2.0,
        r,
        ai_card_bg(),
    );
    stroke_rounded_rect(
        pixmap,
        pad,
        pad,
        w - pad * 2.0,
        h - pad * 2.0,
        r,
        1.1 * s,
        if hud.busy || hud.wake_active || hud.prompt_keyboard_focused {
            theme::accent()
        } else {
            theme::border()
        },
    );

    // 1. Compact Header (24px): [⠿] • [status] [MIC] [↺] [×]
    let hdr_h = 24.0 * s;
    let btn_h = 18.0 * s;
    let by = pad + (hdr_h - btn_h) * 0.5;
    let mut rx = w - pad - 4.0 * s;

    rx -= btn_h;
    let close_r = RectF {
        x: rx,
        y: by,
        w: btn_h,
        h: btn_h,
    };
    fill_rounded_rect(
        pixmap,
        close_r.x,
        close_r.y,
        close_r.w,
        close_r.h,
        btn_h * 0.5,
        if hover == Some(AiPromptHit::Close) {
            theme::danger()
        } else {
            theme::surface()
        },
    );
    draw_close_icon(
        pixmap,
        close_r.x + btn_h * 0.5,
        close_r.y + btn_h * 0.5,
        2.8 * s,
        1.3 * s,
        if hover == Some(AiPromptHit::Close) {
            theme::danger_fg()
        } else {
            theme::text()
        },
    );
    hits.push((close_r, AiPromptHit::Close));

    let reset_w = 18.0 * s;
    rx -= reset_w + 3.0 * s;
    let reset_r = RectF {
        x: rx,
        y: by,
        w: reset_w,
        h: btn_h,
    };
    fill_rounded_rect(
        pixmap,
        reset_r.x,
        reset_r.y,
        reset_r.w,
        reset_r.h,
        btn_h * 0.5,
        if hover == Some(AiPromptHit::NewChat) {
            theme::surface_hover()
        } else {
            theme::surface()
        },
    );
    text.draw_centered(
        pixmap,
        "↺",
        reset_r.x + reset_w * 0.5,
        reset_r.y + btn_h * 0.5 + 3.2 * s,
        9.4 * s,
        theme::text_muted(),
        true,
    );
    hits.push((reset_r, AiPromptHit::NewChat));

    let mic_w = 18.0 * s;
    rx -= mic_w + 3.0 * s;
    let mic_r = RectF {
        x: rx,
        y: by,
        w: mic_w,
        h: btn_h,
    };
    fill_rounded_rect(
        pixmap,
        mic_r.x,
        mic_r.y,
        mic_r.w,
        mic_r.h,
        btn_h * 0.5,
        if hud.listening {
            Color::from_rgba8(64, 212, 134, 225)
        } else if hover == Some(AiPromptHit::Mic) {
            theme::surface_hover()
        } else {
            theme::surface()
        },
    );
    let mic_fg = if hud.listening {
        Color::from_rgba8(12, 24, 18, 255)
    } else if hover == Some(AiPromptHit::Mic) {
        theme::text()
    } else {
        theme::text_muted()
    };
    draw_mic_icon(
        pixmap,
        mic_r.x + mic_w * 0.5,
        mic_r.y + btn_h * 0.5,
        s,
        mic_fg,
        !hud.listening,
    );
    hits.push((mic_r, AiPromptHit::Mic));

    let grip_col = if hover == Some(AiPromptHit::Drag) {
        theme::text()
    } else {
        theme::text_muted()
    };
    let hdr_cy = pad + hdr_h * 0.5;
    draw_drag_grip(pixmap, pad + 9.0 * s, hdr_cy, 2.5 * s, 0.9 * s, grip_col);
    let dot_col = if hud.wake_active {
        Color::from_rgba8(64, 212, 134, 255)
    } else if hud.busy {
        theme::accent()
    } else if hud.listening {
        Color::from_rgba8(64, 212, 134, 230)
    } else {
        theme::text_muted()
    };
    draw_dot(pixmap, pad + 20.0 * s, hdr_cy, 3.0 * s, dot_col);
    let st_lbl = short_status_label(hud);
    if !st_lbl.is_empty() {
        let st_max = (rx - (pad + 27.0 * s) - 4.0 * s).max(32.0);
        let st_disp = text.ellipsize(&st_lbl, st_max, 9.6 * s, true);
        text.draw(
            pixmap,
            &st_disp,
            pad + 27.0 * s,
            hdr_cy + 3.2 * s,
            9.6 * s,
            theme::text(),
            true,
        );
    }
    hits.push((
        RectF {
            x: pad,
            y: pad,
            w: (rx - pad - 3.0 * s).max(36.0),
            h: hdr_h,
        },
        AiPromptHit::Drag,
    ));

    let div1_y = pad + hdr_h;
    draw_h_divider(pixmap, pad + 6.0 * s, div1_y, w - pad * 2.0 - 12.0 * s);

    // Input row height at bottom
    let input_iw = (w - pad * 2.0 - 40.0 * s).max(90.0);
    let input_fs = 11.0 * s;
    let input_lines = if hud.prompt_text.is_empty() {
        vec![String::new()]
    } else {
        wrap_prompt_lines(text, &hud.prompt_text, input_iw, input_fs)
    };
    let input_h =
        ((input_lines.len().max(1) as f32 * 15.0 * s) + 15.0 * s).clamp(30.0 * s, 88.0 * s);
    let input_top = h - pad - input_h;

    // 2. Optional compact latest reply only (no conversation history!)
    let reply_top = div1_y + 1.0;
    let reply_h = (input_top - reply_top - 1.0).max(0.0);
    let reply = hud.latest_reply.trim();
    if reply_h >= 16.0 * s && !reply.is_empty() {
        let rx_box = pad + 8.0 * s;
        let rw_box = (w - pad * 2.0 - 16.0 * s).max(60.0);
        let rfs = 10.5 * s;
        let r_lh = 14.0 * s;
        let lines = wrap_reply_lines(text, reply, (rw_box - 6.0 * s).max(40.0), rfs);
        let total_h = lines.len().max(1) as f32 * r_lh + 10.0 * s;
        hud.max_reply_scroll_y = (total_h - reply_h).max(0.0);
        hud.reply_scroll_y = hud.reply_scroll_y.clamp(0.0, hud.max_reply_scroll_y);

        if let Some(mut rpm) = Pixmap::new(
            rw_box.ceil().max(1.0) as u32,
            reply_h.ceil().max(1.0) as u32,
        ) {
            let col = if hud.latest_reply_is_error {
                theme::danger()
            } else {
                theme::text()
            };
            let mut cy = 5.0 * s - hud.reply_scroll_y;
            for line in lines {
                if cy + r_lh >= 0.0 && cy <= reply_h {
                    text.draw(&mut rpm, &line, 0.0, cy + 10.0 * s, rfs, col, false);
                }
                cy += r_lh;
            }
            pixmap.draw_pixmap(
                rx_box.round() as i32,
                reply_top.round() as i32,
                rpm.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }

        if hud.max_reply_scroll_y > 1.0 {
            let tw = 2.5 * s;
            let tx = w - pad - tw - 2.5 * s;
            let thumb_h = ((reply_h / total_h.max(1.0)) * reply_h).clamp(14.0 * s, reply_h * 0.8);
            let thumb_y =
                reply_top + (hud.reply_scroll_y / hud.max_reply_scroll_y) * (reply_h - thumb_h);
            fill_rounded_rect(
                pixmap,
                tx,
                thumb_y,
                tw,
                thumb_h,
                tw * 0.5,
                theme::text_muted(),
            );
        }

        draw_h_divider(
            pixmap,
            pad + 6.0 * s,
            input_top - 1.0,
            w - pad * 2.0 - 12.0 * s,
        );
    } else {
        hud.max_reply_scroll_y = 0.0;
        hud.reply_scroll_y = 0.0;
    }

    // 3. Compact full multiline input row + 22×22 Send/Stop button
    let send_sz = 22.0 * s;
    let send_r = RectF {
        x: w - pad - 5.0 * s - send_sz,
        y: input_top + (input_h - send_sz) * 0.5,
        w: send_sz,
        h: send_sz,
    };
    let (btn_lbl, btn_hit, btn_bg, btn_fg) = if hud.busy {
        ("■", AiPromptHit::Stop, theme::danger(), theme::danger_fg())
    } else {
        ("→", AiPromptHit::Send, theme::accent(), theme::accent_fg())
    };
    fill_rounded_rect(
        pixmap,
        send_r.x,
        send_r.y,
        send_r.w,
        send_r.h,
        send_sz * 0.5,
        btn_bg,
    );
    text.draw_centered(
        pixmap,
        btn_lbl,
        send_r.x + send_sz * 0.5,
        send_r.y + send_sz * 0.5 + 3.4 * s,
        10.2 * s,
        btn_fg,
        true,
    );
    hits.push((send_r, btn_hit));

    let ix = pad + 9.0 * s;
    let line_h = 15.0 * s;
    let avail_h = (input_h - 10.0 * s).max(15.0 * s);
    let max_vis = ((avail_h / line_h).floor().max(1.0)) as usize;
    let skip = input_lines.len().saturating_sub(max_vis);
    let vis_lines = &input_lines[skip..];

    if hud.prompt_text.is_empty() {
        if hud.prompt_keyboard_focused && hud.caret_visible {
            fill_rect_raw(
                pixmap,
                ix,
                input_top + (input_h - 13.0 * s) * 0.5,
                1.3 * s,
                13.0 * s,
                theme::accent(),
            );
        }
        let ph_text = tr("Спросите…", "Ask…");
        text.draw(
            pixmap,
            ph_text,
            ix + 3.0 * s,
            input_top + (input_h * 0.5) + 3.8 * s,
            input_fs,
            theme::text_muted(),
            false,
        );
    } else {
        let mut ly = input_top + (input_h - vis_lines.len() as f32 * line_h) * 0.5;
        for (idx, line) in vis_lines.iter().enumerate() {
            if hud.prompt_all_selected && !line.is_empty() {
                let tw = text.measure(line, input_fs, false);
                fill_rect_raw(
                    pixmap,
                    ix - 1.0 * s,
                    ly + 1.0 * s,
                    tw + 2.0 * s,
                    line_h - 1.0 * s,
                    theme::accent_alpha(95),
                );
            }
            text.draw(
                pixmap,
                line,
                ix,
                ly + 11.2 * s,
                input_fs,
                theme::text(),
                false,
            );
            if hud.prompt_keyboard_focused
                && hud.caret_visible
                && !hud.prompt_all_selected
                && idx + 1 == vis_lines.len()
            {
                let tw = text.measure(line, input_fs, false);
                fill_rect_raw(
                    pixmap,
                    ix + tw + 1.0 * s,
                    ly + 1.5 * s,
                    1.3 * s,
                    12.0 * s,
                    theme::accent(),
                );
            }
            ly += line_h;
        }
    }
    hits.push((
        RectF {
            x: pad,
            y: input_top,
            w: (send_r.x - pad - 4.0 * s).max(50.0),
            h: input_h,
        },
        AiPromptHit::Input,
    ));

    hits
}

fn fill_rect_raw(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let mut paint = Paint::default();
    paint.set_color(color);
    if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

fn draw_dot(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn draw_h_divider(pixmap: &mut Pixmap, x: f32, y: f32, w: f32) {
    fill_rect_raw(pixmap, x, y, w, 1.0, theme::border_subtle());
}

fn draw_mic_icon(pixmap: &mut Pixmap, cx: f32, cy: f32, s: f32, color: Color, muted: bool) {
    // Capsule (4.0 * s × 6.6 * s, radius 2.0 * s)
    let cap_w = 4.0 * s;
    let cap_h = 6.4 * s;
    fill_rounded_rect(
        pixmap,
        cx - cap_w * 0.5,
        cy - 4.7 * s,
        cap_w,
        cap_h,
        cap_w * 0.5,
        color,
    );

    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: 1.2 * s,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };

    // U-shaped cradle arc
    let arc_r = 3.5 * s;
    let arc_cy = cy - 0.5 * s;
    let mut pb = PathBuilder::new();
    let steps = 12;
    for i in 0..=steps {
        let ang = std::f32::consts::PI * (i as f32 / steps as f32);
        let px = cx - arc_r * ang.cos();
        let py = arc_cy + arc_r * ang.sin();
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    if let Some(p) = pb.finish() {
        pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }

    // Short stem + horizontal base
    let mut stem = PathBuilder::new();
    stem.move_to(cx, arc_cy + arc_r);
    stem.line_to(cx, cy + 5.0 * s);
    stem.move_to(cx - 2.1 * s, cy + 5.0 * s);
    stem.line_to(cx + 2.1 * s, cy + 5.0 * s);
    if let Some(p) = stem.finish() {
        pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }

    // Diagonal slash when muted
    if muted {
        let mut slash = PathBuilder::new();
        slash.move_to(cx - 4.2 * s, cy + 4.4 * s);
        slash.line_to(cx + 4.2 * s, cy - 4.4 * s);
        if let Some(p) = slash.finish() {
            let slash_stroke = Stroke {
                width: 1.3 * s,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&p, &paint, &slash_stroke, Transform::identity(), None);
        }
    }
}

fn draw_drag_grip(pixmap: &mut Pixmap, cx: f32, cy: f32, spacing: f32, r: f32, color: Color) {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    for ry in -1..=1 {
        for rx in [-0.5f32, 0.5f32] {
            let mut pb = PathBuilder::new();
            pb.push_circle(cx + rx * spacing, cy + ry as f32 * spacing, r);
            if let Some(path) = pb.finish() {
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}

fn draw_line(pixmap: &mut Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y1);
    pb.line_to(x2, y2);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_label_pill(
    pixmap: &mut Pixmap,
    text: &mut TextRenderer,
    label: &str,
    x: f32,
    y: f32,
    s: f32,
    color: Color,
) {
    let fs = 11.5 * s;
    let pw = text.measure(label, fs, true) + 14.0 * s;
    let ph = 20.0 * s;
    fill_rounded_rect(pixmap, x, y, pw, ph, ph * 0.5, color);
    text.draw_centered(
        pixmap,
        label,
        x + pw * 0.5,
        y + ph * 0.5 + 3.8 * s,
        fs,
        Color::from_rgba8(14, 18, 24, 255),
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_ultra_compact_skia_pill_and_card() {
        let mut text = TextRenderer::new();

        // Collapsed micro-pill (24px tall)
        let mut pill_hud = AiHudState {
            listening: true,
            prompt_open: false,
            ..Default::default()
        };
        let (pw, ph) = compute_ai_prompt_size(&mut text, &pill_hud, 1280, 800);
        assert_eq!((pw, ph), (38, 24));
        let lbl = short_status_label(&pill_hud);
        assert!(lbl.is_empty());
        let mut pill_pm = Pixmap::new(pw, ph).unwrap();
        let pill_hits = render_ai_prompt_bar(&mut pill_pm, 1.0, &mut text, &mut pill_hud, None);
        assert!(pill_hits.iter().any(|(_, h)| *h == AiPromptHit::Drag));
        assert!(pill_hits.iter().any(|(_, h)| *h == AiPromptHit::Expand));

        // Ultra-compact open card (268px wide, NO chat history)
        let mut open_hud = AiHudState {
            prompt_open: true,
            prompt_keyboard_focused: true,
            listening: true,
            caret_visible: true,
            latest_reply: "Готово.".to_string(),
            ..Default::default()
        };
        let (ow, oh) = compute_ai_prompt_size(&mut text, &open_hud, 1280, 800);
        assert_eq!(ow, 268);
        assert!(oh <= 120, "compact AI bar too tall: {oh}px");
        let mut open_pm = Pixmap::new(ow, oh).unwrap();
        let hits = render_ai_prompt_bar(&mut open_pm, 1.0, &mut text, &mut open_hud, None);
        assert!(hits.iter().any(|(_, h)| *h == AiPromptHit::Drag));
        assert!(hits.iter().any(|(_, h)| *h == AiPromptHit::Mic));
        assert!(hits.iter().any(|(_, h)| *h == AiPromptHit::NewChat));
        assert!(hits.iter().any(|(_, h)| *h == AiPromptHit::Close));
        assert!(hits.iter().any(|(_, h)| *h == AiPromptHit::Send));

        // Overlay draws only annotations/cursor
        let mut ov = Pixmap::new(320, 200).unwrap();
        render_ai_overlay(&mut ov, 1.0, &mut text, &open_hud, true);
        assert!(ov.data().iter().all(|&b| b == 0));
    }

    #[test]
    fn prompt_wraps_full_text_without_ellipsis() {
        let mut text = TextRenderer::new();
        let long = "Пожалуйста открой браузер Brave, перейди в настройки системы и покажи стрелкой где менять тему оформления ";
        let lines = wrap_prompt_lines(&mut text, long, 222.0, 11.0);
        assert!(lines.len() >= 2);
        let rejoined: String = lines.concat();
        assert!(!rejoined.contains('…'));
        assert!(rejoined.ends_with(' '));
    }
}
