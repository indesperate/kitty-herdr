use super::overlays::render_text_input_field;
use crate::hub::model::CLOSE_SLOT;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, text::Span};

/// Shared Hub-style rounded input bar for compact floats (`Alt+K` Session, `Alt+.` Activity).
///
/// Renders as a 3-row glass-rim rounded card (`card_cap_top` / content / `card_cap_bot`, inset
/// 1 cell horizontally on each side to match `draw_rounded_card`) when `area.height >= 3`,
/// falling back to a 1-row inset bar on ultra-short viewports.
pub(super) fn render_compact_input_bar(
    buf: &mut Buffer,
    area: Rect,
    input: &tui_input::Input,
    placeholder: &str,
    clear_hovered: bool,
    clear_hit: &mut Option<Rect>,
) -> Option<(u16, u16)> {
    if area.width < 8 || area.height == 0 {
        return None;
    }
    let x = area.x + 1;
    let w = area.width.saturating_sub(2);
    let mid_y = area.y + area.height / 2;
    let bg = T::SURFACE0;

    if area.height >= 3 {
        T::draw_card_caps(buf, x, mid_y, w, bg);
    }

    let query = input.value();
    let search_fg = if query.is_empty() { T::OV1 } else { T::CYAN };
    let prefix = vec![
        T::span_styled("  ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_SEARCH, T::icon_gap(T::ICON_SEARCH)),
            Some(search_fg),
            Some(bg),
            !query.is_empty(),
        ),
    ];
    let prefix_w = T::spans_width(&prefix);
    let has_clear = !query.is_empty() && (w as usize) >= prefix_w + 8;
    let right_w = if has_clear { 3 } else { 1 };

    T::render_spans(buf, x, mid_y, w, prefix, Some(bg));

    if has_clear {
        let clear_x = x + w - 3;
        let clear_fg = if clear_hovered { T::RED } else { T::OV1 };
        T::render_spans(
            buf,
            clear_x,
            mid_y,
            3,
            vec![T::span_styled(
                CLOSE_SLOT,
                Some(clear_fg),
                Some(bg),
                clear_hovered,
            )],
            Some(bg),
        );
        *clear_hit = Some(Rect::new(clear_x, mid_y, 3, 1));
    }

    let field_w = (w as usize).saturating_sub(prefix_w + right_w).max(1) as u16;
    let text_x = x + prefix_w as u16;
    let cursor = render_text_input_field(
        buf,
        Rect::new(text_x, mid_y, field_w, 1),
        input,
        placeholder,
        bg,
    );
    let cx = text_x + cursor as u16;
    (cx < x + w && mid_y < buf.area.bottom()).then_some((cx, mid_y))
}

