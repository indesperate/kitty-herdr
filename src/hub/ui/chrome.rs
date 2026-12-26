use crate::hub::model::{Hit, HitMap, MACHINE_LOCAL, MachineItem, host_visual};
use crate::hub::state::HubController;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

pub(super) fn summary_icon_span(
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

fn build_host_pill(
    m: &MachineItem,
    is_sel: bool,
    is_hov: bool,
    anim_frame: usize,
) -> Vec<Span<'static>> {
    let offline = !matches!(m.state.as_str(), "connected" | "connecting");
    let (icon, icon_col) = host_visual(m.key == MACHINE_LOCAL, offline);
    let (cap_bg, bg) = if is_sel {
        (T::blend(icon_col, 0.28), T::blend(icon_col, 0.14))
    } else if is_hov {
        (T::blend(icon_col, 0.22), T::blend(icon_col, 0.12))
    } else if offline {
        (T::blend(T::RED, 0.18), T::blend(T::RED, 0.08))
    } else {
        (T::SURFACE0, T::TILE_BG)
    };
    let label_fg = if is_sel {
        T::TEXT
    } else if offline {
        T::OV1
    } else {
        T::SUB1
    };
    let left_cap = if is_sel {
        T::pill_left_rail(cap_bg)
    } else {
        T::pill_left(cap_bg)
    };
    let mut segs = vec![
        left_cap,
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(icon_col),
            Some(cap_bg),
            false,
        ),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(T::truncate(&m.label, 16), Some(label_fg), Some(bg), is_sel),
    ];
    if m.state == "connecting" {
        segs.push(T::span_styled(
            format!(" {}", T::spinner_glyph(anim_frame)),
            Some(T::YELLOW),
            Some(bg),
            false,
        ));
    } else if !offline && let Some(st_seg) = summary_icon_span(&m.status, None, bg, anim_frame) {
        segs.push(st_seg);
    }
    segs.push(T::pill_right(bg));
    segs
}

pub(super) fn render_host_bar(
    buf: &mut Buffer,
    area: Rect,
    machines: &[MachineItem],
    ctrl: &HubController,
    hit_map: &mut HitMap,
) {
    let Rect {
        y,
        height: host_bar_h,
        width: cols,
        ..
    } = area;
    let total_w = cols as usize;
    if total_w < 8 || machines.is_empty() {
        return;
    }

    let active_host_key = ctrl.active_machine.as_str();
    let sel_idx = machines
        .iter()
        .position(|m| m.key == active_host_key)
        .unwrap_or(0);

    let all_pills: Vec<(String, Vec<Span<'static>>, usize)> = machines
        .iter()
        .map(|m| {
            let is_sel = m.key == active_host_key;
            let is_hov = ctrl.hover.host.as_deref() == Some(m.key.as_str()) && !is_sel;
            let spans = build_host_pill(m, is_sel, is_hov, ctrl.anim_frame);
            let w = T::spans_width(&spans);
            (m.key.clone(), spans, w)
        })
        .collect();

    let pill_budget = total_w.saturating_sub(2);
    let mut start = sel_idx;
    let mut end = sel_idx + 1;
    let mut used = all_pills[sel_idx].2;
    loop {
        let mut grew = false;
        if end < all_pills.len() && used + 1 + all_pills[end].2 <= pill_budget {
            used += 1 + all_pills[end].2;
            end += 1;
            grew = true;
        }
        if start > 0 && used + 1 + all_pills[start - 1].2 <= pill_budget {
            start -= 1;
            used += 1 + all_pills[start].2;
            grew = true;
        }
        if !grew {
            break;
        }
    }

    let mut segs = vec![Span::raw(" ")];
    let mut x = 1u16;
    for (idx, (key, spans, w)) in all_pills
        .into_iter()
        .skip(start)
        .take(end - start)
        .enumerate()
    {
        if idx > 0 {
            segs.push(Span::raw(" "));
            x += 1;
        }
        hit_map.host_pills.push(Hit {
            rect: Rect::new(x, y, (w as u16).min(cols.saturating_sub(x)), host_bar_h),
            target: key,
        });
        segs.extend(spans);
        x += w as u16;
    }

    let left_used = T::spans_width(&segs);
    let tail = total_w.saturating_sub(left_used);
    if tail > 0 {
        segs.push(Span::raw(" ".repeat(tail)));
    }
    T::render_attached_tab_bar(buf, area, segs);
}

pub(super) fn scroll_indicator_spans(
    has_above: bool,
    has_below: bool,
    focused: bool,
) -> Vec<Span<'static>> {
    let txt = match (has_above, has_below) {
        (true, true) => "↑↓",
        (true, false) => "↑",
        (false, true) => "↓",
        (false, false) => return Vec::new(),
    };
    vec![T::span_fg(txt, if focused { T::SUB0 } else { T::OV1 })]
}

