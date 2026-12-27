use crate::hub::model::{ConfirmState, HitMap, PromptKind, PromptState, host_visual};
use crate::hub::state::HubController;
use crate::protocol::collapse_ws;
use crate::theme::{self as T, ActionBtn};
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Dim rendered backdrop behind floating modals while preserving `Color::Reset` Kitty transparency.
fn dim_buffer(buf: &mut Buffer, area: Rect) {
    let clipped = area.intersection(buf.area);
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            let cell = &mut buf[(x, y)];
            if cell.fg != Color::Reset {
                let t = if cell
                    .symbol()
                    .chars()
                    .next()
                    .is_some_and(T::is_surface_cap_glyph)
                {
                    0.38
                } else {
                    0.34
                };
                cell.set_fg(T::mix_rgb(T::BASE, cell.fg, t));
            }
            if cell.bg != Color::Reset {
                cell.set_bg(T::mix_rgb(T::BASE, cell.bg, 0.38));
            }
        }
    }
}

/// Keep the insertion point visible without splitting a combined glyph.
fn prompt_window(input: &tui_input::Input, width: usize) -> (&str, usize) {
    let cursor = input.visual_cursor();
    let scroll = cursor.saturating_sub(width.saturating_sub(1));
    let mut skipped = 0;
    let mut visible = input.value();
    for glyph in input.value().graphemes(true) {
        if skipped >= scroll {
            break;
        }
        skipped += glyph.width();
        visible = &visible[glyph.len()..];
    }
    (visible, cursor.saturating_sub(skipped))
}

/// Render a grapheme-clipped single-line `tui_input::Input` field with placeholder fallback,
/// returning the relative visual cursor column offset (`0..=area.width`).
pub(super) fn render_text_input_field(
    buf: &mut Buffer,
    area: Rect,
    input: &tui_input::Input,
    placeholder_text: &str,
    bg: Color,
) -> usize {
    let field_width = area.width as usize;
    let (visible, cursor) = prompt_window(input, field_width);
    if field_width > 0 && buf.area.contains((area.x, area.y).into()) {
        // Let Ratatui clip user text by grapheme, not by the individual
        // code points used by the vector-glyph span renderer.
        let empty = input.value().is_empty();
        let placeholder = empty.then(|| T::truncate(placeholder_text, field_width));
        let style = T::mk_style(
            Some(if empty { T::OV0 } else { T::TEXT }),
            Some(bg),
            !empty,
            None,
        );
        buf.set_stringn(
            area.x,
            area.y,
            placeholder.as_deref().unwrap_or(visible),
            field_width,
            style,
        );
    }
    cursor
}

