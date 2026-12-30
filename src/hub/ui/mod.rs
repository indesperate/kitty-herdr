mod activity;
mod card;
mod chrome;
mod inspector;
mod left;
mod overlays;
mod palette;
mod search;
#[cfg(test)]
mod tests;

use crate::hub::activity::ActivityState;
use crate::hub::model::{
    DeleteTarget, FocusCol, FrameLayout, HitMap, LeftRow, Mode, PrimaryOscIndex, SearchState,
    actions_for, right_actions_for,
};
use crate::hub::search::SearchTarget;
use crate::hub::state::HubController;
use crate::hub::tiles::{
    MIN_TILE_W, PaneIndex, TileRenderParams, draw_planned_tiles, plan_tabs_tiles,
};
use crate::protocol::{StatusEntry, StatusSnapshot, TabInfo, now_epoch_ms};
use crate::theme::{self as T, ActionBtn};
use activity::render_activity_pane;
use chrome::{render_buttons, render_host_bar, render_split_action_bar, scroll_indicator_spans};
use inspector::{render_inspector, resolve_inspected_pane};
use left::render_left_pane;
use overlays::{render_confirm_modal, render_prompt_modal, render_toast};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use search::render_search_pane;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const HUB_MIN_ROWS: u16 = 4;

const PALETTE_PEEK: ActionBtn = ActionBtn {
    key: "ctrl+o",
    label: "peek",
    color: T::CYAN,
    primary: false,
};
const PALETTE_HOST: ActionBtn = ActionBtn {
    key: "tab",
    label: "host",
    color: T::CYAN,
    primary: false,
};
const PALETTE_NEW: ActionBtn = ActionBtn {
    key: "alt+n",
    label: "new",
    color: T::GREEN,
    primary: false,
};
const PALETTE_HIDDEN_OFF: ActionBtn = ActionBtn {
    key: "alt+h",
    label: "hidden",
    color: T::OV1,
    primary: false,
};
const PALETTE_HIDDEN_ON: ActionBtn = ActionBtn {
    key: "alt+h",
    label: "hidden",
    color: T::CYAN,
    primary: true,
};

fn search_left_actions(is_create_unlocked: bool, has_hc_id: bool) -> &'static [ActionBtn] {
    if is_create_unlocked {
        &[PALETTE_HOST, PALETTE_NEW]
    } else if has_hc_id {
        &[PALETTE_PEEK, PALETTE_NEW]
    } else {
        &[PALETTE_NEW]
    }
}

fn search_right_actions(show_hidden: bool) -> &'static [ActionBtn] {
    if show_hidden {
        &[PALETTE_HIDDEN_ON]
    } else {
        &[PALETTE_HIDDEN_OFF]
    }
}

fn activity_actions(has_hc_id: bool) -> &'static [ActionBtn] {
    if has_hc_id { &[PALETTE_PEEK] } else { &[] }
}

#[derive(Debug, Clone, Copy)]
struct ColumnFocus {
    sessions: bool,
    panes: bool,
    peek: bool,
}

fn column_focus(active_col: FocusCol, in_normal: bool) -> ColumnFocus {
    ColumnFocus {
        sessions: in_normal && active_col == FocusCol::Left,
        panes: in_normal && active_col == FocusCol::Panes,
        peek: in_normal && active_col == FocusCol::Peek,
    }
}

/// Session rows borrow their whole split tree (or synthesize a flat tab when
/// live panes arrived before a layout snapshot).
fn tabs_and_panes_for_row<'a>(
    row: &'a LeftRow,
    snapshot: &'a StatusSnapshot,
) -> (Cow<'a, [TabInfo]>, PaneIndex<'a>) {
    let session = &row.entry.session;
    let panes = snapshot
        .session_panes
        .get(session)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let tabs = snapshot
        .session_tabs
        .get(session)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let index: PaneIndex = panes
        .iter()
        .filter(|p| !p.hc_id.is_empty())
        .map(|p| (p.hc_id.as_str(), p))
        .collect();

    if !tabs.is_empty() || index.is_empty() {
        return (Cow::Borrowed(tabs), index);
    }
    let mut seen = HashSet::new();
    let ids: Vec<String> = panes
        .iter()
        .filter(|p| !p.hc_id.is_empty() && seen.insert(&p.hc_id))
        .map(|p| p.hc_id.clone())
        .collect();
    let tab = TabInfo {
        active_hc_id: ids[0].clone(),
        panes: ids,
        splits: None,
    };
    (Cow::Owned(vec![tab]), index)
}

/// Snapshot lookups shared by the visible cards, compact floats, and inspector in a single frame.
struct FrameView<'a> {
    ctrl: &'a HubController,
    focus: ColumnFocus,
    now_ms: u64,
    osc_by_hc: HashMap<&'a str, &'a StatusEntry>,
    unseen_sessions: HashSet<&'a str>,
}

