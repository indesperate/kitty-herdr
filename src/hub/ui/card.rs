use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::Span,
};
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) struct CardSlice {
    pub(super) x_outer: u16,
    pub(super) width_outer: u16,
    pub(super) card_h: usize,
    pub(super) sub_start: usize,
    pub(super) sub_end: usize,
    pub(super) screen_y: u16,
}

impl CardSlice {
    pub(super) fn sub_rows(self) -> Range<usize> {
        self.sub_start..self.sub_end
    }

    pub(super) fn contains_sub_row(self, row: usize) -> bool {
        self.sub_rows().contains(&row)
    }

    pub(super) fn hit_rect(self) -> Rect {
        Rect::new(
            self.x_outer,
            self.screen_y,
            self.width_outer,
            (self.sub_end - self.sub_start) as u16,
        )
    }

    pub(super) fn screen_y_for_sub_row(self, row: usize) -> Option<u16> {
        self.contains_sub_row(row)
            .then(|| self.screen_y + (row - self.sub_start) as u16)
    }
}

fn summary_icon_span(
    status: &str,
    progress: Option<i64>,
    bg: Color,
    frame: usize,
) -> Option<Span<'static>> {
    T::is_program_status(status).then(|| {
        let (g, col) = T::state_glyph_with_progress(status, progress, frame);
        let bold = matches!(status, "error" | "blocked");
        T::span_styled(format!(" {g}"), Some(col), Some(bg), bold)
    })
}

pub(super) fn card_surface_bg_on(
    raw_st: &str,
    is_tucked: bool,
    is_sel: bool,
    col_active: bool,
    is_hov: bool,
    anim_frame: usize,
    resting_bg: Color,
) -> Color {
    let bg_st = if is_tucked && raw_st == "working" {
        ""
    } else {
        raw_st
    };
    T::surface_bg_on(bg_st, anim_frame, is_sel, col_active, is_hov, resting_bg)
}

pub(super) fn card_surface_bg(
    raw_st: &str,
    is_tucked: bool,
    is_sel: bool,
    col_active: bool,
    is_hov: bool,
    anim_frame: usize,
) -> Color {
    card_surface_bg_on(
        raw_st,
        is_tucked,
        is_sel,
        col_active,
        is_hov,
        anim_frame,
        T::TILE_BG,
    )
}

#[derive(Clone, Copy)]
pub(super) struct StatusBadgeSpec<'a> {
    pub(super) raw_st: &'a str,
    pub(super) progress: Option<i64>,
    pub(super) is_tucked: bool,
    pub(super) show_unseen: bool,
    pub(super) bg: Color,
    pub(super) anim_frame: usize,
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
            Some(T::BLUE),
            Some(spec.bg),
            true,
        ));
    }
    badge.push(st_seg);
    badge.push(T::span_styled(" ", None, Some(spec.bg), false));
    badge
}

pub(super) fn current_session_pill(bg: Color, trailing_space: bool) -> Vec<Span<'static>> {
    let mut spans = vec![T::span_styled(" ", None, Some(bg), false)];
    spans.extend(T::badge_pill_spans(
        "current",
        T::CYAN,
        T::blend(T::CYAN, 0.22),
        Some(bg),
        false,
    ));
    if trailing_space {
        spans.push(T::span_styled(" ", None, Some(bg), false));
    }
    spans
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

/// Draw a 1-row or 3-row rounded Hub card over `outer_bg` (`None` = `Color::Reset`),
/// rendering only the sub-row slice in `slice` (`0..card_h`) starting at `slice.screen_y`.
///
/// Each sub-row of a 3-row rounded card is self-contained (`0` = top cap, `1` = content + badge,
/// `2` = bottom cap), allowing compact floats to clip cards cleanly at viewport edges without
/// leaving dead empty space.
pub(super) fn draw_rounded_card_clipped_on(
    buf: &mut Buffer,
    slice: CardSlice,
    mut content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
    outer_bg: Option<Color>,
) {
    let sub_rows = slice.sub_rows();
    if sub_rows.is_empty() || slice.width_outer == 0 || slice.card_h == 0 {
        return;
    }
    let width = slice.width_outer.saturating_sub(2);
    let mid_sub = slice.card_h / 2;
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
        let y = slice.screen_y + idx as u16;
        if y >= buf.area.bottom() {
            break;
        }
        if width == 0 {
            if sub == mid_sub {
                T::render_spans(
                    buf,
                    slice.x_outer,
                    y,
                    slice.width_outer,
                    std::mem::take(&mut content),
                    Some(bg),
                );
            }
            continue;
        }
        let x = slice.x_outer + 1;
        if slice.card_h == 3 && sub == 0 {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![T::card_cap_top_on(width as usize, bg, outer_bg)],
                outer_bg,
            );
        } else if slice.card_h == 3 && sub == 2 {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![T::card_cap_bot_on(width as usize, bg, outer_bg)],
                outer_bg,
            );
        } else if sub == mid_sub {
            T::render_spans(buf, x, y, width, std::mem::take(&mut content), Some(bg));
        }
    }
}

pub(super) fn draw_rounded_card_clipped(
    buf: &mut Buffer,
    slice: CardSlice,
    content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
) {
    draw_rounded_card_clipped_on(buf, slice, content, badge, bg, None);
}

pub(super) fn draw_rounded_card_on(
    buf: &mut Buffer,
    area: Rect,
    content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Color,
    outer_bg: Option<Color>,
) {
    let card_h = area.height as usize;
    draw_rounded_card_clipped_on(
        buf,
        CardSlice {
            x_outer: area.x,
            width_outer: area.width,
            card_h,
            sub_start: 0,
            sub_end: card_h,
            screen_y: area.y,
        },
        content,
        badge,
        bg,
        outer_bg,
    );
}
