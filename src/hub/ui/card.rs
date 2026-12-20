use super::summary_icon_span;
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

pub(super) struct StatusBadgeSpec<'a> {
    pub raw_st: &'a str,
    pub is_tucked: bool,
    pub show_unseen: bool,
    pub unseen: bool,
    pub elapsed: Option<&'a str>,
    pub bg: Color,
    pub anim_frame: usize,
}

pub(super) fn build_status_badge(spec: StatusBadgeSpec<'_>) -> Vec<Span<'static>> {
    let Some(mut st_seg) = summary_icon_span(spec.raw_st, spec.bg, spec.anim_frame) else {
        return Vec::new();
    };
    if spec.is_tucked && spec.raw_st == "working" {
        st_seg.style = Style::default().fg(T::SURFACE2).bg(spec.bg);
    }
    let mut badge = Vec::new();
    if spec.show_unseen {
        badge.push(T::span_styled(
            " ●",
            Some(T::pulse_color(spec.raw_st, spec.anim_frame)),
            Some(spec.bg),
            true,
        ));
    }
    if let Some(dur) = spec.elapsed {
        badge.push(T::span_styled(
            format!(" {dur}"),
            Some(if spec.unseen { T::SUB0 } else { T::OV1 }),
            Some(spec.bg),
            false,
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

pub(super) fn draw_rounded_card(
    buf: &mut Buffer,
    area: Rect,
    mut content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
) {
    let width = area.width.saturating_sub(2);
    let inner_w = usize::from(width).max(4);
    let badge_w = T::spans_width(&badge);
    if !badge.is_empty() {
        let padding = inner_w.saturating_sub(T::spans_width(&content) + badge_w);
        if padding > 0 {
            content.push(T::span_styled(" ".repeat(padding), None, Some(bg), false));
        }
        content.extend(badge);
    }
    let y = area.y + area.height / 2;
    if width == 0 {
        T::render_spans(buf, area.x, y, area.width, content, Some(bg));
        return;
    }
    let x = area.x + 1;
    if area.height == 3 {
        T::render_spans(
            buf,
            x,
            area.y,
            width,
            vec![T::card_cap_top(width as usize, bg)],
            None,
        );
        T::render_spans(
            buf,
            x,
            y + 1,
            width,
            vec![T::card_cap_bot(width as usize, bg)],
            None,
        );
    }
    T::render_spans(buf, x, y, width, content, Some(bg));
}
