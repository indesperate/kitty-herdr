mod card;
mod inspector;
mod left;
mod overlays;
mod search;

use crate::hub::model::{
    DeleteTarget, FocusCol, FrameColors, FrameLayout, HUB_MIN_ROWS, Hit, HitMap, LeftRow,
    MACHINE_LOCAL, MachineItem, Mode, PrimaryOscIndex, actions_for, counts_from_primary,
    entry_machine, frame_colors, host_visual, right_actions_for, search_actions_for,
    tabs_and_panes_for_row,
};
use crate::hub::state::HubController;
use crate::hub::tiles::{MIN_TILE_W, TileRenderParams, draw_planned_tiles, plan_tabs_tiles};
use crate::protocol::{HUB_VIEW_SESSIONS, StatusEntry, StatusSnapshot, now_epoch_ms};
use crate::theme as T;
use inspector::{InspectedPane, render_inspector, resolve_inspected_pane};
use left::render_left_pane;
use overlays::{render_confirm_modal, render_prompt_modal, render_toast};
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::Color,
    text::Span,
};
use search::render_search_pane;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Snapshot lookups shared by the visible cards and inspector in a single frame.
struct FrameView<'a> {
    ctrl: &'a HubController,
    colors: FrameColors,
    now_ms: u64,
    osc_by_hc: HashMap<&'a str, &'a StatusEntry>,
    unseen_sessions: HashSet<&'a str>,
}

/// Format elapsed time since `status_since_ms` as compact `"12s"`, `"3m"`, `"1h"`, `"2d"`.
pub(crate) fn format_elapsed(status_since_ms: u64, now_ms: u64) -> Option<String> {
    if status_since_ms == 0 {
        return None;
    }
    let secs = now_ms.saturating_sub(status_since_ms) / 1000;
    if secs < 60 {
        Some(format!("{secs}s"))
    } else if secs < 3600 {
        Some(format!("{}m", secs / 60))
    } else if secs < 86_400 {
        Some(format!("{}h", secs / 3600))
    } else {
        Some(format!("{}d", secs / 86_400))
    }
}

/// Suggest a gentle redraw interval when Hub is visible with active elapsed timestamps.
pub(crate) fn elapsed_refresh_interval(snapshot: &StatusSnapshot) -> Option<Duration> {
    let now_ms = now_epoch_ms();
    let mut min_secs: Option<u64> = None;
    for e in &snapshot.entries {
        if e.status_since_ms > 0 && T::is_program_status(&e.state) {
            let secs = now_ms.saturating_sub(e.status_since_ms) / 1000;
            min_secs = Some(min_secs.map_or(secs, |cur| cur.min(secs)));
        }
    }
    match min_secs {
        None => None,
        Some(s) if s < 60 => Some(Duration::from_secs(1)),
        Some(_) => Some(Duration::from_secs(15)),
    }
}

fn global_status_spans(
    counts: T::StatusCounts,
    frame: usize,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
    let mut spans = counts.spans(frame, bg, false);
    if spans.is_empty() {
        spans.push(T::span_styled(T::ICON_CHECK, Some(T::GREEN), bg, false));
    }
    spans
}

fn summary_icon_span(status: &str, bg: Color, frame: usize) -> Option<Span<'static>> {
    T::is_program_status(status).then(|| {
        let (g, col) = T::state_glyph(status, frame);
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
    } else if !offline && let Some(st_seg) = summary_icon_span(&m.status, bg, anim_frame) {
        segs.push(st_seg);
    }
    segs.push(T::pill_right(bg));
    segs
}

fn render_host_bar(
    buf: &mut Buffer,
    area: Rect,
    machines: &[MachineItem],
    counts: T::StatusCounts,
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

    let active_host_key: &str = match &ctrl.mode {
        Mode::Search(s) => s
            .selected()
            .map(|it| entry_machine(&it.session_entry))
            .unwrap_or(ctrl.active_machine.as_str()),
        _ => ctrl.active_machine.as_str(),
    };
    let sel_idx = machines
        .iter()
        .position(|m| m.key == active_host_key)
        .unwrap_or(0);

    let attached = host_bar_h >= 2;
    let status = if attached {
        let mut s = vec![T::pill_left(T::TILE_BG)];
        s.extend(global_status_spans(
            counts,
            ctrl.anim_frame,
            Some(T::TILE_BG),
        ));
        s.push(T::pill_right(T::TILE_BG));
        s
    } else {
        global_status_spans(counts, ctrl.anim_frame, None)
    };
    let status_w = T::spans_width(&status);
    let right_reserve = if status_w > 0 && status_w + 4 < total_w {
        status_w + 3
    } else {
        0
    };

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

    let pill_budget = total_w.saturating_sub(2 + right_reserve);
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
    if right_reserve > 0 && left_used + status_w + 2 <= total_w {
        let gap = total_w.saturating_sub(left_used + status_w + 1);
        if gap > 0 {
            segs.push(Span::raw(" ".repeat(gap)));
        }
        segs.extend(status);
        segs.push(Span::raw(" "));
    } else {
        let tail = total_w.saturating_sub(left_used);
        if tail > 0 {
            segs.push(Span::raw(" ".repeat(tail)));
        }
    }
    T::render_attached_tab_bar(buf, area, segs);
}

fn scroll_indicator_spans(has_above: bool, has_below: bool, focused: bool) -> Vec<Span<'static>> {
    let txt = match (has_above, has_below) {
        (true, true) => "↑↓",
        (true, false) => "↑",
        (false, true) => "↓",
        (false, false) => return Vec::new(),
    };
    vec![T::span_fg(txt, if focused { T::SUB0 } else { T::OV1 })]
}

fn render_right_details(
    buf: &mut Buffer,
    panes_box: Rect,
    peek_box: Rect,
    peek_status: Vec<Span<'static>>,
    view: &FrameView<'_>,
    row: Option<&LeftRow>,
    hit_map: &mut HitMap,
) -> (Option<i64>, u16, usize) {
    let ctrl = view.ctrl;
    let fc = view.colors;
    let panes_col = if fc.f_panes { T::CYAN } else { T::SUB1 };
    let draw_panes_frame = |buf: &mut Buffer, scroll_hint: Vec<Span<'static>>| {
        T::draw_glass_frame(
            buf,
            panes_box,
            fc.panes,
            vec![T::span_styled(
                T::ICON_TAB,
                Some(panes_col),
                None,
                fc.f_panes,
            )],
            scroll_hint,
            None,
        );
    };

    let Some(row) = row else {
        draw_panes_frame(buf, Vec::new());
        render_inspector(buf, peek_box, None, view, peek_status, hit_map);
        let peek_area = peek_box.inner(Margin::new(1, 1));
        let msg = vec![
            T::span_fg("Press ", T::OV0),
            T::span_styled("a", Some(T::TEXT), None, true),
            T::span_fg(" or click ", T::OV0),
            T::span_styled("new", Some(T::GREEN), None, true),
            T::span_fg(" below to create a session", T::OV0),
        ];
        let pad = (peek_area.width as usize).saturating_sub(T::spans_width(&msg)) / 2;
        let mut line = vec![Span::raw(" ".repeat(pad))];
        line.extend(msg);
        T::render_spans(
            buf,
            peek_area.x,
            peek_area.y + peek_area.height / 2,
            peek_area.width,
            line,
            None,
        );
        return (None, 0, 0);
    };

    let (tabs, panes_by_hc) = tabs_and_panes_for_row(row, &ctrl.snapshot);
    let detail_focus = ctrl.focus_col == FocusCol::Panes;
    let hover_delete_key = match ctrl.hover.delete.as_ref() {
        Some(DeleteTarget::Tile(k)) => Some(k.as_str()),
        _ => None,
    };
    let mut params = TileRenderParams {
        tabs: &tabs,
        panes_by_hc: &panes_by_hc,
        session: &row.entry.session,
        detail_focus,
        reveal_focus: detail_focus && ctrl.reveal_selection,
        focus_idx: ctrl.detail_sel_idx,
        scroll_y: ctrl.panes_scroll,
        hover_key: &ctrl.hover.tile,
        hover_delete_key,
        highlight_hc_id: "",
        frame: ctrl.anim_frame,
    };
    let area = panes_box.inner(Margin::new(2, 1));
    // A collapsed Panes column still supplies a Peek target, but no hits.
    let expanded = area.width >= MIN_TILE_W;
    let plan_area = if expanded {
        area
    } else {
        Rect::new(0, 0, MIN_TILE_W, peek_box.height)
    };
    let plan = plan_tabs_tiles(plan_area, &params);
    let inspected = resolve_inspected_pane(row, view, &plan.tiles);
    let inspected_wid = inspected.as_ref().and_then(|ins| ins.window_id());
    let peek_scroll = render_inspector(
        buf,
        peek_box,
        inspected.as_ref().map(|ins| (row, ins)),
        view,
        peek_status,
        hit_map,
    );
    if let Some(ins) = inspected {
        params.highlight_hc_id = ins.hc_id;
        hit_map.inspected_entry = ins.pane.or(ins.osc).cloned();
        hit_map.inspected_session = row.entry.session.clone();
    }
    if !expanded {
        draw_panes_frame(buf, Vec::new());
        return (inspected_wid, 0, peek_scroll);
    }

    draw_panes_frame(
        buf,
        scroll_indicator_spans(plan.has_above, plan.has_below, fc.f_panes),
    );
    hit_map
        .delete_hits
        .extend(draw_planned_tiles(buf, area, &plan, &params));
    hit_map.tiles = plan.tiles;
    hit_map.panes_snap_ys = plan.snap_ys;
    (inspected_wid, plan.scroll_y, peek_scroll)
}