/// Draw a 1-row section/host header inset cleanly to match rounded card content edges,
/// extending a hairline vector rule (`VG_FRAME_H`) to an optional right-aligned count.
pub(super) fn draw_section_rule_header(
    buf: &mut Buffer,
    area: Rect,
    mut left: Vec<Span<'static>>,
    count: Option<usize>,
) {
    let x = area.x + 2;
    let w = area.width.saturating_sub(4);
    let tw = w as usize;
    if tw == 0 {
        return;
    }
    let left_w = T::spans_width(&left);
    let count_str = count.map(|n| n.to_string());
    let right_w = count_str.as_ref().map_or(0, String::len);
    let rem = tw.saturating_sub(left_w + right_w);
    match count_str {
        Some(cs) => {
            if rem >= 4 {
                left.push(Span::raw(" "));
                left.push(T::span_fg(
                    T::VG_FRAME_H.to_string().repeat(rem - 2),
                    T::DIVIDER,
                ));
                left.push(Span::raw(" "));
                left.push(T::span_fg(cs, T::OV0));
            } else if rem >= 1 {
                left.push(Span::raw(" ".repeat(rem)));
                left.push(T::span_fg(cs, T::OV0));
            }
        }
        None => {
            if rem >= 3 {
                left.push(Span::raw(" "));
                left.push(T::span_fg(
                    T::VG_FRAME_H.to_string().repeat(rem - 1),
                    T::DIVIDER,
                ));
            }
        }
    }
    T::render_spans(buf, x, area.y, w, left, None);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineSpan {
    pub row_start: usize,
    pub row_end: usize,
    pub is_header: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaletteStripViewport {
    pub spans: Vec<LineSpan>,
    pub total_rows: usize,
    pub scroll: usize,
    pub max_scroll: usize,
    pub has_above: bool,
    pub has_below: bool,
    pub page_step: usize,
}

/// Lay out a variable-height grouped list (1-row section headers + 3-row rounded Hub cards) as a
/// continuous virtual row strip.
///
/// Cards and headers slice cleanly at the top and bottom edges of the viewport so overflowing
/// lists fill every row with zero trailing blank space and scroll smoothly 1 row per step, while
/// keyboard navigation keeps the selected card (and its preceding header when scrolling up) fully
/// visible.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_palette_strip<L>(
    lines: &[L],
    list_h: usize,
    card_h: usize,
    cur_scroll: usize,
    reveal_selection: bool,
    sel_line_idx: Option<usize>,
    line_height: impl Fn(&L) -> usize,
    is_header: impl Fn(&L) -> bool,
) -> PaletteStripViewport {
    let page_step = (list_h / card_h.max(1)).max(1);
    let mut spans = Vec::with_capacity(lines.len());
    let mut total_rows = 0usize;
    for line in lines {
        let lh = line_height(line);
        spans.push(LineSpan {
            row_start: total_rows,
            row_end: total_rows + lh,
            is_header: is_header(line),
        });
        total_rows += lh;
    }

    if lines.is_empty() || list_h == 0 {
        return PaletteStripViewport {
            spans,
            total_rows,
            scroll: 0,
            max_scroll: 0,
            has_above: false,
            has_below: false,
            page_step,
        };
    }

    let max_scroll = total_rows.saturating_sub(list_h);
    let mut scroll = cur_scroll.min(max_scroll);
    if reveal_selection
        && let Some(sel) = sel_line_idx
        && let Some(span) = spans.get(sel)
    {
        let effective_top = if sel > 0
            && spans[sel - 1].is_header
            && span.row_end - spans[sel - 1].row_start <= list_h
        {
            spans[sel - 1].row_start
        } else {
            span.row_start
        };
        if effective_top < scroll {
            scroll = effective_top;
        } else if span.row_end > scroll + list_h {
            scroll = span.row_end.saturating_sub(list_h);
        }
        scroll = scroll.min(max_scroll);
    }

    PaletteStripViewport {
        spans,
        total_rows,
        scroll,
        max_scroll,
        has_above: scroll > 0,
        has_below: scroll + list_h < total_rows,
        page_step,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    enum Row {
        Hdr,
        Card,
    }

    fn h(r: &Row) -> usize {
        match r {
            Row::Hdr => 1,
            Row::Card => 3,
        }
    }

    fn is_hdr(r: &Row) -> bool {
        matches!(r, Row::Hdr)
    }

    #[test]
    fn strip_layout_fills_viewport_scrolls_row_by_row_and_reveals_selection_with_header() {
        // Heights: [1, 3, 3, 1, 3] => total 11 rows in an 8-row viewport (`max_scroll = 3` rows).
        let lines = [Row::Hdr, Row::Card, Row::Card, Row::Hdr, Row::Card];

        // At scroll=0, viewport covers rows 0..8 -> Header 0 (0..1), Card 1 (1..4), Card 2 (4..7),
        // and Header 3 (7..8), with zero dead empty space.
        let vp0 = layout_palette_strip(&lines, 8, 3, 0, true, Some(1), h, is_hdr);
        assert_eq!(vp0.total_rows, 11);
        assert_eq!(vp0.max_scroll, 3);
        assert_eq!(vp0.scroll, 0);
        assert!(!vp0.has_above);
        assert!(vp0.has_below);

        // Wheel scroll by 1 row (`reveal_selection = false`) advances smoothly by 1 row.
        let vp1 = layout_palette_strip(&lines, 8, 3, 1, false, Some(1), h, is_hdr);
        assert_eq!(vp1.scroll, 1);
        assert!(vp1.has_above);
        assert!(vp1.has_below);

        // Selecting bottom card (idx 4, rows 8..11) scrolls to row 3 (`11 - 8`), revealing rows 3..11.
        let vp_bot = layout_palette_strip(&lines, 8, 3, 0, true, Some(4), h, is_hdr);
        assert_eq!(vp_bot.scroll, 3);
        assert!(vp_bot.has_above);
        assert!(!vp_bot.has_below);

        // Selecting card 1 (rows 1..4) from scroll=3 pulls scroll back to 0 to include Header 0 (0..1).
        let vp_top = layout_palette_strip(&lines, 8, 3, 3, true, Some(1), h, is_hdr);
        assert_eq!(vp_top.scroll, 0);
    }
}
