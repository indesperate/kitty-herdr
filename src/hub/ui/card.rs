use super::chrome::summary_icon_span;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::Span,
};

pub(super) fn clamp_scroll(sel: Option<usize>, scroll: usize, total: usize, cap: usize) -> usize {
    if total <= cap || cap == 0 {
        return 0;
    }
    let max_s = total - cap;
    let mut s = scroll.min(max_s);
    if let Some(sel) = sel {
        if sel < s {
            s = sel;
        } else if sel >= s + cap {
            s = sel + 1 - cap;
        }
    }
    s.min(max_s)
}

pub(super) fn card_layout(cap: usize, allow_caps: bool) -> (usize, usize) {
    if allow_caps && cap >= 3 {
        (3, cap / 3)
    } else {
        (1, cap.max(1))
    }
}

pub(super) fn card_surface_bg(
    raw_st: &str,
    is_tucked: bool,
    is_sel: bool,
    col_active: bool,
    is_hov: bool,
    anim_frame: usize,
) -> Color {
    let bg_st = if is_tucked && raw_st == "working" {
        ""
    } else {
        raw_st
    };
    T::surface_bg(bg_st, anim_frame, is_sel, col_active, is_hov)
}

#[derive(Clone, Copy)]
pub(super) struct StatusBadgeSpec<'a> {
    pub raw_st: &'a str,
    pub progress: Option<i64>,
    pub is_tucked: bool,
    pub show_unseen: bool,
    pub bg: Color,
    pub anim_frame: usize,
}

pub(super) fn build_status_badge(spec: StatusBadgeSpec<'_>) -> Vec<Span<'static>> {
    let Some(mut st_seg) = summary_icon_span(spec.raw_st, spec.progress, spec.bg, spec.anim_frame)
    else {
        return Vec::new();
    };
    if spec.is_tucked && spec.raw_st == "working" {
        st_seg.style = Style::default().fg(T::SURFACE2).bg(spec.bg);
    }
    let mut badge = Vec::new();
    if spec.show_unseen {
        badge.push(T::span_styled(
            format!(" {}", T::ICON_UNSEEN),
            Some(T::pulse_color(spec.raw_st, spec.anim_frame)),
            Some(spec.bg),
            true,
        ));
    }
    badge.push(st_seg);
    badge.push(T::span_styled(" ", None, Some(spec.bg), false));
    badge
}

pub(super) fn push_session_attach_icon(
    spans: &mut Vec<Span<'static>>,
    is_open: bool,
    is_hidden: bool,
    is_sel: bool,
    bg: Color,
) {
    let is_tucked = is_hidden && !is_open;
    let (att_icon, mut att_col) = T::session_icon(is_open, is_hidden);
    if is_tucked && is_sel {
        att_col = T::SUB1;
    }
    spans.push(T::span_styled(
        format!("{att_icon}{}", T::icon_gap(att_icon)),
        Some(att_col),
        Some(bg),
        false,
    ));
}

/// Draw a 1-row or 3-row rounded Hub card, rendering only the sub-row slice `sub_rows`
/// (`0..card_h`) starting at `screen_y_start`.
///
/// Each sub-row of a 3-row rounded card is self-contained (`0` = top cap, `1` = content + badge,
/// `2` = bottom cap), allowing compact floats to clip cards cleanly at viewport edges without
/// leaving dead empty space.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_rounded_card_clipped(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: std::ops::Range<usize>,
    screen_y_start: u16,
    mut content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
) {
    if sub_rows.is_empty() || width_outer == 0 || card_h == 0 {
        return;
    }
    let width = width_outer.saturating_sub(2);
    let mid_sub = card_h / 2;
    if sub_rows.contains(&mid_sub) && !badge.is_empty() {
        let inner_w = usize::from(width).max(4);
        let badge_w = T::spans_width(&badge);
        let padding = inner_w.saturating_sub(T::spans_width(&content) + badge_w);
        if padding > 0 {
            content.push(T::span_styled(" ".repeat(padding), None, Some(bg), false));
        }
        content.extend(badge);
    }

    for (idx, sub) in sub_rows.enumerate() {
        let y = screen_y_start + idx as u16;
        if y >= buf.area.bottom() {
            break;
        }
        if width == 0 {
            if sub == mid_sub {
                T::render_spans(
                    buf,
                    x_outer,
                    y,
                    width_outer,
                    std::mem::take(&mut content),
                    Some(bg),
                );
            }
            continue;
        }
        let x = x_outer + 1;
        if card_h == 3 && sub == 0 {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![T::card_cap_top(width as usize, bg)],
                None,
            );
        } else if card_h == 3 && sub == 2 {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![T::card_cap_bot(width as usize, bg)],
                None,
            );
        } else if sub == mid_sub {
            T::render_spans(buf, x, y, width, std::mem::take(&mut content), Some(bg));
        }
    }
}

pub(super) fn draw_rounded_card(
    buf: &mut Buffer,
    area: Rect,
    content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
) {
    let card_h = area.height as usize;
    draw_rounded_card_clipped(
        buf,
        area.x,
        area.width,
        card_h,
        0..card_h,
        area.y,
        content,
        badge,
        bg,
    );
}