/// Format elapsed time since `status_since_ms` as compact `"12s"`, `"3m"`, `"1h"`, `"2d"`.
fn format_elapsed(status_since_ms: u64, now_ms: u64) -> Option<String> {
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
pub(super) fn elapsed_refresh_interval(ctrl: &HubController) -> Option<Duration> {
    if !ctrl.has_snapshot || ctrl.hiding {
        return None;
    }
    let now_ms = now_epoch_ms();
    let mut min_secs: Option<u64> = None;
    let mut consider = |e: &StatusEntry| {
        if e.status_since_ms > 0 && T::is_program_status(&e.state) {
            let secs = now_ms.saturating_sub(e.status_since_ms) / 1000;
            min_secs = Some(min_secs.map_or(secs, |cur| cur.min(secs)));
        }
    };
    match &ctrl.mode {
        // Session Switcher never renders elapsed timestamps.
        Mode::Search(_) => return None,
        Mode::Activity(a) => {
            for item in &a.items {
                consider(&item.entry);
            }
        }
        Mode::Normal | Mode::Prompt(_) | Mode::ConfirmRm(_) => {
            for e in &ctrl.snapshot.entries {
                consider(e);
            }
        }
    }
    match min_secs {
        None => None,
        Some(s) if s < 60 => Some(Duration::from_secs(1)),
        Some(_) => Some(Duration::from_secs(15)),
    }
}

fn render_right_details(
    buf: &mut Buffer,
    panes_box: Rect,
    peek_box: Rect,
    view: &FrameView<'_>,
    row: Option<&LeftRow>,
    hit_map: &mut HitMap,
) -> (Option<i64>, u16, usize, Color) {
    let ctrl = view.ctrl;
    let panes_focused = view.focus.panes;
    let panes_panel_bg = if panes_focused {
        T::TERM_BG
    } else {
        T::TILE_BG
    };
    let panes_resting_bg = if panes_focused {
        T::TILE_BG
    } else {
        T::PANEL_TILE_BG
    };
    let panes_col = if panes_focused { T::CYAN } else { T::OV1 };
    let draw_panes_panel = |buf: &mut Buffer, scroll_hint: Vec<Span<'static>>| {
        let mut left_hdr = vec![T::span_styled(
            T::ICON_TAB,
            Some(panes_col),
            Some(panes_panel_bg),
            panes_focused,
        )];
        if panes_box.width >= 15 {
            left_hdr.push(T::span_styled(
                format!("{}panes", T::icon_gap(T::ICON_TAB)),
                Some(panes_col),
                Some(panes_panel_bg),
                panes_focused,
            ));
        }
        T::draw_tonal_panel(buf, panes_box, panes_focused, left_hdr, scroll_hint)
    };

    let Some(row) = row else {
        draw_panes_panel(buf, Vec::new());
        let (_, peek_panel_bg) = render_inspector(buf, peek_box, None, view, hit_map);
        let peek_area = hit_map.peek;
        let bg = Some(peek_panel_bg);
        let msg = vec![
            T::span_styled("Press ", Some(T::OV0), bg, false),
            T::span_styled("a", Some(T::TEXT), bg, true),
            T::span_styled(" or click ", Some(T::OV0), bg, false),
            T::span_styled("new", Some(T::GREEN), bg, true),
            T::span_styled(" below to create a session", Some(T::OV0), bg, false),
        ];
        let pad = (peek_area.width as usize).saturating_sub(T::spans_width(&msg)) / 2;
        let mut line = vec![T::span_styled(" ".repeat(pad), None, bg, false)];
        line.extend(msg);
        T::render_spans(
            buf,
            peek_area.x,
            peek_area.y + peek_area.height / 2,
            peek_area.width,
            line,
            bg,
        );
        return (None, 0, 0, peek_panel_bg);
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
        panel_bg: panes_panel_bg,
        resting_bg: panes_resting_bg,
        frame: ctrl.anim_frame,
    };
    let panes_body = hit_map.panes;
    let area = Rect::new(
        panes_body.x.saturating_add(1),
        panes_body.y,
        panes_body.width.saturating_sub(2),
        panes_body.height,
    );
    // A collapsed Panes column still supplies a Peek target, but no hits.
    let expanded = area.width >= MIN_TILE_W;
    let plan_area = if expanded {
        area
    } else {
        Rect::new(0, 0, MIN_TILE_W, peek_box.height)
    };
    let plan = plan_tabs_tiles(plan_area, &params);
    let inspected = resolve_inspected_pane(view, &plan.tiles);
    let inspected_wid = inspected.as_ref().and_then(|ins| ins.window_id());
    let (peek_scroll, peek_panel_bg) = render_inspector(
        buf,
        peek_box,
        inspected.as_ref().map(|ins| (row, ins)),
        view,
        hit_map,
    );
    if let Some(ins) = inspected {
        params.highlight_hc_id = ins.hc_id;
        hit_map.inspected_entry = ins.pane.or(ins.osc).cloned();
    }
    if !expanded {
        draw_panes_panel(buf, Vec::new());
        return (inspected_wid, 0, peek_scroll, peek_panel_bg);
    }

    draw_panes_panel(
        buf,
        scroll_indicator_spans(
            plan.has_above,
            plan.has_below,
            panes_focused,
            Some(panes_panel_bg),
        ),
    );
    hit_map
        .delete_hits
        .extend(draw_planned_tiles(buf, area, &plan, &params));
    hit_map.tiles = plan.tiles;
    hit_map.panes_snap_ys = plan.snap_ys;
    (inspected_wid, plan.scroll_y, peek_scroll, peek_panel_bg)
}

