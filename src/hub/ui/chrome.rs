use crate::hub::model::{Hit, HitMap, MACHINE_LOCAL, MachineItem};
use crate::hub::state::HubController;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, text::Span};

fn host_pill_elevated(m: &MachineItem, is_sel: bool, is_hov: bool) -> bool {
    let offline = !matches!(m.state.as_str(), "connected" | "connecting");
    is_sel || is_hov || offline
}

fn build_host_pill(
    m: &MachineItem,
    is_sel: bool,
    is_hov: bool,
    leading_divider: bool,
    anim_frame: usize,
) -> Vec<Span<'static>> {
    let offline = !matches!(m.state.as_str(), "connected" | "connecting");
    let (icon, icon_col) = T::host_visual(m.key == MACHINE_LOCAL, offline);
    // Chrome Seamless single-tone host tabs: transparent idle (with 1px hairline dividers),
    // Mocha Base (`TERM_BG`) + Hub delicate cyan glass rim on selected (matching focused tonal panels),
    // Mantle (`TILE_BG`) lift on hover, and soft ruby tint when offline.
    let bg = if is_sel {
        Some(T::TERM_BG)
    } else if is_hov {
        Some(T::TILE_BG)
    } else if offline {
        Some(T::blend(T::RED, 0.11))
    } else {
        None
    };
    let label_fg = if is_sel || is_hov {
        T::TEXT
    } else if offline {
        T::OV1
    } else {
        T::SUB1
    };
    let left_cap = match bg {
        Some(cbg) if is_sel => T::pill_left_rail(cbg),
        Some(cbg) => T::pill_left(cbg),
        None if leading_divider => T::span_styled(
            T::VG_TAB_DIV.to_string(),
            Some(T::SURFACE1),
            None,
            false,
        ),
        None => Span::raw(" "),
    };
    let right_cap = match bg {
        Some(rbg) => T::pill_right(rbg),
        None => Span::raw(" "),
    };
    let mut segs = vec![
        left_cap,
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(icon_col),
            bg,
            false,
        ),
        T::span_styled(T::truncate(&m.label, 16), Some(label_fg), bg, is_sel),
    ];
    if m.state == "connecting" {
        segs.push(T::span_styled(
            format!(" {}", T::spinner_glyph(anim_frame)),
            Some(T::YELLOW),
            bg,
            false,
        ));
    } else if !offline && T::is_program_status(&m.status) {
        let (g, col) = T::state_glyph_with_progress(&m.status, None, anim_frame);
        let bold = matches!(m.status.as_str(), "error" | "blocked");
        segs.push(T::span_styled(format!(" {g}"), Some(col), bg, bold));
    }
    segs.push(right_cap);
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

    // Chrome Seamless host tabs: 0-col gap with subtle vertical hairline divider between
    // adjacent idle inactive hosts (hidden beside active, hovered, or offline hosts).
    let pill_widths: Vec<usize> = machines
        .iter()
        .map(|m| {
            let is_sel = m.key == active_host_key;
            let is_hov = ctrl.hover.host.as_deref() == Some(m.key.as_str()) && !is_sel;
            T::spans_width(&build_host_pill(m, is_sel, is_hov, false, ctrl.anim_frame))
        })
        .collect();

    let pill_budget = total_w.saturating_sub(2);
    let mut start = sel_idx;
    let mut end = sel_idx + 1;
    let mut used = pill_widths[sel_idx];
    loop {
        let mut grew = false;
        if end < machines.len() && used + pill_widths[end] <= pill_budget {
            used += pill_widths[end];
            end += 1;
            grew = true;
        }
        if start > 0 && used + pill_widths[start - 1] <= pill_budget {
            start -= 1;
            used += pill_widths[start];
            grew = true;
        }
        if !grew {
            break;
        }
    }

    let mut segs = vec![Span::raw(" ")];
    let mut x = 1u16;
    let mut prev_elevated = true;
    for (idx, m) in machines[start..end].iter().enumerate() {
        let is_sel = m.key == active_host_key;
        let is_hov = ctrl.hover.host.as_deref() == Some(m.key.as_str()) && !is_sel;
        let elevated = host_pill_elevated(m, is_sel, is_hov);
        let leading_divider = idx > 0 && !elevated && !prev_elevated;
        prev_elevated = elevated;
        let spans = build_host_pill(m, is_sel, is_hov, leading_divider, ctrl.anim_frame);
        let w = T::spans_width(&spans);
        hit_map.host_pills.push(Hit {
            rect: Rect::new(x, y, (w as u16).min(cols.saturating_sub(x)), host_bar_h),
            target: m.key.clone(),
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
    bg: Option<ratatui::style::Color>,
) -> Vec<Span<'static>> {
    let txt = match (has_above, has_below) {
        (true, true) => "↑↓",
        (true, false) => "↑",
        (false, true) => "↓",
        (false, false) => return Vec::new(),
    };
    vec![T::span_styled(
        txt,
        Some(if focused { T::SUB0 } else { T::OV1 }),
        bg,
        false,
    )]
}

pub(super) struct HiddenHeaderSpec {
    pub(super) header_rect: Rect,
    pub(super) inset: u16,
    pub(super) left_w: usize,
    pub(super) tucked: usize,
    pub(super) show_hidden: bool,
    pub(super) bg: Option<ratatui::style::Color>,
}

/// Build the top-right header combining the clickable `[👻 N]` hidden-sessions toggle
/// (registering `hit_map.hidden_toggle`) and any scroll indicator arrows.
pub(super) fn build_hidden_header_right(
    spec: HiddenHeaderSpec,
    scroll_hint: Vec<Span<'static>>,
    hit_map: &mut HitMap,
) -> Vec<Span<'static>> {
    let mut right_spans = Vec::new();
    let mut ghost_w = 0usize;
    if spec.tucked > 0 || spec.show_hidden {
        let (col, bold) = if spec.show_hidden {
            (T::CYAN, true)
        } else {
            (T::OV0, false)
        };
        let ghost = T::span_styled(
            format!(
                "{}{}{}",
                T::ICON_GHOST,
                T::icon_gap(T::ICON_GHOST),
                spec.tucked
            ),
            Some(col),
            spec.bg,
            bold,
        );
        ghost_w = T::display_width(ghost.content.as_ref());
        right_spans.push(ghost);
    }
    if !scroll_hint.is_empty() {
        if !right_spans.is_empty() {
            right_spans.push(T::span_styled(" ", None, spec.bg, false));
        }
        right_spans.extend(scroll_hint);
    }
    if ghost_w > 0
        && spec.header_rect.height >= 1
        && let Some(rx) = T::header_right_x(
            spec.header_rect,
            spec.inset,
            spec.left_w,
            T::spans_width(&right_spans),
        )
    {
        hit_map.hidden_toggle = Some(Rect::new(rx, spec.header_rect.y, ghost_w as u16, 1));
    }
    right_spans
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