pub(super) fn render_prompt_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    pr: &PromptState,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    hit_map.buttons.clear();
    hit_map.delete_hits.clear();
    dim_buffer(buf, area);

    let (vi, vc) = host_visual(pr.machine.is_none(), false);
    let host_lbl = pr.machine.as_deref().unwrap_or("local");
    let (accent, icon, lbl, ok_lbl, ph, sub_hint) = match pr.kind {
        PromptKind::New => (
            T::GREEN,
            T::ICON_PLUS,
            "new session",
            "create",
            "blank = random name",
            "Leave blank for a random name",
        ),
        PromptKind::Rename => (
            T::MAUVE,
            T::ICON_EDIT,
            "rename session",
            "save",
            "session name",
            "Enter a new session name",
        ),
    };

    let ring = if pr.error.is_empty() { accent } else { T::RED };
    let mw = area
        .width
        .saturating_sub(6)
        .clamp(32, 56)
        .min(area.width.saturating_sub(2).max(16));
    let mh: u16 = 7.min(area.height);
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    let mut header = vec![
        T::span_styled(icon, Some(accent), None, true),
        T::span_styled(
            format!("{}{lbl}", T::icon_gap(icon)),
            Some(accent),
            None,
            true,
        ),
    ];
    if mw >= 36 {
        header.push(T::span_fg(" · ", T::SURFACE2));
        header.push(T::span_fg(format!("{vi}{}", T::icon_gap(vi)), vc));
        let host_fg = if pr.machine.is_none() {
            T::SUB1
        } else {
            T::MAUVE
        };
        header.push(T::span_fg(T::truncate(host_lbl, 14), host_fg));
    }

    T::draw_glass_frame(buf, modal, ring, header, Vec::new(), None);

    let content_x = modal.x + 2;
    let content_w = modal.width.saturating_sub(4).max(4);
    let hint_y = modal.y + 1;
    let field_y = (modal.y + 3).min(modal.bottom().saturating_sub(2));
    let btn_y = modal.y + 5;

    if hint_y < field_y {
        if !pr.error.is_empty() {
            let err_max = (content_w as usize).saturating_sub(4).max(4);
            T::render_spans(
                buf,
                content_x,
                hint_y,
                content_w,
                vec![
                    T::span_fg(T::ICON_ERR, T::RED),
                    T::span_styled(
                        format!(
                            "{}{}",
                            T::icon_gap(T::ICON_ERR),
                            T::truncate(&pr.error, err_max)
                        ),
                        Some(T::RED),
                        None,
                        true,
                    ),
                ],
                None,
            );
        } else {
            T::render_spans(
                buf,
                content_x,
                hint_y,
                content_w,
                vec![T::span_fg(
                    T::truncate(sub_hint, content_w as usize),
                    T::OV1,
                )],
                None,
            );
        }
    }

    let input_bg = T::SURFACE0;
    let field_w = content_w.saturating_sub(2);
    if modal.height >= 7 {
        T::draw_card_caps(buf, content_x, field_y, content_w, input_bg);
        T::render_spans(
            buf,
            content_x,
            field_y,
            content_w,
            vec![T::span_styled(
                T::VG_GUTTER_BAR.to_string(),
                Some(ring),
                Some(input_bg),
                true,
            )],
            Some(input_bg),
        );
    } else {
        T::render_spans(
            buf,
            content_x,
            field_y,
            1,
            vec![T::pill_left_rail(input_bg)],
            None,
        );
        T::render_spans(
            buf,
            content_x + 1,
            field_y,
            field_w,
            Vec::new(),
            Some(input_bg),
        );
        T::render_spans(
            buf,
            content_x + content_w - 1,
            field_y,
            1,
            vec![T::pill_right(input_bg)],
            None,
        );
    }
    let cursor = render_text_input_field(
        buf,
        Rect::new(content_x + 1, field_y, field_w, 1),
        &pr.input,
        ph,
        input_bg,
    );

    if btn_y + 1 < modal.bottom() {
        let b_ok = ActionBtn {
            key: "↵",
            icon: T::ICON_CHECK,
            label: ok_lbl,
            color: accent,
            primary: true,
        };
        let b_no = ActionBtn {
            key: "esc",
            icon: T::ICON_CLOSE,
            label: "cancel",
            color: T::OV1,
            primary: false,
        };
        super::chrome::render_buttons(
            buf,
            Rect::new(content_x, btn_y, content_w, 1),
            &[b_ok, b_no],
            ctrl.hover.button,
            true,
            mw < 42,
            hit_map,
        );
    }

    let cx = content_x + 1 + cursor as u16;
    (cx < area.right() && field_y < area.bottom()).then_some((cx, field_y))
}