fn palette_toast_anchor(palette_box: Rect) -> Rect {
    let input_h: u16 = if palette_box.height >= 10 { 3 } else { 1 };
    if palette_box.height > input_h {
        Rect::new(
            palette_box.x,
            palette_box.y + input_h,
            palette_box.width,
            palette_box.height - input_h,
        )
    } else {
        palette_box
    }
}

fn render_search_frame(
    buf: &mut Buffer,
    cols: u16,
    bar_y: u16,
    bar_area: Rect,
    search_state: &SearchState,
    view: &FrameView<'_>,
    now: Instant,
) -> FrameLayout {
    let ctrl = view.ctrl;
    let mut hit_map = HitMap::default();
    let frame_rect = Rect::new(0, 0, cols, bar_y.max(3));
    let (palette_scroll, cursor_xy) =
        render_search_pane(buf, frame_rect, search_state, view, &mut hit_map);

    let (is_create_unlocked, has_hc) = match search_state.selected() {
        Some(it) => match &it.target {
            SearchTarget::Create(spec) => (ctrl.can_cycle_search_host(Some(spec)), false),
            SearchTarget::NewOnMachine { .. } => (false, false),
            SearchTarget::Session { .. } | SearchTarget::Pane { .. } => (
                false,
                it.preview_pane
                    .as_ref()
                    .is_some_and(|p| !p.hc_id.is_empty()),
            ),
        },
        None => (false, false),
    };
    let left_btns = search_left_actions(is_create_unlocked, has_hc);
    let right_btns = search_right_actions(ctrl.snapshot.show_hidden);
    render_split_action_bar(
        buf,
        bar_area,
        left_btns,
        right_btns,
        ctrl.hover.button,
        &mut hit_map,
    );
    render_toast(
        buf,
        palette_toast_anchor(hit_map.palette_box),
        ctrl,
        now,
        None,
        &mut hit_map,
    );

    FrameLayout {
        hit_map,
        sessions_scroll: ctrl.sessions_scroll,
        palette_scroll,
        panes_scroll: ctrl.panes_scroll,
        peek_scroll: ctrl.peek_scroll,
        cursor_xy,
        inspected_window_id: None,
    }
}

fn render_activity_frame(
    buf: &mut Buffer,
    cols: u16,
    bar_y: u16,
    bar_area: Rect,
    activity_state: &ActivityState,
    view: &FrameView<'_>,
    now: Instant,
) -> FrameLayout {
    let ctrl = view.ctrl;
    let mut hit_map = HitMap::default();
    let frame_rect = Rect::new(0, 0, cols, bar_y.max(3));
    let (palette_scroll, cursor_xy) =
        render_activity_pane(buf, frame_rect, activity_state, view, &mut hit_map);

    let has_hc = activity_state
        .selected()
        .is_some_and(|it| !it.entry.hc_id.is_empty());
    let left_btns = activity_actions(has_hc);
    render_buttons(
        buf,
        bar_area,
        left_btns,
        ctrl.hover.button,
        false,
        false,
        &mut hit_map,
    );
    render_toast(
        buf,
        palette_toast_anchor(hit_map.palette_box),
        ctrl,
        now,
        None,
        &mut hit_map,
    );

    FrameLayout {
        hit_map,
        sessions_scroll: ctrl.sessions_scroll,
        palette_scroll,
        panes_scroll: ctrl.panes_scroll,
        peek_scroll: ctrl.peek_scroll,
        cursor_xy,
        inspected_window_id: None,
    }
}

pub(super) fn render_loading_frame(buf: &mut Buffer, area: Rect, frame: usize) -> FrameLayout {
    let cols = area.width.max(7);
    let rows = area.height.max(HUB_MIN_ROWS);
    T::clear_rect(buf, Rect::new(0, 0, cols, rows));
    if rows >= 2 {
        T::render_spans(
            buf,
            1,
            1,
            cols.saturating_sub(2),
            vec![T::span_fg(
                T::spinner_glyph(frame),
                T::state_color("working"),
            )],
            None,
        );
    }
    FrameLayout::default()
}

