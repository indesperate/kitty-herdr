use super::overlays::render_text_input_field;
use crate::hub::model::CLOSE_SLOT;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect};

/// Shared 1-row search/filter input bar for compact floats (`Alt+K` Session Switcher, `Alt+.` Activity).
pub(super) fn render_compact_input_bar(
    buf: &mut Buffer,
    area: Rect,
    input: &tui_input::Input,
    placeholder: &str,
    clear_hovered: bool,
    clear_hit: &mut Option<Rect>,
) -> Option<(u16, u16)> {
    if area.width < 6 || area.height == 0 {
        return None;
    }
    let bg = T::SURFACE0;
    let prefix = vec![
        T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_SEARCH, T::icon_gap(T::ICON_SEARCH)),
            Some(T::CYAN),
            Some(bg),
            true,
        ),
        T::span_styled(" ", None, Some(bg), false),
    ];
    let prefix_w = T::spans_width(&prefix);
    let query = input.value();
    let has_clear = !query.is_empty() && (area.width as usize) >= prefix_w + 8;
    let right_w = if has_clear { 3 } else { 1 };

    T::render_spans(buf, area.x, area.y, area.width, prefix, Some(bg));

    if has_clear {
        let clear_x = area.right() - 3;
        let clear_fg = if clear_hovered { T::RED } else { T::OV1 };
        T::render_spans(
            buf,
            clear_x,
            area.y,
            3,
            vec![T::span_styled(
                CLOSE_SLOT,
                Some(clear_fg),
                Some(bg),
                clear_hovered,
            )],
            Some(bg),
        );
        *clear_hit = Some(Rect::new(clear_x, area.y, 3, 1));
    }

    let field_w = (area.width as usize)
        .saturating_sub(prefix_w + right_w)
        .max(1) as u16;
    let text_x = area.x + prefix_w as u16;
    let cursor = render_text_input_field(
        buf,
        Rect::new(text_x, area.y, field_w, 1),
        input,
        placeholder,
        bg,
    );
    let cx = text_x + cursor as u16;
    (cx < area.right() && area.y < buf.area.bottom()).then_some((cx, area.y))
}

/// Clamp grouped-list scroll so `sel_line_idx` stays visible and reveals its preceding section header.
pub(super) fn clamp_grouped_scroll<L>(
    lines: &[L],
    list_h: usize,
    cur_scroll: usize,
    reveal_selection: bool,
    sel_line_idx: Option<usize>,
    is_header: impl Fn(&L) -> bool,
) -> (usize, usize) {
    let max_scroll = lines.len().saturating_sub(list_h);
    let mut scroll = cur_scroll.min(max_scroll);
    if reveal_selection
        && let Some(sel_line) = sel_line_idx
        && list_h > 0
    {
        if sel_line < scroll {
            scroll = sel_line;
            if scroll > 0 && is_header(&lines[scroll - 1]) {
                scroll -= 1;
            }
        } else if sel_line >= scroll + list_h {
            scroll = sel_line + 1 - list_h;
        }
    }
    (scroll.min(max_scroll), max_scroll)
}