pub(super) fn render_confirm_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    cf: &ConfirmState,
    hit_map: &mut HitMap,
) {
    hit_map.buttons.clear();
    hit_map.delete_hits.clear();
    dim_buffer(buf, area);

    let mw = area
        .width
        .saturating_sub(6)
        .clamp(30, 50)
        .min(area.width.saturating_sub(2).max(16));
    let mh: u16 = 6.min(area.height);
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    let header = vec![
        T::span_styled(T::ICON_WARN, Some(T::RED), None, true),
        T::span_styled(
            format!("{}delete", T::icon_gap(T::ICON_WARN)),
            Some(T::RED),
            None,
            true,
        ),
    ];
    T::draw_glass_frame(buf, modal, T::RED, header, Vec::new(), None);

    let content_x = modal.x + 2;
    let content_w = modal.width.saturating_sub(4).max(4);
    let cw = content_w as usize;

    let target_y = (modal.y + 2).min(modal.bottom().saturating_sub(2));
    if target_y > modal.y && target_y < modal.bottom().saturating_sub(1) {
        let target = T::truncate(&cf.target_name, cw);
        T::render_spans(
            buf,
            content_x,
            target_y,
            content_w,
            vec![T::span_styled(target, Some(T::TEXT), None, true)],
            None,
        );
    }

    let btn_y = modal.y + 4;
    if btn_y + 1 < modal.bottom() {
        let b_y = ActionBtn {
            key: "y",
            icon: T::ICON_TRASH,
            label: "confirm",
            color: T::RED,
            primary: true,
        };
        let b_n = ActionBtn {
            key: "n",
            icon: T::ICON_CLOSE,
            label: "cancel",
            color: T::OV1,
            primary: false,
        };
        super::chrome::render_buttons(
            buf,
            Rect::new(content_x, btn_y, content_w, 1),
            &[b_y, b_n],
            ctrl.hover.button,
            true,
            mw < 38,
            hit_map,
        );
    }
}

/// Floating top-right slide-in toast clipped cleanly inside the Peek glass box.
pub(super) fn render_toast(
    buf: &mut Buffer,
    peek_inner: Rect,
    ctrl: &HubController,
    now: Instant,
    hit_map: &mut HitMap,
) {
    let (raw_text, is_error, slide_p) = if let Some(t) = ctrl.active_toast(now) {
        (t.text.as_str(), t.is_error, t.slide_progress(now))
    } else if !ctrl.snapshot.error.is_empty() {
        (ctrl.snapshot.error.as_str(), true, 1.0)
    } else {
        return;
    };
    let joined = collapse_ws(raw_text);
    let clean = T::ensure_pua_spacing(&joined);
    let y = peek_inner.y;
    if clean.is_empty()
        || peek_inner.width < 10
        || peek_inner.height == 0
        || y >= buf.area.bottom().saturating_sub(1)
    {
        return;
    }

    let is_pending = !is_error && clean.ends_with('…');
    let st = if is_error {
        "error"
    } else if is_pending {
        "working"
    } else {
        "done"
    };
    let accent = T::state_color(st);
    let card_bg = if is_error {
        T::blend(T::RED, 0.16)
    } else {
        T::SURFACE0
    };
    let txt_fg = if is_error { T::RED } else { T::TEXT };
    let (glyph, gcol) = T::state_glyph(st, ctrl.anim_frame);
    let icon_seg = format!(" {glyph}{}", T::icon_gap(&glyph));
    let chrome_w = 2 + T::display_width(&icon_seg) + 2;
    let max_txt = (peek_inner.width as usize)
        .saturating_sub(chrome_w + 1)
        .min(46);
    if max_txt == 0 {
        return;
    }
    let txt = T::truncate(&clean, max_txt);
    let segs = vec![
        T::pill_left(card_bg),
        T::span_styled(
            T::VG_GUTTER_BAR.to_string(),
            Some(accent),
            Some(card_bg),
            true,
        ),
        T::span_styled(icon_seg, Some(gcol), Some(card_bg), st != "working"),
        T::span_styled(format!("{txt} "), Some(txt_fg), Some(card_bg), true),
        T::pill_right(card_bg),
    ];
    let toast_w = T::spans_width(&segs) as u16;
    let right_limit = peek_inner.right();
    let settled_x = right_limit.saturating_sub(toast_w + 1).max(peek_inner.x);
    let ease = 1.0 - (1.0 - slide_p).powi(3);
    let slide_cols = ((1.0 - ease) * 8.0).round() as u16;
    let draw_x = settled_x.saturating_add(slide_cols);
    if draw_x >= right_limit {
        return;
    }
    let vis_w = (right_limit - draw_x).min(toast_w);
    let clear_x = draw_x.saturating_sub(1).max(peek_inner.x);
    T::fill_rect(
        buf,
        Rect::new(clear_x, y, right_limit - clear_x, 1),
        T::FRAME_BG,
    );
    T::render_spans(buf, draw_x, y, vis_w, segs, None);
    hit_map.toast_rect = Some(Rect::new(draw_x, y, vis_w, 1));
}
