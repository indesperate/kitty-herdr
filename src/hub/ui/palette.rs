use super::overlays::render_text_input_field;
use crate::hub::model::CLOSE_SLOT;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect};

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
        T::render_spans(
            buf,
            x,
            area.y,
            w,
            vec![T::card_cap_top(w as usize, bg)],
            None,
        );
        T::render_spans(
            buf,
            x,
            mid_y + 1,
            w,
            vec![T::card_cap_bot(w as usize, bg)],
            None,
        );
    }

    let prefix = vec![
        T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_SEARCH, T::icon_gap(T::ICON_SEARCH)),
            Some(T::CYAN),
            Some(bg),
            true,
        ),
    ];
    let prefix_w = T::spans_width(&prefix);
    let query = input.value();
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GroupedViewport {
    pub scroll: usize,
    pub max_scroll: usize,
    pub visible_end: usize,
    pub visible_items: usize,
}

/// Lay out a variable-height grouped list (1-row section headers + 3-row rounded Hub cards)
/// so selected cards stay completely visible, preceding headers are revealed when scrolling up,
/// no card is ever sliced in half, and no section header is orphaned at the bottom edge.
pub(super) fn layout_grouped_lines<L>(
    lines: &[L],
    list_h: usize,
    cur_scroll: usize,
    reveal_selection: bool,
    sel_line_idx: Option<usize>,
    line_height: impl Fn(&L) -> usize,
    is_header: impl Fn(&L) -> bool,
) -> GroupedViewport {
    if lines.is_empty() || list_h == 0 {
        return GroupedViewport {
            scroll: 0,
            max_scroll: 0,
            visible_end: 0,
            visible_items: 0,
        };
    }

    // Smallest start index from which all remaining lines fit cleanly inside `list_h`.
    let mut tail_h = 0usize;
    let mut max_scroll = lines.len().saturating_sub(1);
    for i in (0..lines.len()).rev() {
        let h = line_height(&lines[i]);
        if tail_h + h > list_h {
            break;
        }
        tail_h += h;
        max_scroll = i;
    }

    let mut scroll = cur_scroll.min(max_scroll);
    if reveal_selection && let Some(sel) = sel_line_idx {
        if sel < scroll {
            scroll = sel;
        }
        if sel == scroll
            && scroll > 0
            && is_header(&lines[scroll - 1])
            && line_height(&lines[scroll - 1]) + line_height(&lines[sel]) <= list_h
        {
            scroll -= 1;
        } else if sel >= scroll {
            let mut needed: usize = lines[scroll..=sel].iter().map(&line_height).sum();
            while needed > list_h && scroll < sel {
                needed = needed.saturating_sub(line_height(&lines[scroll]));
                scroll += 1;
            }
        }
    }

    let mut used = 0usize;
    let mut visible_end = scroll;
    let mut visible_items = 0usize;
    for (idx, line) in lines.iter().enumerate().skip(scroll) {
        let h = line_height(line);
        if used + h > list_h {
            break;
        }
        if is_header(line)
            && let Some(next) = lines.get(idx + 1)
            && used + h + line_height(next) > list_h
        {
            break;
        }
        used += h;
        visible_end = idx + 1;
        if !is_header(line) {
            visible_items += 1;
        }
    }

    GroupedViewport {
        scroll,
        max_scroll,
        visible_end,
        visible_items,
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

    #[test]
    fn variable_height_scroll_avoids_orphan_headers_and_reveals_selection() {
        // Heights: [1, 3, 3, 1, 3] => total 11 rows in a 10-row viewport.
        let lines = [Row::Hdr, Row::Card, Row::Card, Row::Hdr, Row::Card];
        let h = |r: &Row| match r {
            Row::Hdr => 1,
            Row::Card => 3,
        };
        let is_hdr = |r: &Row| matches!(r, Row::Hdr);

        // At scroll=0, lines[3] (Hdr, 1 row) would orphan without lines[4] (Card, 3 rows), so visible_end stops at 3.
        let vp0 = layout_grouped_lines(&lines, 10, 0, true, Some(1), h, is_hdr);
        assert_eq!(vp0.scroll, 0);
        assert_eq!(vp0.max_scroll, 1);
        assert_eq!(vp0.visible_end, 3);
        assert_eq!(vp0.visible_items, 2);

        // Selecting the bottom card (idx 4) scrolls down to 1 so header 3 + card 4 fit completely.
        let vp_bot = layout_grouped_lines(&lines, 10, 0, true, Some(4), h, is_hdr);
        assert_eq!(vp_bot.scroll, 1);
        assert_eq!(vp_bot.visible_end, 5);
        assert_eq!(vp_bot.visible_items, 3);

        // Moving selection back up to card 1 while scrolled at 1 reveals header 0 above it.
        let vp_top = layout_grouped_lines(&lines, 10, 1, true, Some(1), h, is_hdr);
        assert_eq!(vp_top.scroll, 0);
        assert_eq!(vp_top.visible_end, 3);
    }
}