/// Lay out hits from the same spans that are painted. Dialog actions align
/// to the right, while the Hub actions start at the left margin.
pub(super) fn render_buttons(
    buf: &mut Buffer,
    area: Rect,
    buttons: &[T::ActionBtn],
    hovered: &str,
    dialog: bool,
    compact: bool,
    hit_map: &mut HitMap,
) {
    if buttons.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let build = |compact| {
        buttons
            .iter()
            .map(|&button| {
                let spans = T::button_spans(button, hovered == button.key, compact);
                (button.key, T::spans_width(&spans), spans)
            })
            .collect::<Vec<_>>()
    };
    let width = |items: &[(_, usize, _)]| {
        items.iter().map(|i| i.1).sum::<usize>() + items.len().saturating_sub(1)
    };
    let mut items = build(compact);
    if !compact && width(&items) > area.width as usize {
        items = build(true);
    }
    let pad = if dialog {
        (area.width as usize).saturating_sub(width(&items))
    } else {
        0
    };
    let mut x = area.x + pad as u16;
    for (key, w, spans) in items {
        if x as usize + w > area.right() as usize {
            break;
        }
        let end = x + w as u16;
        hit_map.buttons.push(Hit {
            rect: Rect::new(x, area.y, w as u16, 1),
            target: key,
        });
        T::render_spans(buf, x, area.y, w as u16, spans, None);
        x = end.saturating_add(1);
    }
}

pub(super) fn render_split_action_bar(
    buf: &mut Buffer,
    bar_area: Rect,
    left_btns: &[T::ActionBtn],
    right_btns: &[T::ActionBtn],
    hovered: &str,
    hit_map: &mut HitMap,
) {
    let measure = |btns: &[T::ActionBtn], compact: bool| -> usize {
        btns.iter()
            .map(|&b| T::spans_width(&T::button_spans(b, false, compact)))
            .sum::<usize>()
            + btns.len().saturating_sub(1)
    };
    let bw = bar_area.width as usize;
    let lw_full = measure(left_btns, false);
    let rw_full = measure(right_btns, false);
    let rw_compact = measure(right_btns, true);
    let (right_compact, right_w) = if lw_full + 2 + rw_full <= bw {
        (false, rw_full)
    } else {
        (true, rw_compact)
    };
    let show_right = !right_btns.is_empty() && bw >= right_w + 14;
    let left_w = if show_right {
        bw.saturating_sub(right_w + 2) as u16
    } else {
        bar_area.width
    };
    render_buttons(
        buf,
        Rect::new(bar_area.x, bar_area.y, left_w, 1),
        left_btns,
        hovered,
        false,
        false,
        hit_map,
    );
    if show_right {
        let rx = bar_area.right() - right_w as u16;
        render_buttons(
            buf,
            Rect::new(rx, bar_area.y, right_w as u16, 1),
            right_btns,
            hovered,
            true,
            right_compact,
            hit_map,
        );
    }
}