/// Lay out hits from the same spans that are painted. Dialog actions align
/// to the right, while the Hub actions start at the left margin.
fn render_buttons(
    buf: &mut Buffer,
    area: Rect,
    buttons: &[T::ActionBtn],
    hovered: &str,
    dialog: bool,
    compact: bool,
    hit_map: &mut HitMap,
) {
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

pub fn render_loading_frame(buf: &mut Buffer, area: Rect, frame: usize) -> FrameLayout {
    let cols = area.width.max(7);
    let rows = area.height.max(HUB_MIN_ROWS);
    T::draw_glass_frame(
        buf,
        Rect::new(0, 0, cols, rows),
        T::BORDER,
        Vec::new(),
        Vec::new(),
        None,
    );
    if rows >= 3 {
        T::render_spans(
            buf,
            1,
            1,
            cols.saturating_sub(2),
            vec![
                Span::raw(" "),
                T::span_fg(T::spinner_glyph(frame), T::state_color("working")),
            ],
            None,
        );
    }
    FrameLayout::default()
}

pub fn render_frame(buf: &mut Buffer, area: Rect, ctrl: &HubController) -> FrameLayout {
    render_frame_at(buf, area, ctrl, now_epoch_ms(), Instant::now())
}

fn render_frame_at(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    now_ms: u64,
    now: Instant,
) -> FrameLayout {
    let cols = area.width.max(7);
    let term_rows = area.height.max(HUB_MIN_ROWS);

    let machines = &ctrl.machines;
    let has_host_bar = machines.len() > 1 && term_rows >= 7;
    let host_bar_h: u16 = if has_host_bar {
        if term_rows >= 10 { 2 } else { 1 }
    } else {
        0
    };
    let box_y0: u16 = host_bar_h;
    let bar_y = term_rows.saturating_sub(1);
    let box_h = bar_y.saturating_sub(box_y0).max(3);
    let primary_osc = PrimaryOscIndex::build(&ctrl.snapshot.entries);
    let counts = counts_from_primary(&primary_osc.entries);

    // Independent rounded glass boxes (stacked Sessions/Inbox on left + Panes + Peek) with a 1-col gap.
    let gap: u16 = if cols >= 64 { 1 } else { 0 };
    let avail = (cols as usize).saturating_sub(6 + 2 * gap as usize).max(3);
    let left_w = ((avail * 20) / 100).clamp(1, 28) as u16;
    let panes_w = ((avail * 36) / 100).clamp(1, 54) as u16;
    let peek_w = (avail as u16).saturating_sub(left_w + panes_w).max(1);

    let left_box = Rect::new(0, box_y0, left_w + 2, box_h);
    let panes_box = Rect::new(left_box.right() + gap, box_y0, panes_w + 2, box_h);
    let peek_box = Rect::new(panes_box.right() + gap, box_y0, peek_w + 2, box_h);

    let margin = Margin::new(1, 1);
    let mut hit_map = HitMap {
        left: left_box.inner(margin),
        panes: panes_box.inner(margin),
        peek: peek_box.inner(margin),
        ..Default::default()
    };

    let view = FrameView {
        ctrl,
        colors: frame_colors(
            ctrl.focus_col,
            ctrl.focused_pane,
            matches!(ctrl.mode, Mode::Normal),
        ),
        now_ms,
        osc_by_hc: primary_osc.by_hc,
        unseen_sessions: primary_osc.unseen_sessions,
    };

    if has_host_bar {
        render_host_bar(
            buf,
            Rect::new(0, 0, cols, host_bar_h),
            machines,
            counts,
            ctrl,
            &mut hit_map,
        );
    }

    let peek_status = if has_host_bar {
        Vec::new()
    } else {
        global_status_spans(counts, ctrl.anim_frame, None)
    };

    let bar_area = Rect::new(1, bar_y, cols.saturating_sub(2), 1);

    if let Mode::Search(search_state) = &ctrl.mode {
        // 2-pane Quick Search: merge `left_box ∪ gap ∪ panes_box` into `search_box`
        // while keeping `peek_box` at the exact same Rect (`0`-cell movement).
        let search_box = Rect::new(0, box_y0, panes_box.right(), box_h);
        hit_map.left = Rect::default();
        hit_map.panes = Rect::default();

        let (search_scroll, cursor_xy) =
            render_search_pane(buf, search_box, search_state, &view, &mut hit_map);

        let (inspected_window_id, peek_scroll) = if let Some(item) = search_state.selected() {
            let temp_row = LeftRow {
                key: item.session_entry.key.clone(),
                pane: HUB_VIEW_SESSIONS,
                entry: item.session_entry.clone(),
                digit: None,
            };
            if let Some(ref pane) = item.preview_pane {
                let hc_id = pane.hc_id.as_str();
                let osc = view.osc_by_hc.get(hc_id).copied();
                let ins = InspectedPane {
                    hc_id,
                    osc,
                    pane: Some(pane),
                };
                let wid = ins.window_id();
                let p_scroll = render_inspector(
                    buf,
                    peek_box,
                    Some((&temp_row, &ins)),
                    &view,
                    peek_status,
                    &mut hit_map,
                );
                hit_map.inspected_entry = ins.pane.or(ins.osc).cloned();
                hit_map.inspected_session = item.session_name().to_owned();
                (wid, p_scroll)
            } else {
                let p_scroll =
                    render_inspector(buf, peek_box, None, &view, peek_status, &mut hit_map);
                (None, p_scroll)
            }
        } else {
            let p_scroll = render_inspector(buf, peek_box, None, &view, peek_status, &mut hit_map);
            (None, p_scroll)
        };

        let has_sel = search_state.selected().is_some();
        let has_hc = search_state
            .selected()
            .and_then(|it| it.preview_pane.as_ref())
            .is_some_and(|p| !p.hc_id.is_empty());
        let btns = search_actions_for(has_sel, has_hc, search_state.return_to_hub);
        render_buttons(
            buf,
            bar_area,
            btns,
            ctrl.hover.button,
            false,
            false,
            &mut hit_map,
        );
        render_toast(buf, hit_map.peek, ctrl, now, &mut hit_map);

        return FrameLayout {
            hit_map,
            sessions_scroll: ctrl.sessions_scroll,
            inbox_scroll: ctrl.inbox_scroll,
            search_scroll,
            panes_scroll: ctrl.panes_scroll,
            peek_scroll,
            cursor_xy,
            inspected_window_id,
        };
    }

    let (sessions_scroll, inbox_scroll) = render_left_pane(buf, left_box, &view, &mut hit_map);
    let cur = ctrl.current_row();
    let (inspected_window_id, panes_scroll, peek_scroll) = render_right_details(
        buf,
        panes_box,
        peek_box,
        peek_status,
        &view,
        cur,
        &mut hit_map,
    );

    let left_btns = actions_for(cur, ctrl.focus_col, &ctrl.snapshot);
    let right_btns = right_actions_for(ctrl.focus_col, ctrl.focused_pane, &ctrl.snapshot);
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
    let show_right = bw >= right_w + 14;
    let left_w = if show_right {
        bw.saturating_sub(right_w + 2) as u16
    } else {
        bar_area.width
    };
    render_buttons(
        buf,
        Rect::new(bar_area.x, bar_area.y, left_w, 1),
        left_btns,
        ctrl.hover.button,
        false,
        false,
        &mut hit_map,
    );
    if show_right {
        let rx = bar_area.right() - right_w as u16;
        render_buttons(
            buf,
            Rect::new(rx, bar_area.y, right_w as u16, 1),
            right_btns,
            ctrl.hover.button,
            true,
            right_compact,
            &mut hit_map,
        );
    }

    let cursor_xy = match &ctrl.mode {
        Mode::Prompt(prompt) => render_prompt_modal(buf, area, ctrl, prompt, &mut hit_map),
        Mode::ConfirmRm(confirm) => {
            render_confirm_modal(buf, area, ctrl, confirm, &mut hit_map);
            None
        }
        Mode::Normal | Mode::Search(_) => {
            render_toast(buf, hit_map.peek, ctrl, now, &mut hit_map);
            None
        }
    };

    FrameLayout {
        hit_map,
        sessions_scroll,
        inbox_scroll,
        search_scroll: 0,
        panes_scroll,
        peek_scroll,
        cursor_xy,
        inspected_window_id,
    }
}

#[cfg(test)]
mod tests {
    use super::inspector::build_inspector_header;
    use super::left::split_left_heights;
    use super::*;
    use crate::protocol::{HUB_VIEW_INBOX, HUB_VIEW_SESSIONS, SnapshotMessage, TabInfo};
    use ratatui::style::Modifier;
    use std::collections::HashMap;

    fn buf_text(buf: &Buffer, area: Rect) -> String {
        let mut out = String::new();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn format_elapsed_units() {
        let now = 1_000_000_000u64;
        assert_eq!(format_elapsed(0, now), None);
        assert_eq!(format_elapsed(now + 5_000, now), Some("0s".into()));
        assert_eq!(format_elapsed(now - 12_000, now), Some("12s".into()));
        assert_eq!(format_elapsed(now - 59_999, now), Some("59s".into()));
        assert_eq!(format_elapsed(now - 60_000, now), Some("1m".into()));
        assert_eq!(format_elapsed(now - 180_000, now), Some("3m".into()));
        assert_eq!(format_elapsed(now - 3_600_000, now), Some("1h".into()));
        assert_eq!(format_elapsed(now - 172_800_000, now), Some("2d".into()));
    }

    #[test]
    fn renders_elapsed_and_unseen_indicators_in_inbox_and_detail() {
        let now_ms = 1_700_000_000_000u64;
        let mut session_panes = HashMap::new();
        session_panes.insert(
            "dev".to_owned(),
            vec![StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                state: "done".into(),
                app: "claude".into(),
                title: "claude".into(),
                session: "dev".into(),
                window_id: Some(1),
                hc_id: "t1".into(),
                status_since_ms: now_ms - 180_000,
                unseen: true,
                ..Default::default()
            }],
        );
        let mut session_tabs = HashMap::new();
        session_tabs.insert(
            "dev".to_owned(),
            vec![TabInfo {
                panes: vec!["t1".into()],
                active_hc_id: "t1".into(),
                splits: None,
            }],
        );

        let snapshot = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    title: "dev".into(),
                    session: "dev".into(),
                    status_counts: vec![("done".into(), 1), ("working".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t1:".into(),
                    section: "osc".into(),
                    state: "done".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    msg: "all tests passed".into(),
                    session: "dev".into(),
                    window_id: Some(1),
                    hc_id: "t1".into(),
                    status_since_ms: now_ms - 180_000, // 3m
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t1:sub/1".into(),
                    section: "osc".into(),
                    state: "working".into(),
                    app: "claude".into(),
                    record_id: "sub/1".into(),
                    title: "indexer".into(),
                    session: "dev".into(),
                    window_id: Some(1),
                    hc_id: "t1".into(),
                    status_since_ms: now_ms - 12_000, // 12s
                    unseen: false,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t2:".into(),
                    section: "osc".into(),
                    state: "error".into(),
                    app: "codex".into(),
                    title: "codex".into(),
                    session: "dev".into(),
                    window_id: Some(2),
                    hc_id: "t2".into(),
                    status_since_ms: now_ms - 3_600_000, // 1h
                    unseen: true,
                    ..Default::default()
                },
            ],
            session_panes,
            session_tabs,
            machines: Vec::new(),
            error: String::new(),
            current_session: "dev".into(),
            ..Default::default()
        };
        let snap = SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
        };

        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 140, 26);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());

        let text = buf_text(&buf, area);
        assert!(text.contains("3m"), "expected 3m elapsed in:\n{text}");
        assert!(
            text.contains("12s"),
            "expected 12s sub-agent elapsed in:\n{text}"
        );
        assert!(text.contains("1h"), "expected 1h elapsed in:\n{text}");

        // Verify the unseen green dot renders bold in the detail pane for the selected done entry.
        let mut found_green_unseen_dot = false;
        for y in 1..area.height - 2 {
            for x in layout.hit_map.left.right() + 1..area.width - 1 {
                let cell = &buf[(x, y)];
                if cell.symbol() == "●"
                    && cell.fg == T::GREEN
                    && cell.modifier.contains(Modifier::BOLD)
                {
                    found_green_unseen_dot = true;
                }
            }
        }
        assert!(
            found_green_unseen_dot,
            "expected bold green unseen dot in detail pane:\n{text}"
        );

        // Narrow viewport degrades gracefully without panicking.
        let narrow = Rect::new(0, 0, 38, 16);
        let mut narrow_buf = Buffer::empty(narrow);
        let _ = render_frame_at(&mut narrow_buf, narrow, &ctrl, now_ms, Instant::now());
    }

    #[test]
    fn idle_entry_suppresses_elapsed_and_unseen_dot() {
        let now_ms = 1_700_000_000_000u64;
        let snapshot = StatusSnapshot {
            entries: vec![StatusEntry {
                key: "osc:t9:".into(),
                section: "osc".into(),
                state: "idle".into(),
                app: "bash".into(),
                title: "bash".into(),
                session: "dev".into(),
                window_id: Some(9),
                hc_id: "t9".into(),
                status_since_ms: now_ms - 45_000,
                unseen: true,
                ..Default::default()
            }],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: Vec::new(),
            error: String::new(),
            current_session: "dev".into(),
            ..Default::default()
        };
        let snap = SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
        };
        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 100, 20);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
        let text = buf_text(&buf, area);
        assert!(
            !text.contains("45s"),
            "idle entry must not show elapsed:\n{text}"
        );
        // Check both the inbox card in the left column and the detail status line.
        let left_area = Rect::new(
            layout.hit_map.left.x,
            1,
            layout.hit_map.left.width,
            area.height - 4,
        );
        let left_text = buf_text(&buf, left_area);
        assert!(
            !left_text.contains('●'),
            "idle inbox card must not show unseen dot:\n{left_text}"
        );
        let idle_line = text
            .lines()
            .find(|l| l.contains("idle"))
            .expect("detail pane renders idle status chip");
        assert!(
            !idle_line.contains('●'),
            "idle status line must not show unseen dot:\n{idle_line}"
        );
    }

    #[test]
    fn live_inspector_colors_status_tiles_and_follows_focus() {
        let now_ms = 1_700_000_000_000u64;
        let mut session_panes = HashMap::new();
        session_panes.insert(
            "dev".to_owned(),
            vec![
                StatusEntry {
                    key: "pane:t1".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "nvim".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app".into(),
                    window_id: Some(1),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app".into(),
                    window_id: Some(2),
                    hc_id: "t2".into(),
                    status_since_ms: now_ms - 180_000,
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t3".into(),
                    section: "pane".into(),
                    state: "error".into(),
                    app: "cargo".into(),
                    title: "oscrun cargo".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app/crates".into(),
                    window_id: Some(3),
                    hc_id: "t3".into(),
                    status_since_ms: now_ms - 18_000,
                    unseen: true,
                    ..Default::default()
                },
            ],
        );
        let mut session_tabs = HashMap::new();
        session_tabs.insert(
            "dev".to_owned(),
            vec![TabInfo {
                panes: vec!["t1".into(), "t2".into(), "t3".into()],
                active_hc_id: "t1".into(),
                splits: None,
            }],
        );
        let snapshot = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "sess:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    title: "dev".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app".into(),
                    status_counts: vec![("blocked".into(), 1), ("error".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t2:".into(),
                    section: "osc".into(),
                    state: "blocked".into(),
                    kind: Some("permission".into()),
                    app: "claude".into(),
                    title: "claude".into(),
                    msg: "Allow cargo test?".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app".into(),
                    window_id: Some(2),
                    hc_id: "t2".into(),
                    status_since_ms: now_ms - 180_000,
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t3:".into(),
                    section: "osc".into(),
                    state: "error".into(),
                    app: "cargo".into(),
                    title: "oscrun cargo".into(),
                    msg: "build failed exit 101".into(),
                    session: "dev".into(),
                    cwd: "/home/user/code/app/crates".into(),
                    window_id: Some(3),
                    hc_id: "t3".into(),
                    status_since_ms: now_ms - 18_000,
                    unseen: true,
                    ..Default::default()
                },
            ],
            session_panes,
            session_tabs,
            machines: Vec::new(),
            error: String::new(),
            current_session: "dev".into(),
            ..Default::default()
        };
        let snap = SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        };
        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 136, 24);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
        assert_eq!(layout.inspected_window_id, Some(2));
        ctrl.commit_render(layout);

        // 3-column Sessions | Panes | Peek proportions (single-host hides top host bar -> body_y0 = 1).
        assert!(ctrl.hit_map.host_pills.is_empty());
        assert_eq!(ctrl.hit_map.left.y, 1);
        let left_w = ctrl.hit_map.left.width;
        let panes_w = ctrl.hit_map.panes.width;
        assert!(
            (24..=28).contains(&left_w) && (40..=54).contains(&panes_w),
            "expected spacious 3-column Sessions | Panes | Peek at 136w, got left={left_w} panes={panes_w}"
        );

        // Feed live ANSI terminal preview for blocked pane `t2` (window_id = 2).
        assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
            window_id: 2,
            lines: vec![
                "\x1b[1;33mDo you want to proceed?\x1b[0m".into(),
                "\x1b[38:2:148:226:213m❯ 1. Yes\x1b[0m".into(),
            ],
        }));
        let mut buf_live = Buffer::empty(area);
        let layout = render_frame_at(&mut buf_live, area, &ctrl, now_ms, Instant::now());
        let right_area = Rect::new(
            layout.hit_map.panes.x,
            layout.hit_map.left.y,
            area.width.saturating_sub(layout.hit_map.panes.x + 1),
            layout.hit_map.left.height,
        );
        let right_text = buf_text(&buf_live, right_area);

        let header_line = right_text
            .lines()
            .find(|l| l.contains("t2") && l.contains("app"))
            .unwrap_or("");
        assert!(
            header_line.contains(T::VG_ATTACHED)
                && right_text.contains("BLOCKED")
                && right_text.contains("Allow cargo test?")
                && right_text.contains("Do you want to proceed?")
                && right_text.contains("❯ 1. Yes"),
            "expected OSC + live ANSI Peek in 3-col layout:\n{right_text}"
        );
        assert!(
            right_text.contains(T::VG_CAP_TL)
                && right_text.contains(T::VG_CAP_TOP)
                && right_text.contains(T::VG_CAP_TR)
                && right_text.contains(T::VG_CAP_BL)
                && right_text.contains(T::VG_CAP_BOT)
                && right_text.contains(T::VG_CAP_BR),
            "expected Kitty Glyph Protocol SVG card caps in Peek:\n{right_text}"
        );

        let mut found_cwd_chip_bg = false;
        for y in right_area.top()..right_area.bottom() {
            for x in right_area.left()..right_area.right() {
                if buf_live[(x, y)].bg == T::blend(T::PEACH, 0.22) {
                    found_cwd_chip_bg = true;
                }
            }
        }
        assert!(
            found_cwd_chip_bg,
            "expected two-tone peach cwd chip on Peek header:\n{right_text}"
        );

        // 3 independent precision glass boxes with Left active in CYAN and Panes/Peek in BORDER.
        let top_row: String = (0..area.width).map(|x| buf_live[(x, 0)].symbol()).collect();
        let bot_box_row: String = (0..area.width)
            .map(|x| buf_live[(x, layout.hit_map.left.bottom())].symbol())
            .collect();
        assert_eq!(
            top_row.matches(T::VG_FRAME_TL).count(),
            3,
            "expected 3 precision glass boxes:\n{top_row}"
        );
        assert_eq!(
            top_row.matches(T::VG_FRAME_TR).count(),
            3,
            "expected 3 precision glass boxes:\n{top_row}"
        );
        assert_eq!(
            bot_box_row.matches(T::VG_FRAME_BL).count(),
            3,
            "expected 3 precision glass box bottoms:\n{bot_box_row}"
        );
        assert_eq!(
            bot_box_row.matches(T::VG_FRAME_BR).count(),
            3,
            "expected 3 precision glass box bottoms:\n{bot_box_row}"
        );
        assert_eq!(buf_live[(0, 0)].fg, T::CYAN);
        assert_eq!(buf_live[(layout.hit_map.panes.x - 1, 0)].fg, T::BORDER);

        // Selected session row with error+blocked syncs highlight background to highest_status (RED) and pulses.
        let left_mid_y = layout.hit_map.left.y + 1;
        let left_cell = &buf_live[(layout.hit_map.left.x + 2, left_mid_y)];
        assert_eq!(left_cell.bg, T::surface_bg("error", 0, true, true, false));
        assert_eq!(
            buf_live[(layout.hit_map.left.x + 1, layout.hit_map.left.y)].symbol(),
            T::VG_CAP_TL.to_string()
        );

        // Blocked tile (`t2`) has a yellow-tinted glass background and single flush col-0 rail that pulses.
        let t2_tile = layout
            .hit_map
            .tiles
            .iter()
            .find(|t| t.entry.hc_id == "t2")
            .expect("t2 tile");
        let cy = t2_tile.rect.y
            + if t2_tile.rect.height >= 3 {
                (t2_tile.rect.height - 1) / 2
            } else {
                0
            };
        assert_eq!(
            buf_live[(t2_tile.rect.x, t2_tile.rect.y)].symbol(),
            T::VG_CAP_TL.to_string()
        );
        let bar_cell = &buf_live[(t2_tile.rect.x, cy)];
        assert_eq!(bar_cell.symbol(), T::VG_GUTTER_BAR.to_string());
        assert_eq!(bar_cell.fg, T::OV1);
        assert_eq!(bar_cell.bg, T::surface_bg("blocked", 0, true, false, false));
        assert_eq!(buf_live[(t2_tile.rect.x + 1, cy)].symbol(), "2");
        assert_eq!(buf_live[(t2_tile.rect.x + 1, cy)].fg, T::TEXT);

        ctrl.anim_frame = 15;
        let mut buf_pulse = Buffer::empty(area);
        let _ = render_frame_at(&mut buf_pulse, area, &ctrl, now_ms, Instant::now());
        assert_ne!(
            buf_pulse[(layout.hit_map.left.x + 2, left_mid_y)].bg,
            left_cell.bg,
            "error session card bg should pulse"
        );
        assert_ne!(
            buf_pulse[(t2_tile.rect.x, cy)].bg,
            bar_cell.bg,
            "blocked pane tile bg should pulse"
        );
        ctrl.anim_frame = 0;

        // Focusing tile 3 (`t3`, error) switches inspected_window_id to 3 and renders cargo error + preview.
        ctrl.focus_col = FocusCol::Panes;
        ctrl.detail_sel_idx = 2;
        let mut buf2 = Buffer::empty(area);
        let l2 = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
        assert_eq!(l2.inspected_window_id, Some(3));
        ctrl.commit_render(l2);
        assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
            window_id: 3,
            lines: vec!["\x1b[1;31merror[E0308]\x1b[0m: mismatched types".into()],
        }));
        let mut buf2b = Buffer::empty(area);
        let _ = render_frame_at(&mut buf2b, area, &ctrl, now_ms, Instant::now());
        let right_text2 = buf_text(&buf2b, right_area);
        assert!(
            right_text2.contains("t3")
                && right_text2.contains("ERROR")
                && right_text2.contains("build failed exit 101")
                && right_text2.contains("error[E0308]: mismatched types"),
            "expected live Peek to follow focused tile 3:\n{right_text2}"
        );

        // Focusing plain shell tile 1 (`t1`) renders pure ANSI terminal output in Peek.
        ctrl.detail_sel_idx = 0;
        let mut buf3 = Buffer::empty(area);
        let l3 = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
        assert_eq!(l3.inspected_window_id, Some(1));
        ctrl.commit_render(l3);
        assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
            window_id: 1,
            lines: vec!["\x1b[32m~/app\x1b[0m ❯ git status".into()],
        }));
        let mut buf3b = Buffer::empty(area);
        let _ = render_frame_at(&mut buf3b, area, &ctrl, now_ms, Instant::now());
        let right_text3 = buf_text(&buf3b, right_area);
        let t1_hdr = right_text3
            .lines()
            .find(|l| l.contains("t1") && l.contains("app"))
            .unwrap_or("");
        assert!(
            t1_hdr.contains(T::VG_ATTACHED) && right_text3.contains("git status"),
            "expected plain tile 1 to show attached `t1` header and live ANSI output:\n{right_text3}"
        );

        // Narrower 3-column window (100 cols) still renders live Peek cleanly.
        let narrow = Rect::new(0, 0, 100, 22);
        let mut buf_n = Buffer::empty(narrow);
        let _ = render_frame_at(&mut buf_n, narrow, &ctrl, now_ms, Instant::now());
        let n_text = buf_text(&buf_n, narrow);
        assert!(
            n_text.contains("git status"),
            "narrow 3-col layout missing preview:\n{n_text}"
        );

        // Detached pane (`window_id: None`) renders VG_DETACHED `t1` header and detached peek hint.
        ctrl.snapshot.session_panes.get_mut("dev").unwrap()[0].window_id = None;
        let mut buf4 = Buffer::empty(area);
        let l4 = render_frame_at(&mut buf4, area, &ctrl, now_ms, Instant::now());
        assert_eq!(l4.inspected_window_id, None);
        let right_text4 = buf_text(&buf4, right_area);
        let det_hdr = right_text4
            .lines()
            .find(|l| l.contains("t1") && l.contains("app"))
            .unwrap_or("");
        assert!(
            det_hdr.contains(T::VG_DETACHED)
                && !det_hdr.contains(T::VG_ATTACHED)
                && right_text4.contains("detached · press p to peek"),
            "expected detached tile 1 to show detached `t1` and detached peek hint:\n{right_text4}"
        );
    }

    #[test]
    fn hub_animates_error_and_keeps_working_peek_neutral() {
        use crate::hub::model::has_animated_entries;

        for (st, want) in [
            ("error", true),
            ("blocked", true),
            ("working", true),
            ("done", false),
            ("idle", false),
        ] {
            let mut snap = StatusSnapshot::default();
            snap.entries.push(StatusEntry {
                section: "osc".into(),
                session: "dev".into(),
                hc_id: "t1".into(),
                state: st.into(),
                ..Default::default()
            });
            assert_eq!(
                has_animated_entries(&snap),
                want,
                "animation gating for {st}"
            );
        }

        // Focused working pane renders a single CYAN VG_GUTTER_BAR and neutral TILE_BG Peek card
        // with capsule progress bar, curved sub-agent tree connectors, and radial progress donuts.
        let mut ctrl = HubController::new("sessions");
        assert_eq!(ctrl.anim_frame, 0);
        ctrl.advance_anim();
        assert_eq!(
            ctrl.anim_frame, 1,
            "30 FPS Hub advances 1 frame per 33ms tick"
        );
        ctrl.anim_frame = 1259;
        ctrl.advance_anim();
        assert_eq!(ctrl.anim_frame, 0, "anim_frame wraps cleanly at LCM 1260");

        let now_ms = 5_000_000u64;
        let mut snap = StatusSnapshot::default();
        snap.entries.push(StatusEntry {
            section: "session".into(),
            session: "dev".into(),
            state: "open".into(),
            cwd: "/tmp/app".into(),
            ..Default::default()
        });
        snap.entries.push(StatusEntry {
            key: "osc:t1".into(),
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            app: "claude".into(),
            title: "claude".into(),
            state: "working".into(),
            msg: "Compiling".into(),
            kind: Some("bash".into()),
            progress: Some(75),
            window_id: Some(1),
            status_since_ms: now_ms - 10_000,
            ..Default::default()
        });
        snap.entries.push(StatusEntry {
            key: "osc:t1:sub/1".into(),
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            record_id: "sub/1".into(),
            app: "claude".into(),
            title: "tests".into(),
            state: "working".into(),
            progress: Some(50),
            window_id: Some(1),
            status_since_ms: now_ms - 5_000,
            ..Default::default()
        });
        snap.entries.push(StatusEntry {
            key: "osc:t1:sub/2".into(),
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            record_id: "sub/2".into(),
            app: "claude".into(),
            title: "lint".into(),
            state: "done".into(),
            window_id: Some(1),
            status_since_ms: now_ms - 2_000,
            ..Default::default()
        });
        snap.session_panes.insert(
            "dev".into(),
            vec![StatusEntry {
                section: "pane".into(),
                session: "dev".into(),
                hc_id: "t1".into(),
                app: "claude".into(),
                title: "claude".into(),
                state: "working".into(),
                progress: Some(75),
                window_id: Some(1),
                ..Default::default()
            }],
        );
        snap.session_tabs.insert(
            "dev".into(),
            vec![TabInfo {
                active_hc_id: "t1".into(),
                panes: vec!["t1".into()],
                ..Default::default()
            }],
        );
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snap,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });
        ctrl.focus_col = FocusCol::Panes;
        ctrl.anim_frame = 2;

        let area = Rect::new(0, 0, 120, 22);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
        let tile = &layout.hit_map.tiles[0];
        let cy = tile.rect.y
            + if tile.rect.height >= 3 {
                (tile.rect.height - 1) / 2
            } else {
                0
            };
        let expected_rail = if tile.rect.height >= 3 {
            T::rail_char(
                (cy - tile.rect.y).saturating_sub(1) as usize,
                (tile.rect.height - 2) as usize,
            )
        } else {
            T::rail_char((cy - tile.rect.y) as usize, tile.rect.height as usize)
        };
        assert_eq!(buf[(tile.rect.x, cy)].symbol(), expected_rail.to_string());
        assert_eq!(buf[(tile.rect.x, cy)].fg, T::CYAN);
        assert_eq!(buf[(tile.rect.x + 1, cy)].symbol(), "1");
        assert_eq!(buf[(tile.rect.x + 1, cy)].fg, T::CYAN);

        let tile_row: String = (tile.rect.x..tile.rect.right())
            .map(|x| buf[(x, cy)].symbol())
            .collect();
        assert!(
            tile_row.contains(T::donut_char(75)) && tile_row.contains("75%"),
            "pane tile should display 75% radial donut and percentage: {tile_row:?}"
        );
        assert!(
            !tile_row.contains(T::spinner_char(2)),
            "pane tile should not duplicate running wave alongside 75% donut: {tile_row:?}"
        );

        let inbox_hit = layout
            .hit_map
            .left_rows
            .iter()
            .find(|h| h.target == "osc:t1")
            .expect("osc:t1 inbox card hit");
        let inbox_txt = buf_text(&buf, inbox_hit.rect);
        assert!(
            inbox_txt.contains(T::donut_char(75)),
            "inbox card should display 75% radial donut: {inbox_txt:?}"
        );
        assert!(
            !inbox_txt.contains(T::spinner_char(2)),
            "inbox card should not duplicate running wave alongside 75% donut: {inbox_txt:?}"
        );

        let right_area = Rect::new(
            layout.hit_map.panes.right(),
            layout.hit_map.left.y,
            area.width - layout.hit_map.panes.right(),
            layout.hit_map.left.height,
        );
        let peek_txt = buf_text(&buf, right_area);
        assert!(
            peek_txt.contains(T::VG_PROG_L_FULL) && !peek_txt.contains('━'),
            "Peek should render capsule progress bar instead of '━':\n{peek_txt}"
        );
        assert!(
            peek_txt.contains(T::VG_TREE_TEE) && peek_txt.contains(T::VG_TREE_END),
            "Peek sub-agents should use curved VG_TREE_TEE and VG_TREE_END:\n{peek_txt}"
        );
        let sub_line = peek_txt
            .lines()
            .find(|l| l.contains("tests"))
            .expect("Peek sub-agent line for tests");
        assert!(
            sub_line.contains(T::donut_char(50)) && sub_line.contains("50%"),
            "Peek working sub-agent should render 50% radial donut and label: {sub_line:?}"
        );
        assert!(
            !sub_line.contains(T::spinner_char(2)),
            "Peek working sub-agent should not duplicate running wave alongside 50% donut: {sub_line:?}"
        );
        assert!(
            peek_txt.contains(T::VG_RAIL_TOP)
                && peek_txt.contains(T::VG_RAIL_MID)
                && peek_txt.contains(T::VG_RAIL_BOT)
                && !peek_txt.contains(T::VG_GUTTER_BAR),
            "Multi-row Peek rail should use seamless VG_RAIL_TOP/MID/BOT instead of notched VG_GUTTER_BAR:\n{peek_txt}"
        );

        // Locate "WORKING" in Peek and verify both card bg and status label bg are neutral TILE_BG.
        let working_pos = (0..area.height)
            .find_map(|y| {
                (layout.hit_map.panes.right()..area.width.saturating_sub(6)).find_map(|x| {
                    let word: String = (0..7).map(|i| buf[(x + i, y)].symbol()).collect();
                    (word == "WORKING").then_some((x, y))
                })
            })
            .expect("WORKING label in Peek");
        assert_eq!(buf[working_pos].bg, T::TILE_BG);
    }

    #[test]
    fn stacked_left_boxes_and_distinct_3row_inbox_cards() {
        let now_ms = 2_000_000_000u64;
        let snapshot = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "sess:alpha".into(),
                    section: "session".into(),
                    state: "open".into(),
                    title: "alpha".into(),
                    session: "alpha".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "sess:beta".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    title: "beta".into(),
                    session: "beta".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:p1:".into(),
                    section: "osc".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "alpha".into(),
                    window_id: Some(11),
                    hc_id: "p1".into(),
                    status_since_ms: now_ms - 60_000,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:p2:".into(),
                    section: "osc".into(),
                    state: "done".into(),
                    app: "pi".into(),
                    title: "pi".into(),
                    session: "alpha".into(),
                    window_id: Some(12),
                    hc_id: "p2".into(),
                    status_since_ms: now_ms - 120_000,
                    ..Default::default()
                },
            ],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: Vec::new(),
            error: String::new(),
            current_session: "alpha".into(),
            ..Default::default()
        };

        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });

        let area = Rect::new(0, 0, 120, 24);
        let mut buf_sess = Buffer::empty(area);
        let layout = render_frame_at(&mut buf_sess, area, &ctrl, now_ms, Instant::now());
        let left_right_x = layout.hit_map.left.right();
        let inbox_top_y = layout
            .hit_map
            .left_div_y
            .expect("expected stacked inbox box");

        // Two stacked rounded glass boxes on Left: sessions bottom at inbox_top_y - 1, inbox top at inbox_top_y.
        assert_eq!(
            buf_sess[(0, inbox_top_y - 1)].symbol(),
            T::VG_FRAME_BL.to_string()
        );
        assert_eq!(
            buf_sess[(left_right_x, inbox_top_y - 1)].symbol(),
            T::VG_FRAME_BR.to_string()
        );
        assert_eq!(
            buf_sess[(0, inbox_top_y)].symbol(),
            T::VG_FRAME_TL.to_string()
        );
        assert_eq!(
            buf_sess[(left_right_x, inbox_top_y)].symbol(),
            T::VG_FRAME_TR.to_string()
        );

        // Focus in Sessions -> sessions_box CYAN, inbox_box BORDER.
        assert_eq!(buf_sess[(0, 0)].fg, T::CYAN);
        assert_eq!(buf_sess[(0, inbox_top_y)].fg, T::BORDER);

        // Both Sessions and Inbox share uniform TILE_BG, exclusive CYAN selection rail, and visible shortcut digits.
        let card_x0 = layout.hit_map.left.x + 1;
        let sess1_mid_y = layout.hit_map.left.y + 1;
        assert_eq!(
            buf_sess[(card_x0, sess1_mid_y)].symbol(),
            T::VG_GUTTER_BAR.to_string()
        );
        assert_eq!(buf_sess[(card_x0, sess1_mid_y)].fg, T::CYAN);
        assert_eq!(buf_sess[(card_x0 + 1, sess1_mid_y)].symbol(), "1");
        assert_eq!(buf_sess[(card_x0 + 1, sess1_mid_y)].fg, T::CYAN);
        assert_eq!(
            buf_sess[(card_x0 + 3, sess1_mid_y)].symbol(),
            T::VG_ATTACHED.to_string()
        );
        assert_eq!(buf_sess[(card_x0 + 3, sess1_mid_y)].fg, T::GREEN);

        let sess2_mid_y = layout.hit_map.left.y + 4;
        assert_eq!(buf_sess[(card_x0, sess2_mid_y)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, sess2_mid_y)].symbol(), "2");
        assert_eq!(buf_sess[(card_x0 + 1, sess2_mid_y)].bg, T::TILE_BG);
        assert_eq!(
            buf_sess[(card_x0 + 1, sess2_mid_y)].fg,
            T::blend(T::MAUVE, 0.72)
        );
        assert_eq!(
            buf_sess[(card_x0 + 3, sess2_mid_y)].symbol(),
            T::VG_DETACHED.to_string()
        );
        assert_eq!(buf_sess[(card_x0 + 3, sess2_mid_y)].fg, T::OV1);

        let inbox1_top = inbox_top_y + 1;
        let inbox1_mid = inbox1_top + 1;
        let inbox1_bot = inbox1_top + 2;
        assert_eq!(
            buf_sess[(card_x0, inbox1_top)].symbol(),
            T::VG_CAP_TL.to_string()
        );
        assert_eq!(
            buf_sess[(card_x0, inbox1_bot)].symbol(),
            T::VG_CAP_BL.to_string()
        );
        // Unselected blocked Inbox card has NO col-0 rail (rail marks selection only) + muted MAUVE digit '1'.
        assert_eq!(buf_sess[(card_x0, inbox1_mid)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, inbox1_mid)].symbol(), "1");
        assert_eq!(
            buf_sess[(card_x0 + 1, inbox1_mid)].fg,
            T::blend(T::MAUVE, 0.44)
        );
        let row1_bars = (card_x0..left_right_x)
            .filter(|&x| buf_sess[(x, inbox1_mid)].symbol() == T::VG_GUTTER_BAR.to_string())
            .count();
        assert_eq!(row1_bars, 0);

        let inbox2_top = inbox1_top + 3;
        let inbox2_mid = inbox2_top + 1;
        let inbox2_bot = inbox2_top + 2;
        assert_eq!(
            buf_sess[(card_x0, inbox2_top)].symbol(),
            T::VG_CAP_TL.to_string()
        );
        assert_eq!(
            buf_sess[(card_x0, inbox2_bot)].symbol(),
            T::VG_CAP_BL.to_string()
        );
        // Calm unselected done Inbox card shares TILE_BG with unboxed MAUVE digit '2' and no rail.
        assert_eq!(buf_sess[(card_x0, inbox2_mid)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, inbox2_mid)].symbol(), "2");
        assert_eq!(buf_sess[(card_x0 + 1, inbox2_mid)].bg, T::TILE_BG);
        assert_eq!(
            buf_sess[(card_x0 + 1, inbox2_mid)].fg,
            T::blend(T::MAUVE, 0.44)
        );

        // Switch focus to Inbox -> sessions_box dims to BORDER, inbox_box glows CYAN, selected blocked card gets CYAN rail + CYAN digit.
        assert!(ctrl.focus_section(HUB_VIEW_INBOX));
        let mut buf_inbox = Buffer::empty(area);
        let _ = render_frame_at(&mut buf_inbox, area, &ctrl, now_ms, Instant::now());
        assert_eq!(buf_inbox[(0, 0)].fg, T::BORDER);
        assert_eq!(buf_inbox[(0, inbox_top_y)].fg, T::CYAN);
        assert_eq!(buf_inbox[(card_x0, sess1_mid_y)].symbol(), " ");
        assert_eq!(
            buf_inbox[(card_x0 + 1, sess2_mid_y)].fg,
            T::blend(T::MAUVE, 0.44)
        );
        assert_eq!(
            buf_inbox[(card_x0, inbox1_mid)].symbol(),
            T::VG_GUTTER_BAR.to_string()
        );
        assert_eq!(buf_inbox[(card_x0, inbox1_mid)].fg, T::CYAN);
        assert_eq!(buf_inbox[(card_x0 + 1, inbox1_mid)].symbol(), "1");
        assert_eq!(buf_inbox[(card_x0 + 1, inbox1_mid)].fg, T::CYAN);
        let sel_row_bars = (card_x0..left_right_x)
            .filter(|&x| buf_inbox[(x, inbox1_mid)].symbol() == T::VG_GUTTER_BAR.to_string())
            .count();
        assert_eq!(sel_row_bars, 1);
        assert_eq!(
            buf_inbox[(card_x0 + 1, inbox2_mid)].fg,
            T::blend(T::MAUVE, 0.72)
        );

        // Ultra-cramped fallback (height = 5) degrades cleanly without panicking.
        let tiny = Rect::new(0, 0, 80, 5);
        let mut tiny_buf = Buffer::empty(tiny);
        let _ = render_frame_at(&mut tiny_buf, tiny, &ctrl, now_ms, Instant::now());
    }

    #[test]
    fn inspector_header_renders_program_chip_for_osc_and_plain_panes() {
        let now_ms = 5_000_000u64;
        let mut snap = StatusSnapshot::default();
        snap.entries.push(StatusEntry {
            section: "session".into(),
            session: "dev".into(),
            state: "open".into(),
            cwd: "/srv/repo".into(),
            ..Default::default()
        });
        snap.entries.push(StatusEntry {
            key: "osc:t2".into(),
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t2".into(),
            app: "claude".into(),
            title: "Fix push".into(),
            state: "working".into(),
            msg: "Running checks".into(),
            cwd: "/srv/repo".into(),
            window_id: Some(2),
            status_since_ms: now_ms - 5_000,
            ..Default::default()
        });
        snap.session_panes.insert(
            "dev".into(),
            vec![
                StatusEntry {
                    key: "pane:t1".into(),
                    section: "pane".into(),
                    session: "dev".into(),
                    hc_id: "t1".into(),
                    title: "btop".into(),
                    cwd: "/srv/repo".into(),
                    window_id: Some(1),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    session: "dev".into(),
                    hc_id: "t2".into(),
                    app: "claude".into(),
                    title: "Fix push".into(),
                    state: "working".into(),
                    cwd: "/srv/repo".into(),
                    window_id: Some(2),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t3".into(),
                    section: "pane".into(),
                    session: "dev".into(),
                    hc_id: "t3".into(),
                    title: "~/go".into(),
                    cwd: "/srv/go".into(),
                    window_id: Some(3),
                    ..Default::default()
                },
            ],
        );
        snap.session_tabs.insert(
            "dev".into(),
            vec![TabInfo {
                active_hc_id: "t1".into(),
                panes: vec!["t1".into(), "t2".into(), "t3".into()],
                ..Default::default()
            }],
        );

        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snap,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });
        ctrl.focus_col = FocusCol::Panes;

        // 1. Plain non-OSC `btop` pane shows [attach t1] [btop icon + btop] ... [folder /srv/repo].
        ctrl.detail_sel_idx = 0;
        let area = Rect::new(0, 0, 140, 22);
        let mut buf1 = Buffer::empty(area);
        let l1 = render_frame_at(&mut buf1, area, &ctrl, now_ms, Instant::now());
        let right1 = Rect::new(
            l1.hit_map.panes.right(),
            l1.hit_map.left.y,
            area.width - l1.hit_map.panes.right(),
            l1.hit_map.left.height,
        );
        let txt1 = buf_text(&buf1, right1);
        let hdr1 = txt1.lines().find(|l| l.contains("t1")).unwrap_or("");
        assert!(
            hdr1.contains(T::VG_ATTACHED)
                && hdr1.contains(crate::icons::ICON_PROG_BTOP.trim())
                && hdr1.contains("btop")
                && hdr1.contains("repo"),
            "expected btop program chip in plain pane Inspector header:\n{txt1}"
        );

        // 2. OSC 7501 `claude` pane shows [attach t2] [claude icon + claude] ... [folder /srv/repo].
        ctrl.detail_sel_idx = 1;
        let mut buf2 = Buffer::empty(area);
        let l2 = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
        let right2 = Rect::new(
            l2.hit_map.panes.right(),
            l2.hit_map.left.y,
            area.width - l2.hit_map.panes.right(),
            l2.hit_map.left.height,
        );
        let txt2 = buf_text(&buf2, right2);
        let hdr2 = txt2.lines().find(|l| l.contains("t2")).unwrap_or("");
        assert!(
            hdr2.contains(T::VG_ATTACHED)
                && hdr2.contains(crate::icons::ICON_PROG_CLAUDE.trim())
                && hdr2.contains("claude"),
            "expected claude program chip in OSC pane Inspector header:\n{txt2}"
        );

        // 3. Directory-path title (`~/go`) does not emit a duplicate or false-matched Go chip.
        ctrl.detail_sel_idx = 2;
        let mut buf3 = Buffer::empty(area);
        let l3 = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
        let right3 = Rect::new(
            l3.hit_map.panes.right(),
            l3.hit_map.left.y,
            area.width - l3.hit_map.panes.right(),
            l3.hit_map.left.height,
        );
        let txt3 = buf_text(&buf3, right3);
        let hdr3 = txt3.lines().find(|l| l.contains("t3")).unwrap_or("");
        assert!(
            !hdr3.contains(crate::icons::ICON_PROG_GO.trim()),
            "directory title ~/go must not false-match Go chip:\n{txt3}"
        );

        // 4. Narrow width degrades gracefully without panicking and keeps hc_id visible.
        let hdr_narrow: String = build_inspector_header(
            18,
            "t1",
            true,
            false,
            Some((T::program_icon("btop"), "btop")),
            "/srv/repo",
            true,
        )
        .into_iter()
        .map(|s| s.content.into_owned())
        .collect();
        assert!(
            hdr_narrow.contains("t1"),
            "narrow header lost hc_id: {hdr_narrow:?}"
        );
    }

    #[test]
    fn toast_clips_inside_peek_box_without_bleed_and_osc_without_app_uses_pane_cmd() {
        let now_ms = 5_000_000u64;
        let mut snap = StatusSnapshot::default();
        snap.entries.push(StatusEntry {
            section: "session".into(),
            session: "dev".into(),
            state: "open".into(),
            cwd: "/srv/very/long/project/path".into(),
            ..Default::default()
        });
        snap.entries.push(StatusEntry {
            key: "osc:t1".into(),
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            app: String::new(),
            title: "Running tests".into(),
            state: "working".into(),
            cwd: "/srv/very/long/project/path".into(),
            window_id: Some(1),
            status_since_ms: now_ms - 5_000,
            ..Default::default()
        });
        snap.session_panes.insert(
            "dev".into(),
            vec![StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                session: "dev".into(),
                hc_id: "t1".into(),
                app: "cargo test".into(),
                title: "Running tests".into(),
                state: "working".into(),
                cwd: "/srv/very/long/project/path".into(),
                window_id: Some(1),
                ..Default::default()
            }],
        );
        snap.session_tabs.insert(
            "dev".into(),
            vec![TabInfo {
                active_hc_id: "t1".into(),
                panes: vec!["t1".into()],
                ..Default::default()
            }],
        );

        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snap,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });

        // 1. Without toast, OSC pane omitting `app` resolves program chip from `pane.app` (`cargo test`)
        //    and displays the CWD folder chip on the right.
        let area = Rect::new(0, 0, 120, 22);
        let mut buf_plain = Buffer::empty(area);
        let l_plain = render_frame_at(&mut buf_plain, area, &ctrl, now_ms, Instant::now());
        let peek_x0 = l_plain.hit_map.panes.right() + 3; // panes right border + 1-col gap + peek left border
        let hdr_plain = buf_text(
            &buf_plain,
            Rect::new(peek_x0, l_plain.hit_map.left.y, area.width - 1 - peek_x0, 1),
        );
        assert!(
            hdr_plain.contains(crate::icons::ICON_PROG_CARGO.trim())
                && hdr_plain.contains("cargo test")
                && hdr_plain.contains("path"),
            "expected cargo test chip and CWD chip in Inspector header: {hdr_plain:?}"
        );

        // 2. With a long slide-in toast, toast stays strictly inside peek_inner, clears underlying bg
        //    so pill endcaps sit on Color::Reset (no PEACH bleed), and Inspector suppresses CWD chip.
        ctrl.set_toast(
            "created a very long session notification message that would otherwise cross panes",
            false,
        );
        let settled_now = Instant::now() + Duration::from_secs(1);
        let mut buf_toast = Buffer::empty(area);
        let l_toast = render_frame_at(&mut buf_toast, area, &ctrl, now_ms, settled_now);
        let tr = l_toast.hit_map.toast_rect.expect("toast_rect");
        assert!(
            tr.x >= peek_x0 && tr.right() < area.width,
            "toast leaked outside peek_inner ({peek_x0}..{}): {tr:?}",
            area.width - 1
        );
        assert_eq!(buf_toast[(tr.x, tr.y)].bg, Color::Reset);
        assert_eq!(buf_toast[(tr.right() - 1, tr.y)].bg, Color::Reset);
        assert_eq!(
            buf_toast[(peek_x0 - 1, tr.y)].symbol(),
            T::VG_FRAME_V.to_string(),
            "peek left border must stay intact"
        );
        let hdr_toast = buf_text(
            &buf_toast,
            Rect::new(peek_x0, tr.y, area.width - 1 - peek_x0, 1),
        );
        assert!(
            !hdr_toast.contains(T::ICON_FOLDER.trim()),
            "CWD folder chip should yield while toast is visible: {hdr_toast:?}"
        );
    }

    #[test]
    fn left_split_grows_bottom_up_and_caps_bottom_at_two_cards_on_overflow() {
        // Spacious height avail=20 (3-row cards, floor=6 = 2 cards):
        // 1. Few items: Bottom hugs content (grows bottom-to-top), Top gets all spare height.
        assert_eq!(split_left_heights(20, 1, 1, true, false), (17, 3));
        assert_eq!(split_left_heights(20, 1, 2, true, false), (14, 6));
        assert_eq!(split_left_heights(20, 1, 3, true, false), (11, 9));
        assert_eq!(split_left_heights(20, 1, 4, true, false), (8, 12));

        // 2. Bottom overflows while Top has 1 item: Top keeps >= 2-card floor (8), Bottom gets 4 cards (12).
        assert_eq!(split_left_heights(20, 1, 10, true, false), (8, 12));
        //    Empty Top yields to 1 compact slot (3) whenever Bottom has items (few or many)
        //    or holds focus when both boxes are empty (`ctrl+.` on an empty host).
        assert_eq!(split_left_heights(20, 0, 1, true, true), (3, 17));
        assert_eq!(split_left_heights(20, 0, 2, true, true), (3, 17));
        assert_eq!(split_left_heights(20, 0, 10, true, true), (3, 17));
        assert_eq!(split_left_heights(20, 0, 0, true, true), (3, 17));
        assert_eq!(split_left_heights(20, 0, 0, true, false), (17, 3));

        // 3. Both overflow: Top gets priority (14 = 4 cards), Bottom floored at 2 cards (6).
        assert_eq!(split_left_heights(20, 10, 10, true, false), (14, 6));
        assert_eq!(split_left_heights(20, 4, 10, true, false), (14, 6));

        // 4. Top overflows while Bottom has 1 item or is empty: Bottom takes only 3 rows, Top gets 17 (5 cards).
        assert_eq!(split_left_heights(20, 10, 1, true, false), (17, 3));
        assert_eq!(split_left_heights(20, 10, 0, true, false), (17, 3));

        // 5. Tight heights still preserve 3-row cards without shrinking to 1 line.
        assert_eq!(split_left_heights(12, 10, 10, true, false), (6, 6));
        assert_eq!(split_left_heights(9, 10, 10, true, false), (6, 3));
        assert_eq!(split_left_heights(6, 10, 10, true, false), (3, 3));
        assert_eq!(split_left_heights(6, 0, 2, true, true), (3, 3));
        assert_eq!(split_left_heights(5, 0, 2, false, true), (1, 4));
    }

    #[test]
    fn ctrl_dot_with_empty_inbox_keeps_top_compact_and_focuses_sessions() {
        let now_ms = 2_000_000_000u64;
        let area = Rect::new(0, 0, 120, 24);

        // 1. Empty Inbox + 2 Sessions: `ctrl+.` keeps Inbox compact on top (`✓ all clear`, 5 rows
        //    total) and gives spare height + CYAN focus to Sessions below.
        let snap_sessions = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:alpha".into(),
                    section: "session".into(),
                    state: "open".into(),
                    title: "alpha".into(),
                    session: "alpha".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:beta".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    title: "beta".into(),
                    session: "beta".into(),
                    ..Default::default()
                },
            ],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: Vec::new(),
            error: String::new(),
            current_session: "alpha".into(),
            ..Default::default()
        };
        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snap_sessions,
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
        });
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.selected_key, "session:alpha");

        let mut buf = Buffer::empty(area);
        let l1 = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
        let div1 = l1.hit_map.left_div_y.expect("stacked left boxes");
        // Compact empty top Inbox = 3 inner rows + 2 border rows = 5 rows -> bottom Sessions starts at y=5!
        assert_eq!(div1, 5);
        assert_eq!(
            buf[(0, 0)].fg,
            T::BORDER,
            "empty top Inbox must stay unfocused"
        );
        assert_eq!(
            buf[(0, div1)].fg,
            T::CYAN,
            "bottom Sessions must carry CYAN focus"
        );
        let top_txt = buf_text(&buf, Rect::new(0, 0, l1.hit_map.left.right(), div1));
        assert!(
            top_txt.contains("all clear"),
            "expected all clear in compact top box: {top_txt:?}"
        );

        // 2. Completely empty host (0 Sessions, 0 Inbox): `ctrl+.` still keeps Inbox compact on top
        //    and focuses bottom Sessions (`a  new session`) with CYAN border.
        let snap_empty = StatusSnapshot::default();
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snap_empty,
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
        });
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl.selected_key.is_empty());

        let mut buf_empty = Buffer::empty(area);
        let l2 = render_frame_at(&mut buf_empty, area, &ctrl, now_ms, Instant::now());
        let div2 = l2.hit_map.left_div_y.expect("stacked left boxes");
        assert_eq!(div2, 5);
        assert_eq!(buf_empty[(0, 0)].fg, T::BORDER);
        assert_eq!(buf_empty[(0, div2)].fg, T::CYAN);
        let bot_txt = buf_text(&buf_empty, Rect::new(0, div2, l2.hit_map.left.right(), 5));
        assert!(
            bot_txt.contains("new session"),
            "expected new session hint in focused bottom box: {bot_txt:?}"
        );
    }

    #[test]
    fn ctrl_dot_puts_inbox_on_top_ctrl_a_s_puts_sessions_on_top_and_order_stays_fixed() {
        let now_ms = 2_000_000_000u64;
        let snapshot = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:alpha".into(),
                    section: "session".into(),
                    state: "open".into(),
                    title: "alpha".into(),
                    session: "alpha".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:p1:".into(),
                    section: "osc".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "alpha".into(),
                    window_id: Some(11),
                    hc_id: "p1".into(),
                    status_since_ms: now_ms - 60_000,
                    ..Default::default()
                },
            ],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: Vec::new(),
            error: String::new(),
            current_session: "alpha".into(),
            ..Default::default()
        };

        // 1. Opening via ctrl+. (`view = inbox`) puts Inbox on TOP (spacious) and Sessions on BOTTOM (hugging).
        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: snapshot.clone(),
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
        });
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.rows[0].pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.rows[1].pane, HUB_VIEW_SESSIONS);

        let area = Rect::new(0, 0, 120, 24);
        let mut buf_inbox_top = Buffer::empty(area);
        let l1 = render_frame_at(&mut buf_inbox_top, area, &ctrl, now_ms, Instant::now());
        let div1 = l1.hit_map.left_div_y.expect("stacked left boxes");
        // Bottom box (Sessions, 1 item = 3 inner rows + 2 borders = 5 rows) hugs the bottom (bar_y=23 -> div1=18).
        assert_eq!(div1, 18);
        let top_hdr: String = (0..l1.hit_map.left.right())
            .map(|x| buf_inbox_top[(x, 0)].symbol())
            .collect();
        let bot_hdr: String = (0..l1.hit_map.left.right())
            .map(|x| buf_inbox_top[(x, div1)].symbol())
            .collect();
        assert!(
            top_hdr.contains(T::ICON_INBOX.trim()),
            "expected Inbox icon on top: {top_hdr:?}"
        );
        assert!(
            bot_hdr.contains(T::ICON_SESSIONS.trim()),
            "expected Sessions icon on bottom: {bot_hdr:?}"
        );
        assert_eq!(buf_inbox_top[(0, 0)].fg, T::CYAN);
        assert_eq!(buf_inbox_top[(0, div1)].fg, T::BORDER);

        // 2. Pressing Tab or j moves focus into bottom Sessions WITHOUT swapping boxes or changing split height.
        ctrl.commit_render(l1);
        assert!(ctrl.handle_char('j'));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        let mut buf_tabbed = Buffer::empty(area);
        let l2 = render_frame_at(&mut buf_tabbed, area, &ctrl, now_ms, Instant::now());
        assert_eq!(l2.hit_map.left_div_y, Some(div1));
        assert_eq!(buf_tabbed[(0, 0)].fg, T::BORDER);
        assert_eq!(buf_tabbed[(0, div1)].fg, T::CYAN);

        // 3. Reopening via ctrl+a>s (`view = sessions`) puts Sessions on TOP and Inbox on BOTTOM.
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });
        assert_eq!(ctrl.top_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.rows[0].pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.rows[1].pane, HUB_VIEW_INBOX);
        let mut buf_sess_top = Buffer::empty(area);
        let l3 = render_frame_at(&mut buf_sess_top, area, &ctrl, now_ms, Instant::now());
        let div3 = l3.hit_map.left_div_y.expect("stacked left boxes");
        let top_hdr3: String = (0..l3.hit_map.left.right())
            .map(|x| buf_sess_top[(x, 0)].symbol())
            .collect();
        let bot_hdr3: String = (0..l3.hit_map.left.right())
            .map(|x| buf_sess_top[(x, div3)].symbol())
            .collect();
        assert!(top_hdr3.contains(T::ICON_SESSIONS.trim()));
        assert!(bot_hdr3.contains(T::ICON_INBOX.trim()));
    }

    #[test]
    fn item_bound_digits_and_scroll_indicators_across_sessions_inbox_and_panes() {
        let now_ms = 2_000_000_000u64;
        let mut entries = Vec::new();
        for i in 1..=12 {
            entries.push(StatusEntry {
                key: format!("session:s{i:02}"),
                section: "session".into(),
                state: "open".into(),
                title: format!("s{i:02}"),
                session: format!("s{i:02}"),
                ..Default::default()
            });
        }
        for i in 1..=12 {
            entries.push(StatusEntry {
                key: format!("osc:a{i:02}:"),
                section: "osc".into(),
                state: "working".into(),
                app: format!("agent{i:02}"),
                title: format!("agent{i:02}"),
                session: "s01".into(),
                window_id: Some(100 + i as i64),
                hc_id: format!("a{i:02}"),
                status_since_ms: now_ms - 10_000,
                ..Default::default()
            });
        }
        let mut session_panes = HashMap::new();
        let mut session_tabs = HashMap::new();
        let mut s1_panes = Vec::new();
        let mut s1_tabs = Vec::new();
        for i in 1..=10 {
            let id = format!("t{i:02}");
            s1_panes.push(StatusEntry {
                key: format!("pane:{id}"),
                section: "pane".into(),
                state: "live".into(),
                title: format!("pane-{i:02}"),
                session: "s01".into(),
                window_id: Some(i as i64),
                hc_id: id.clone(),
                ..Default::default()
            });
            s1_tabs.push(TabInfo {
                panes: vec![id.clone()],
                active_hc_id: id,
                splits: None,
            });
        }
        session_panes.insert("s01".into(), s1_panes);
        session_tabs.insert("s01".into(), s1_tabs);

        let snapshot = StatusSnapshot {
            entries,
            session_panes,
            session_tabs,
            machines: Vec::new(),
            error: String::new(),
            current_session: "s01".into(),
            ..Default::default()
        };

        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });

        let area = Rect::new(0, 0, 128, 24);
        let render = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
            ctrl.commit_render(l);
            buf
        };

        // 1. Top Sessions gets priority (4 visible 3-row cards), Bottom Inbox gets 2 visible 3-row cards,
        //    Panes keeps 3-row cards and shows ↓ scroll indicators on all 3 overflowing frames.
        let buf0 = render(&mut ctrl);
        assert_eq!(ctrl.hit_map.sessions_max_scroll, 8);
        assert_eq!(ctrl.hit_map.inbox_max_scroll, 10);
        let div_y = ctrl.hit_map.left_div_y.unwrap();
        let top_row: String = (0..area.width).map(|x| buf0[(x, 0)].symbol()).collect();
        let bot_row: String = (0..ctrl.hit_map.left.right())
            .map(|x| buf0[(x, div_y)].symbol())
            .collect();
        assert!(
            top_row.contains('↓'),
            "expected ↓ indicator on top boxes: {top_row:?}"
        );
        assert!(
            bot_row.contains('↓'),
            "expected ↓ indicator on bottom box: {bot_row:?}"
        );

        // Pressing '9' jumps straight to hidden item #9 (`s09`) and scrolls it into view!
        assert!(ctrl.handle_char('9'));
        assert_eq!(ctrl.selected_key, "session:s09");
        let buf_9 = render(&mut ctrl);
        let top_txt = buf_text(&buf_9, Rect::new(0, 0, ctrl.hit_map.left.right(), div_y));
        assert!(top_txt.contains("s09") && !top_txt.contains("s01"));

        // 2. Scroll Sessions to item 12 -> shown items are s09..=s12; s09 keeps item digit '9'
        //    while items 10..=12 show blank gutter, and pressing '1' jumps back to s01!
        for _ in 0..3 {
            assert!(ctrl.handle_char('j'));
        }
        assert_eq!(ctrl.selected_key, "session:s12");
        let buf_s = render(&mut ctrl);
        assert_eq!(ctrl.sessions_scroll, 8);
        let card_x0 = ctrl.hit_map.left.x + 1;
        let first_mid_y = ctrl.hit_map.left.y + 1;
        let second_mid_y = first_mid_y + 3;
        assert_eq!(buf_s[(card_x0 + 1, first_mid_y)].symbol(), "9");
        assert_eq!(buf_s[(card_x0 + 1, second_mid_y)].symbol(), " ");
        assert!(ctrl.handle_char('1'));
        assert_eq!(ctrl.selected_key, "session:s01");

        // 3. Switch to Inbox (2 visible cards): pressing '3' jumps straight to hidden a03,
        //    and scrolling to a12 leaves items 11..=12 without digits while '1' jumps back to a01.
        assert!(ctrl.focus_section(HUB_VIEW_INBOX));
        assert!(ctrl.handle_char('3'));
        assert_eq!(ctrl.selected_key, "osc:a03:");
        for _ in 0..9 {
            assert!(ctrl.handle_char('j'));
        }
        assert_eq!(ctrl.selected_key, "osc:a12:");
        let buf_i = render(&mut ctrl);
        assert_eq!(ctrl.inbox_scroll, 10);
        let inbox1_mid = div_y + 2;
        assert_eq!(buf_i[(card_x0 + 1, inbox1_mid)].symbol(), " ");
        assert!(ctrl.handle_char('1'));
        assert_eq!(ctrl.selected_key, "osc:a01:");

        // 4. Select s01 and scroll Panes via mouse wheel (even while Left is focused!);
        //    item-bound digits stay fixed to tiles 1..=9 (idx 0..9), tile 10 has None, and '9' jumps to idx 8.
        assert!(ctrl.select_row_key("session:s01"));
        render(&mut ctrl);
        let panes_cx = ctrl.hit_map.panes.x + 2;
        let panes_cy = ctrl.hit_map.left.y + 2;
        assert!(ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));
        assert!(ctrl.panes_scroll > 0);
        render(&mut ctrl);
        let vis_tiles: Vec<(usize, Option<usize>)> = ctrl
            .hit_map
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| t.rect.height > 0)
            .map(|(i, t)| (i, t.digit))
            .collect();
        assert!(vis_tiles.len() >= 4);
        assert_eq!(
            vis_tiles[0],
            (1, Some(2)),
            "scrolled first visible tile keeps item digit 2"
        );
        assert_eq!(vis_tiles[1], (2, Some(3)));
        assert_eq!(ctrl.hit_map.tiles[8].digit, Some(9));
        assert_eq!(ctrl.hit_map.tiles[9].digit, None);
        // Entering Panes lands on the first visible tile (idx 1), and pressing '9' jumps to hidden tile #9 (idx 8)!
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert!(ctrl.handle_char('9'));
        assert_eq!(ctrl.detail_sel_idx, 8);
    }

    #[test]
    fn hub_mouse_wheel_never_moves_focus_and_peek_column_focuses_and_scrolls() {
        use crate::protocol::{HubAction, PreviewMessage};

        let now_ms = 2_000_000_000u64;
        // Part A: Non-full Hub (2 sessions, 1 inbox item, 2 tiles in 1 tab, 3 preview lines).
        // Mouse wheel anywhere must be a pure no-op and NEVER move focus or selection.
        let mut small_panes = HashMap::new();
        small_panes.insert(
            "dev".into(),
            vec![
                StatusEntry {
                    key: "pane:t1".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "shell".into(),
                    session: "dev".into(),
                    window_id: Some(11),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "logs".into(),
                    session: "dev".into(),
                    window_id: Some(12),
                    hc_id: "t2".into(),
                    ..Default::default()
                },
            ],
        );
        let mut small_tabs = HashMap::new();
        small_tabs.insert(
            "dev".into(),
            vec![TabInfo {
                panes: vec!["t1".into(), "t2".into()],
                active_hc_id: "t1".into(),
                splits: None,
            }],
        );
        let small_snap = StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "dev".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:ops".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "ops".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t1:".into(),
                    section: "osc".into(),
                    state: "working".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "dev".into(),
                    window_id: Some(11),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
            ],
            session_panes: small_panes,
            session_tabs: small_tabs,
            machines: Vec::new(),
            error: String::new(),
            current_session: "dev".into(),
            ..Default::default()
        };

        let area = Rect::new(0, 0, 128, 22);
        let render = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
            ctrl.commit_render(l);
            buf
        };

        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: small_snap,
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });
        render(&mut ctrl);

        let left_cx = ctrl.hit_map.left.x + 2;
        let sess_cy = ctrl.hit_map.left.y + 1;
        let inbox_cy = ctrl.hit_map.left_div_y.unwrap() + 1;
        let panes_cx = ctrl.hit_map.panes.x + 2;
        let panes_cy = ctrl.hit_map.left.y + 1;
        let peek_cx = ctrl.hit_map.peek.x + 2;
        let peek_cy = ctrl.hit_map.left.y + 2;

        // Wheel over focused Sessions (not full) must NOT move selection to `ops` or switch to Inbox!
        assert!(!ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
        assert_eq!(ctrl.selected_key, "session:dev");
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(!ctrl.handle_mouse_wheel(left_cx, inbox_cy, false));
        assert!(!ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));

        // Focus Panes (tile 0 -> `t1`), wheel over focused Panes (not full) must NOT change tile!
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 0);
        assert!(!ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));
        assert_eq!(ctrl.detail_sel_idx, 0);

        // Step right across tiles (`t1` -> `t2`), then press `l` again to focus the 3rd Peek column!
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Peek);
        let buf_peek_focus = render(&mut ctrl);
        // Selected tile `t2` (wid 12) stays inspected when moving from Panes -> Peek, and Peek frame glows CYAN!
        assert_eq!(ctrl.hit_map.inspected_entry.as_ref().unwrap().hc_id, "t2");
        let peek_frame_x = ctrl.hit_map.peek.x - 1;
        assert_eq!(buf_peek_focus[(peek_frame_x, 0)].fg, T::CYAN);
        assert_eq!(buf_peek_focus[(ctrl.hit_map.panes.x - 1, 0)].fg, T::BORDER);
        assert_eq!(buf_peek_focus[(0, 0)].fg, T::BORDER);

        // Short 3-line preview fits completely -> wheel and j/k are no-ops.
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 12,
            lines: vec!["only-1".into(), "only-2".into(), "only-3".into()],
        }));
        render(&mut ctrl);
        assert_eq!(ctrl.hit_map.peek_max_scroll, 0);
        assert!(!ctrl.handle_mouse_wheel(peek_cx, peek_cy, true));
        assert!(!ctrl.handle_char('k'));

        // Feed a 60-line preview into `t2` -> Peek starts at bottom (`line-59` visible, `↑` indicator shown).
        let lines_60: Vec<String> = (0..60).map(|i| format!("log-line-{i:02}")).collect();
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 12,
            lines: lines_60,
        }));
        let buf_bot = render(&mut ctrl);
        assert!(ctrl.hit_map.peek_max_scroll > 20);
        let peek_rect = Rect::new(
            peek_frame_x,
            0,
            ctrl.hit_map.peek.right() - peek_frame_x + 1,
            area.height - 1,
        );
        let txt_bot = buf_text(&buf_bot, peek_rect);
        assert!(
            txt_bot.contains("log-line-59"),
            "expected latest line at bottom:\n{txt_bot}"
        );
        assert!(!txt_bot.contains("log-line-00"));
        let peek_top_border: String = (peek_frame_x..peek_rect.right())
            .map(|x| buf_bot[(x, 0)].symbol())
            .collect();
        assert!(peek_top_border.contains('↑') && !peek_top_border.contains('↓'));

        // Scroll up in Peek via `k` and mouse wheel -> shows both `↑↓`, reveals older lines,
        // and keeps reading position anchored when new lines stream in at the bottom!
        assert!(ctrl.handle_char('k'));
        assert!(ctrl.handle_mouse_wheel(peek_cx, peek_cy, true));
        assert_eq!(ctrl.peek_scroll, 4);
        let buf_mid = render(&mut ctrl);
        let txt_mid = buf_text(&buf_mid, peek_rect);
        assert!(txt_mid.contains("log-line-55"));
        assert!(!txt_mid.contains("log-line-59"));
        let mid_border: String = (peek_frame_x..peek_rect.right())
            .map(|x| buf_mid[(x, 0)].symbol())
            .collect();
        assert!(
            mid_border.contains("↑↓"),
            "expected ↑↓ mid-scroll: {mid_border:?}"
        );

        // Streaming 5 new lines at bottom preserves the user's scrolled reading anchor (`log-line-55`)!
        let lines_65: Vec<String> = (0..65).map(|i| format!("log-line-{i:02}")).collect();
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 12,
            lines: lines_65,
        }));
        assert_eq!(ctrl.peek_scroll, 9);
        let buf_anchored = render(&mut ctrl);
        let txt_anchored = buf_text(&buf_anchored, peek_rect);
        assert!(txt_anchored.contains("log-line-55"));
        assert!(!txt_anchored.contains("log-line-56"));

        // `g` jumps to oldest line (`log-line-00`), `G` jumps back to live bottom (`log-line-64`).
        assert!(ctrl.handle_char('g'));
        let txt_top = buf_text(&render(&mut ctrl), peek_rect);
        assert!(txt_top.contains("log-line-00"));
        assert!(ctrl.handle_char('G'));
        assert_eq!(ctrl.peek_scroll, 0);
        let txt_end = buf_text(&render(&mut ctrl), peek_rect);
        assert!(txt_end.contains("log-line-64"));

        // `p` in FocusCol::Peek peeks the inspected terminal (`t2`), and `h` steps back to `Panes` on `t2`.
        ctrl.take_actions();
        assert!(!ctrl.handle_char('p'));
        assert_eq!(
            ctrl.take_actions().last().unwrap().action,
            HubAction::Peek { hc_id: "t2".into() }
        );
        assert!(ctrl.handle_char('h'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);

        // Left-clicking inside Peek box directly from Left focuses Peek without losing inspection.
        assert!(ctrl.select_row_key("session:dev"));
        render(&mut ctrl);
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_click(peek_cx, peek_cy, false));
        assert_eq!(ctrl.focus_col, FocusCol::Peek);

        // Part B: When Focused Sessions IS full (10 sessions), mouse wheel scrolls viewport WITHOUT changing selected_key!
        let mut full_entries = Vec::new();
        for i in 1..=10 {
            full_entries.push(StatusEntry {
                key: format!("session:s{i:02}"),
                section: "session".into(),
                state: "open".into(),
                session: format!("s{i:02}"),
                ..Default::default()
            });
        }
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: StatusSnapshot {
                entries: full_entries,
                current_session: "s01".into(),
                ..Default::default()
            },
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });
        render(&mut ctrl);
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.selected_key, "session:s01");
        assert!(ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
        assert!(ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
        let buf_wheeled = render(&mut ctrl);
        assert_eq!(ctrl.sessions_scroll, 2);
        assert_eq!(
            ctrl.selected_key, "session:s01",
            "mouse wheel on focused Sessions must scroll viewport without changing selected_key"
        );
        let first_card_txt = buf_text(
            &buf_wheeled,
            Rect::new(
                ctrl.hit_map.left.x,
                ctrl.hit_map.left.y,
                ctrl.hit_map.left.width,
                3,
            ),
        );
        assert!(
            first_card_txt.contains('3') && first_card_txt.contains("s03"),
            "expected scrolled top card to show item-bound digit 3 + s03: {first_card_txt:?}"
        );
    }

    #[test]
    fn hidden_sessions_render_ghost_icons_top_border_toggle_and_far_right_dot_button() {
        let now_ms = 2_000_000_000u64;
        let area = Rect::new(0, 0, 128, 22);
        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: StatusSnapshot {
                entries: vec![
                    StatusEntry {
                        key: "session:open_daemon".into(),
                        section: "session".into(),
                        state: "open".into(),
                        session: "open_daemon".into(),
                        hidden: true,
                        ..Default::default()
                    },
                    StatusEntry {
                        key: "session:bg_worker".into(),
                        section: "session".into(),
                        state: "detached".into(),
                        session: "bg_worker".into(),
                        hidden: true,
                        status_counts: vec![("working".into(), 1)],
                        ..Default::default()
                    },
                    StatusEntry {
                        key: "osc:p1:".into(),
                        section: "osc".into(),
                        state: "blocked".into(),
                        app: "claude".into(),
                        title: "claude".into(),
                        session: "open_daemon".into(),
                        hc_id: "t1".into(),
                        ..Default::default()
                    },
                ],
                current_session: "open_daemon".into(),
                show_hidden: false,
                ..Default::default()
            },
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });

        let render = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
            ctrl.commit_render(l);
            buf
        };

        // 1. With show_hidden == false:
        //    - Open hidden session renders GREEN VG_GHOST + bold TEXT.
        //    - Sessions top border renders `[👻 1]` in OV0 with HitMap.hidden_toggle.
        //    - Far-right `. hidden` button is pinned to the right edge of bar_y in Sessions.
        let buf_off = render(&mut ctrl);
        let card_x0 = ctrl.hit_map.left.x + 1;
        let sess1_mid_y = ctrl.hit_map.left.y + 1;
        assert_eq!(
            buf_off[(card_x0 + 3, sess1_mid_y)].symbol(),
            T::VG_GHOST.to_string()
        );
        assert_eq!(buf_off[(card_x0 + 3, sess1_mid_y)].fg, T::GREEN);

        let htoggle = ctrl
            .hit_map
            .hidden_toggle
            .expect("top-border hidden_toggle");
        assert_eq!(htoggle.y, 0);
        assert_eq!(buf_off[(htoggle.x, 0)].symbol(), T::VG_GHOST.to_string());
        assert_eq!(buf_off[(htoggle.x, 0)].fg, T::OV0);

        let dot_btn = ctrl
            .hit_map
            .buttons
            .iter()
            .find(|b| b.target == ".")
            .expect("expected far-right . hidden button in Sessions");
        assert_eq!(
            dot_btn.rect.right(),
            area.width - 1,
            ". hidden button must sit flush with right margin"
        );
        let bar_txt = buf_text(&buf_off, Rect::new(0, area.height - 1, area.width, 1));
        assert!(bar_txt.contains("hidden") && bar_txt.contains("unhide"));

        // 2. Toggle `.` ON -> top border `[👻 1]` turns CYAN bold, and tucked `bg_worker` renders
        //    dimmed (`SURFACE2` Ghost, `SURFACE2` digit & label, static TILE_BG without blue breathe).
        assert!(ctrl.handle_char('.'));
        let buf_on = render(&mut ctrl);
        let htoggle_on = ctrl
            .hit_map
            .hidden_toggle
            .expect("top-border hidden_toggle");
        assert_eq!(buf_on[(htoggle_on.x, 0)].fg, T::CYAN);
        assert!(buf_on[(htoggle_on.x, 0)].modifier.contains(Modifier::BOLD));

        let sess2_mid_y = sess1_mid_y + 3;
        assert_eq!(buf_on[(card_x0 + 1, sess2_mid_y)].symbol(), "2");
        assert_eq!(buf_on[(card_x0 + 1, sess2_mid_y)].fg, T::SURFACE2);
        assert_eq!(
            buf_on[(card_x0 + 3, sess2_mid_y)].symbol(),
            T::VG_GHOST.to_string()
        );
        assert_eq!(buf_on[(card_x0 + 3, sess2_mid_y)].fg, T::SURFACE2);
        assert_eq!(buf_on[(card_x0 + 3, sess2_mid_y)].bg, T::TILE_BG);

        // 3. Switch focus to Inbox -> far-right `. hidden` button disappears!
        assert!(ctrl.focus_section(HUB_VIEW_INBOX));
        render(&mut ctrl);
        assert!(
            ctrl.hit_map.buttons.iter().all(|b| b.target != "."),
            ". hidden button must only appear in Sessions"
        );
    }

    #[test]
    fn quick_search_renders_2pane_rounded_cards_cyan_highlights_and_zero_movement_peek_box() {
        let now_ms = 2_000_000_000u64;
        let area = Rect::new(0, 0, 128, 26);
        let mut session_panes = HashMap::new();
        session_panes.insert(
            "vps:api".to_owned(),
            vec![StatusEntry {
                key: "pane:vps/t1".into(),
                section: "pane".into(),
                state: "blocked".into(),
                app: "claude".into(),
                title: "Fix OAuth".into(),
                session: "vps:api".into(),
                cwd: "/srv/api".into(),
                hc_id: "vps/t1".into(),
                unseen: true,
                ..Default::default()
            }],
        );
        let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
        ctrl.apply_snapshot(SnapshotMessage {
            snapshot: StatusSnapshot {
                entries: vec![
                    StatusEntry {
                        key: "session:kitty-herdr".into(),
                        section: "session".into(),
                        state: "open".into(),
                        session: "kitty-herdr".into(),
                        cwd: "/home/alice/kitty-herdr".into(),
                        ..Default::default()
                    },
                    StatusEntry {
                        key: "session:vps:api".into(),
                        section: "session".into(),
                        state: "detached".into(),
                        session: "vps:api".into(),
                        cwd: "/srv/api".into(),
                        status_counts: vec![("blocked".into(), 1)],
                        ..Default::default()
                    },
                ],
                session_panes,
                machines: vec![("vps".into(), "connected".into())],
                current_session: "kitty-herdr".into(),
                ..Default::default()
            },
            shown: true,
            view: Some(HUB_VIEW_SESSIONS.into()),
        });

        let mut buf_3pane = Buffer::empty(area);
        let layout_3pane = render_frame_at(&mut buf_3pane, area, &ctrl, now_ms, Instant::now());
        let peek_rect_3pane = layout_3pane.hit_map.peek;
        assert!(
            layout_3pane.hit_map.buttons.iter().any(|b| b.target == "/"),
            "3-pane Hub must expose clickable `/ search` button"
        );
        ctrl.commit_render(layout_3pane);

        // Press `/` -> switch to 2-pane Quick Search.
        assert!(ctrl.handle_char('/'));
        assert!(ctrl.handle_text("vapi", false));

        let mut buf_search = Buffer::empty(area);
        let layout_search = render_frame_at(&mut buf_search, area, &ctrl, now_ms, Instant::now());
        let peek_rect_search = layout_search.hit_map.peek;

        // 1. Zero-movement Peek invariant: peek inner Rect is identical in 3-pane and 2-pane Search!
        assert_eq!(
            peek_rect_search, peek_rect_3pane,
            "Peek column must move by 0 cells when switching between 3-pane Hub and 2-pane Search"
        );
        assert!(layout_search.cursor_xy.is_some());
        assert_eq!(layout_search.hit_map.search_rows.len(), 1);
        let card_rect = layout_search.hit_map.search_rows[0].rect;
        assert_eq!(
            card_rect.height, 3,
            "Quick Search must render standard 3-row rounded Hub cards"
        );
        assert_eq!(
            buf_search[(card_rect.x + 1, card_rect.y)].symbol(),
            T::VG_CAP_TL.to_string()
        );
        assert_eq!(
            buf_search[(card_rect.x + 1, card_rect.y + 2)].symbol(),
            T::VG_CAP_BL.to_string()
        );

        // 2. Matched graphemes in `vps:api` are highlighted in bold CYAN on the card row.
        let card_mid_y = card_rect.y + 1;
        let has_cyan_bold = (card_rect.x..card_rect.right()).any(|x| {
            let cell = &buf_search[(x, card_mid_y)];
            cell.fg == T::CYAN && cell.modifier.contains(Modifier::BOLD) && cell.symbol() == "a"
        });
        assert!(
            has_cyan_bold,
            "matched character 'a' in vps:api must be highlighted in bold CYAN"
        );

        // 3. Detached Peek pane shows `ctrl+o` hint in Search mode (instead of `p`).
        let peek_txt = buf_text(&buf_search, peek_rect_search);
        assert!(
            peek_txt.contains("ctrl+o"),
            "detached Peek in Search mode must advertise ctrl+o: {peek_txt:?}"
        );
    }
}