pub(super) fn render_frame(buf: &mut Buffer, area: Rect, ctrl: &HubController) -> FrameLayout {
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
    let frame_area = Rect::new(0, 0, cols, term_rows);
    let bar_y = term_rows.saturating_sub(1);
    let bar_area = Rect::new(1, bar_y, cols.saturating_sub(2), 1);

    let focus = column_focus(ctrl.focus_col, matches!(ctrl.mode, Mode::Normal));
    if let Mode::Activity(activity_state) = &ctrl.mode {
        let view = FrameView {
            ctrl,
            focus,
            now_ms,
            osc_by_hc: HashMap::new(),
            unseen_sessions: HashSet::new(),
        };
        return render_activity_frame(buf, cols, bar_y, bar_area, activity_state, &view, now);
    }

    let primary_osc = PrimaryOscIndex::build(&ctrl.snapshot.entries);
    let view = FrameView {
        ctrl,
        focus,
        now_ms,
        osc_by_hc: primary_osc.by_hc,
        unseen_sessions: primary_osc.unseen_sessions,
    };

    if let Mode::Search(search_state) = &ctrl.mode {
        return render_search_frame(buf, cols, bar_y, bar_area, search_state, &view, now);
    }

    let machines = &ctrl.machines;
    let has_host_bar = machines.len() > 1 && term_rows >= 7;
    let host_bar_h: u16 = if has_host_bar {
        if term_rows >= 10 { 2 } else { 1 }
    } else {
        0
    };
    let box_y0: u16 = host_bar_h;
    let box_h = bar_y.saturating_sub(box_y0).max(3);

    // Three borderless tonal column panels (Sessions + Panes + Peek) over the Crust outer shell.
    let gap: u16 = if cols >= 64 { 1 } else { 0 };
    let avail = (cols as usize).saturating_sub(2 * gap as usize).max(3);
    let left_w = ((avail * 20) / 100).clamp(1, 30) as u16;
    let panes_w = ((avail * 36) / 100).clamp(1, 56) as u16;
    let peek_w = (avail as u16).saturating_sub(left_w + panes_w).max(1);

    let left_box = Rect::new(0, box_y0, left_w, box_h);
    let panes_box = Rect::new(left_box.right() + gap, box_y0, panes_w, box_h);
    let peek_box = Rect::new(panes_box.right() + gap, box_y0, peek_w, box_h);

    let mut hit_map = HitMap {
        left: T::tonal_panel_body_rect(left_box),
        panes: T::tonal_panel_body_rect(panes_box),
        peek: T::tonal_panel_body_rect(peek_box),
        left_panel: left_box,
        panes_panel: panes_box,
        peek_panel: peek_box,
        ..Default::default()
    };

    if has_host_bar {
        render_host_bar(
            buf,
            Rect::new(0, 0, cols, host_bar_h),
            machines,
            ctrl,
            &mut hit_map,
        );
    }

    let sessions_scroll = render_left_pane(buf, left_box, &view, &mut hit_map);
    let cur = ctrl.current_row();
    let (inspected_window_id, panes_scroll, peek_scroll, peek_panel_bg) =
        render_right_details(buf, panes_box, peek_box, &view, cur, &mut hit_map);

    let left_btns = actions_for(cur, ctrl.focus_col, &ctrl.snapshot);
    let right_btns = right_actions_for(ctrl.focus_col, &ctrl.snapshot);
    render_split_action_bar(
        buf,
        bar_area,
        left_btns,
        right_btns,
        ctrl.hover.button,
        &mut hit_map,
    );

    let cursor_xy = match &ctrl.mode {
        Mode::Prompt(prompt) => render_prompt_modal(buf, frame_area, ctrl, prompt, &mut hit_map),
        Mode::ConfirmRm(confirm) => {
            render_confirm_modal(buf, frame_area, ctrl, confirm, &mut hit_map);
            None
        }
        Mode::Normal => {
            let toast_anchor = Rect::new(
                hit_map.peek_panel.x,
                T::tonal_panel_header_y(hit_map.peek_panel),
                hit_map.peek_panel.width,
                1,
            );
            render_toast(
                buf,
                toast_anchor,
                ctrl,
                now,
                Some(peek_panel_bg),
                &mut hit_map,
            );
            None
        }
        Mode::Search(_) | Mode::Activity(_) => unreachable!(),
    };

    FrameLayout {
        hit_map,
        sessions_scroll,
        palette_scroll: 0,
        panes_scroll,
        peek_scroll,
        cursor_xy,
        inspected_window_id,
    }
}
