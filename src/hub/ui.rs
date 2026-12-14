use crate::hub::ansi::parse_ansi_line;
use crate::hub::model::{
    CLOSE_SLOT, CLOSE_SLOT_BLANK, ConfirmState, DELETE_MIN_W, DELETE_RESERVE_W, DeleteHit,
    DeleteTarget, FocusCol, HUB_MIN_ROWS, HitMap, LeftRow, MACHINE_LOCAL, MachineItem, Mode,
    PromptKind, PromptState, actions_for, build_machine_items, counts_from_primary,
    find_session_entry, frame_colors, highest_status, host_visual, sub_agents_for,
    tabs_and_panes_for_row,
};
use crate::hub::state::HubController;
use crate::hub::tiles::{
    TileRenderParams, draw_planned_tiles, ordered_tile_hc_ids, plan_tabs_tiles,
};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_SESSIONS, StatusEntry, StatusSnapshot, collapse_ws, now_epoch_ms,
    primary_inbox_entries,
};
use crate::session::split_session_display;
use crate::theme::{self as T, ActionBtn};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::time::{Duration, Instant};

pub struct FrameLayout {
    pub hit_map: HitMap,
    pub sessions_scroll: usize,
    pub inbox_scroll: usize,
    pub panes_scroll: u16,
    pub peek_scroll: usize,
    pub cursor_xy: Option<(u16, u16)>,
    pub inspected_window_id: Option<i64>,
}

fn is_elapsed_state(state: &str) -> bool {
    matches!(state, "working" | "blocked" | "error" | "done")
}

fn is_unseen_attention(entry: &StatusEntry) -> bool {
    entry.unseen && matches!(entry.state.as_str(), "done" | "blocked" | "error")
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
        if e.status_since_ms > 0 && is_elapsed_state(&e.state) {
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

fn session_has_unseen(session: &str, primary_osc: &[&StatusEntry]) -> bool {
    !session.is_empty()
        && primary_osc
            .iter()
            .any(|e| e.session == session && is_unseen_attention(e))
}

fn global_status_spans(
    errors: usize,
    blocked: usize,
    working: usize,
    done: usize,
    frame: usize,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    for (st, count) in [
        ("error", errors),
        ("blocked", blocked),
        ("working", working),
        ("done", done),
    ] {
        if count > 0 {
            items.push(T::state_spans(
                st,
                frame,
                &count.to_string(),
                T::SUB1,
                bg,
                false,
            ));
        }
    }
    let mut out = Vec::new();
    if items.is_empty() {
        out.push(T::span_styled(T::ICON_CHECK, Some(T::GREEN), bg, false));
    } else {
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                out.push(T::span_styled("  ", None, bg, false));
            }
            out.extend(item);
        }
    }
    out
}

fn icon_rule_spans(
    width: usize,
    icon: &'static str,
    icon_col: Color,
    icon_bold: bool,
    rule_col: Color,
) -> Vec<Span<'static>> {
    let extra = usize::from(!icon.ends_with(' '));
    let iw = T::display_width(icon);
    if width < 2 + iw + extra {
        return vec![T::span_fg("─".repeat(width), rule_col)];
    }
    let mut segs = vec![
        T::span_fg("─ ", rule_col),
        T::span_styled(icon, Some(icon_col), None, icon_bold),
    ];
    if extra > 0 {
        segs.push(Span::raw(" "));
    }
    let fill = width.saturating_sub(T::spans_width(&segs));
    segs.push(T::span_fg("─".repeat(fill), rule_col));
    segs
}

fn clamp_scroll(sel: Option<usize>, scroll: usize, total: usize, cap: usize) -> usize {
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

fn card_layout(cap: usize, allow_caps: bool) -> (usize, usize) {
    if allow_caps && cap >= 3 {
        (3, cap / 3)
    } else {
        (1, cap.max(1))
    }
}

fn summary_icon_span(status: &str, bg: Color, frame: usize) -> Option<Span<'static>> {
    matches!(status, "error" | "blocked" | "working" | "done").then(|| {
        let (g, col) = T::state_glyph(status, frame);
        let bold = matches!(status, "error" | "blocked");
        T::span_styled(format!(" {g}"), Some(col), Some(bg), bold)
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_surface_card(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    card_h: usize,
    prefix: Vec<Span<'static>>,
    label: &str,
    label_fg: Color,
    label_bold: bool,
    badge: Vec<Span<'static>>,
    bg: Color,
    min_budget: usize,
    max_y: u16,
) -> usize {
    let w = width as usize;
    let inner_w = w.saturating_sub(2).max(4);
    let bw = T::spans_width(&badge);
    let budget = inner_w
        .saturating_sub(T::spans_width(&prefix) + bw + 1)
        .max(min_budget);
    let mut inner = prefix;
    inner.push(T::span_styled(
        T::truncate(label, budget),
        Some(label_fg),
        Some(bg),
        label_bold,
    ));
    if !badge.is_empty() {
        let pad = inner_w.saturating_sub(T::spans_width(&inner) + bw);
        if pad > 0 {
            inner.push(T::span_styled(" ".repeat(pad), None, Some(bg), false));
        }
        inner.extend(badge);
    }

    let mut drawn = 0usize;
    if w <= 2 {
        for row in 0..card_h {
            let sy = y + row as u16;
            if sy >= max_y {
                break;
            }
            T::render_spans(buf, x, sy, width, inner.clone(), Some(bg));
            drawn += 1;
        }
        return drawn;
    }

    let cw = width - 2;
    if card_h >= 3 {
        if y < max_y {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![
                    Span::raw(" "),
                    T::card_cap_top(cw as usize, bg),
                    Span::raw(" "),
                ],
                None,
            );
            drawn += 1;
        }
        if y + 1 < max_y {
            T::render_spans(buf, x, y + 1, 1, vec![Span::raw(" ")], None);
            T::render_spans(buf, x + 1, y + 1, cw, inner, Some(bg));
            T::render_spans(buf, x + 1 + cw, y + 1, 1, vec![Span::raw(" ")], None);
            drawn += 1;
        }
        if y + 2 < max_y {
            T::render_spans(
                buf,
                x,
                y + 2,
                width,
                vec![
                    Span::raw(" "),
                    T::card_cap_bot(cw as usize, bg),
                    Span::raw(" "),
                ],
                None,
            );
            drawn += 1;
        }
    } else if y < max_y {
        T::render_spans(buf, x, y, 1, vec![Span::raw(" ")], None);
        T::render_spans(buf, x + 1, y, cw, inner, Some(bg));
        T::render_spans(buf, x + 1 + cw, y, 1, vec![Span::raw(" ")], None);
        drawn += 1;
    }
    drawn
}

fn trim_trailing_space_span(spans: &mut Vec<Span<'static>>) {
    let Some(last) = spans.last_mut() else {
        return;
    };
    if let Some(trimmed) = last.content.strip_suffix(' ') {
        if trimmed
            .chars()
            .next_back()
            .is_some_and(|c| T::is_pua(c) || T::is_vg_wide_icon(c))
        {
            return;
        }
        if trimmed.is_empty() {
            spans.pop();
        } else {
            let owned = trimmed.to_owned();
            last.content = owned.into();
        }
    }
}

fn append_card_close_slot(
    badge: &mut Vec<Span<'static>>,
    cw: usize,
    row_hovered: bool,
    delete_hovered: bool,
    bg: Color,
) -> bool {
    if cw < DELETE_MIN_W {
        return false;
    }
    let reserve = cw >= DELETE_RESERVE_W;
    let show = row_hovered || delete_hovered;
    if !show && !reserve {
        return true;
    }
    if show && !reserve && cw < 16 {
        badge.clear();
    } else {
        trim_trailing_space_span(badge);
    }
    badge.push(if delete_hovered {
        T::span_styled(CLOSE_SLOT, Some(T::RED), Some(bg), true)
    } else if show {
        T::span_styled(CLOSE_SLOT, Some(T::OV1), Some(bg), false)
    } else {
        T::span_styled(CLOSE_SLOT_BLANK, None, Some(bg), false)
    });
    true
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
    } else if !offline
        && let Some(st_seg) = summary_icon_span(&m.status, bg, anim_frame)
    {
        segs.push(st_seg);
    }
    segs.push(T::pill_right(bg));
    segs
}

#[allow(clippy::too_many_arguments)]
fn render_host_bar(
    buf: &mut Buffer,
    y: u16,
    host_bar_h: u16,
    cols: u16,
    machines: &[MachineItem],
    counts: (usize, usize, usize, usize),
    ctrl: &HubController,
    hit_map: &mut HitMap,
) {
    hit_map.host_bar_h = host_bar_h;
    let total_w = cols as usize;
    if total_w < 8 || machines.is_empty() {
        return;
    }

    let sel_idx = machines
        .iter()
        .position(|m| m.key == ctrl.active_machine)
        .unwrap_or(0);

    let attached = host_bar_h >= 2;
    let status = if attached {
        let mut s = vec![T::pill_left(T::TILE_BG)];
        s.extend(global_status_spans(
            counts.0,
            counts.1,
            counts.2,
            counts.3,
            ctrl.anim_frame,
            Some(T::TILE_BG),
        ));
        s.push(T::pill_right(T::TILE_BG));
        s
    } else {
        global_status_spans(
            counts.0,
            counts.1,
            counts.2,
            counts.3,
            ctrl.anim_frame,
            None,
        )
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
            let is_sel = m.key == ctrl.active_machine;
            let is_hov = ctrl.hover_host.as_deref() == Some(m.key.as_str()) && !is_sel;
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
        hit_map.host_pills.push((y, x, x + w as u16, key));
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
    if attached {
        T::render_attached_tab_bar(buf, 0, y, cols, segs, true);
    } else {
        T::render_spans(buf, 0, y, cols, segs, None);
    }
}

fn scroll_indicator_spans(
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

/// Split vertical inner height `avail` between the top (primary) and bottom (secondary) left boxes:
/// - When Top is empty and Bottom has items (or holds focus when both are empty, e.g. `ctrl+.`
///   with an all-clear Inbox), Top hugs 1 compact slot and Bottom gets the remaining height.
/// - Otherwise, when everything fits, Bottom hugs its content (growing bottom-to-top) and Top
///   absorbs spare height so the primary focused box never looks cramped.
/// - On overflow, Top gets priority while Bottom keeps at least 2 cards (6 rows when `avail >= 12`),
///   or grows further upward if Top does not need all remaining height (snapped to 3-row cards).
fn split_left_heights(
    avail: usize,
    top_count: usize,
    bot_count: usize,
    use_caps: bool,
    top_empty_yields: bool,
) -> (usize, usize) {
    if avail <= 1 {
        return (avail, 0);
    }
    let unit = if use_caps { 3 } else { 1 };
    if top_count == 0 && (bot_count > 0 || top_empty_yields) {
        let top_cap = unit.min(avail.saturating_sub(unit)).max(1);
        return (top_cap, avail.saturating_sub(top_cap));
    }
    let top_want = top_count.max(1) * unit;
    let bot_want = bot_count.max(1) * unit;
    if top_want + bot_want <= avail {
        return (avail - bot_want, bot_want);
    }
    let floor = if use_caps {
        if avail >= 12 { 6 } else { 3 }
    } else if avail >= 4 {
        2
    } else {
        1
    };
    let top_reserve = top_want.max(floor);
    let bot_room = avail.saturating_sub(top_reserve);
    let raw_bot = bot_want.min(bot_room.max(floor));
    let bot_cap = if use_caps {
        ((raw_bot / 3) * 3).clamp(3, avail.saturating_sub(3).max(3))
    } else {
        raw_bot.clamp(1, avail - 1)
    };
    (avail.saturating_sub(bot_cap), bot_cap)
}

fn render_left_pane(
    buf: &mut Buffer,
    left_box: Rect,
    fc: crate::hub::model::FrameColors,
    ctrl: &HubController,
    primary_osc: &[&StatusEntry],
    now_ms: u64,
    hit_map: &mut HitMap,
) -> (usize, usize) {
    let sess_pairs: Vec<(usize, &LeftRow)> = ctrl
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.pane == HUB_VIEW_SESSIONS)
        .collect();
    let prog_pairs: Vec<(usize, &LeftRow)> = ctrl
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.pane == HUB_VIEW_INBOX)
        .collect();

    let inbox_on_top = ctrl.top_pane == HUB_VIEW_INBOX;

    let in_sessions = ctrl.focused_pane == HUB_VIEW_SESSIONS;
    let left_active = ctrl.focus_col == FocusCol::Left;
    let sess_icon_col = if fc.f_sessions {
        T::CYAN
    } else if in_sessions {
        T::TEXT
    } else {
        T::SURFACE2
    };
    let inbox_icon_col = if fc.f_inbox {
        T::CYAN
    } else if !in_sessions {
        T::TEXT
    } else {
        T::SURFACE2
    };

    let inner_x = left_box.x + 1;
    let inner_w = left_box.width.saturating_sub(2);
    let stacked = left_box.height >= 6;
    let (top_count, bot_count) = if inbox_on_top {
        (prog_pairs.len(), sess_pairs.len())
    } else {
        (sess_pairs.len(), prog_pairs.len())
    };
    let top_empty_yields = ctrl.focused_pane != ctrl.top_pane;

    let (use_caps, top_cap, bot_cap) = if stacked {
        let avail = (left_box.height as usize) - 4;
        let use_caps = avail >= 6;
        let (tc, bc) = split_left_heights(avail, top_count, bot_count, use_caps, top_empty_yields);
        (use_caps, tc, bc)
    } else {
        let body_h = left_box.height.saturating_sub(2) as usize;
        let avail = body_h.saturating_sub(1).max(1);
        let (tc, bc) = split_left_heights(avail, top_count, bot_count, false, top_empty_yields);
        (false, tc, bc)
    };

    let (s_cap, p_cap) = if inbox_on_top {
        (bot_cap, top_cap)
    } else {
        (top_cap, bot_cap)
    };
    let (s_card_h, s_vis) = card_layout(s_cap, use_caps);
    let (p_card_h, p_vis) = card_layout(p_cap, use_caps);

    let sel_s = ctrl
        .reveal_selection
        .then(|| sess_pairs.iter().position(|(_, r)| r.key == ctrl.selected_key))
        .flatten();
    let sel_p = ctrl
        .reveal_selection
        .then(|| prog_pairs.iter().position(|(_, r)| r.key == ctrl.selected_key))
        .flatten();
    let s_scr = clamp_scroll(sel_s, ctrl.sessions_scroll, sess_pairs.len(), s_vis);
    let i_scr = clamp_scroll(sel_p, ctrl.inbox_scroll, prog_pairs.len(), p_vis);
    hit_map.sessions_max_scroll = sess_pairs.len().saturating_sub(s_vis);
    hit_map.inbox_max_scroll = prog_pairs.len().saturating_sub(p_vis);

    let sess_scroll_hint = scroll_indicator_spans(
        s_scr > 0,
        s_scr + s_vis < sess_pairs.len(),
        fc.f_sessions,
    );
    let inbox_scroll_hint = scroll_indicator_spans(
        i_scr > 0,
        i_scr + p_vis < prog_pairs.len(),
        fc.f_inbox,
    );

    let (sess_area, inbox_area) = if stacked {
        let top_box = Rect::new(left_box.x, left_box.y, left_box.width, top_cap as u16 + 2);
        let bot_box = Rect::new(
            left_box.x,
            top_box.bottom(),
            left_box.width,
            left_box.height - top_box.height,
        );
        let (sess_box, inbox_box) = if inbox_on_top {
            (bot_box, top_box)
        } else {
            (top_box, bot_box)
        };
        T::draw_glass_frame(
            buf,
            sess_box,
            fc.sessions,
            vec![T::span_styled(
                T::ICON_SESSIONS,
                Some(sess_icon_col),
                None,
                in_sessions,
            )],
            sess_scroll_hint,
            None,
        );
        T::draw_glass_frame(
            buf,
            inbox_box,
            fc.inbox,
            vec![T::span_styled(
                T::ICON_INBOX,
                Some(inbox_icon_col),
                None,
                !in_sessions,
            )],
            inbox_scroll_hint,
            None,
        );
        hit_map.left_div_y = Some(bot_box.y);
        (
            Rect::new(inner_x, sess_box.y + 1, inner_w, s_cap as u16),
            Rect::new(inner_x, inbox_box.y + 1, inner_w, p_cap as u16),
        )
    } else {
        let single_border = if fc.f_sessions || fc.f_inbox {
            T::CYAN
        } else {
            T::BORDER
        };
        let (top_icon, top_col, top_bold, top_hint, bot_icon, bot_col, bot_bold) = if inbox_on_top {
            (
                T::ICON_INBOX,
                inbox_icon_col,
                !in_sessions,
                inbox_scroll_hint,
                T::ICON_SESSIONS,
                sess_icon_col,
                in_sessions,
            )
        } else {
            (
                T::ICON_SESSIONS,
                sess_icon_col,
                in_sessions,
                sess_scroll_hint,
                T::ICON_INBOX,
                inbox_icon_col,
                !in_sessions,
            )
        };
        T::draw_glass_frame(
            buf,
            left_box,
            single_border,
            vec![T::span_styled(top_icon, Some(top_col), None, top_bold)],
            top_hint,
            None,
        );
        let body_h = left_box.height.saturating_sub(2);
        let top_h = (top_cap as u16).min(body_h);
        let div_y = left_box.y + 1 + top_h;
        let bot_y = if div_y < left_box.bottom().saturating_sub(1) {
            hit_map.left_div_y = Some(div_y);
            let div = icon_rule_spans(
                inner_w as usize,
                bot_icon,
                bot_col,
                bot_bold,
                T::DIVIDER,
            );
            T::render_spans(buf, inner_x, div_y, inner_w, div, None);
            div_y + 1
        } else {
            div_y
        };
        let bot_h = left_box.bottom().saturating_sub(1).saturating_sub(bot_y);
        let top_area = Rect::new(inner_x, left_box.y + 1, inner_w, top_h);
        let bot_area = Rect::new(inner_x, bot_y, inner_w, bot_h);
        if inbox_on_top {
            (bot_area, top_area)
        } else {
            (top_area, bot_area)
        }
    };

    let cw = inner_w.saturating_sub(2) as usize;

    let draw_row_card = |buf: &mut Buffer,
                         section_area: Rect,
                         cur_y: &mut u16,
                         row_idx: usize,
                         r: &LeftRow,
                         card_h: usize,
                         hit_map: &mut HitMap| {
        let e = &r.entry;
        let is_sel = r.key == ctrl.selected_key;
        let row_hovered = r.key == ctrl.hover_left;
        let is_hov = row_hovered && !is_sel;
        let can_delete = r.is_session() || !e.hc_id.is_empty();
        let del_hovered = can_delete
            && matches!(
                ctrl.hover_delete.as_ref(),
                Some(DeleteTarget::LeftRow(k)) if k == &r.key
            );
        let card_y = section_area.y + *cur_y;
        let limit_y = section_area.bottom();
        let (drawn, has_delete) = if r.is_session() {
            let is_open = e.state == "open";
            let sess_st = highest_status(
                e.status_counts
                    .iter()
                    .filter(|(_, cnt)| *cnt > 0)
                    .map(|(st, _)| st.as_str()),
            );
            let bg = T::surface_bg(sess_st, ctrl.anim_frame, is_sel, left_active, is_hov);
            let mut prefix = T::card_gutter(
                r.digit,
                is_sel,
                is_hov,
                left_active && in_sessions,
                bg,
                T::VG_GUTTER_BAR,
            );
            let has_unseen = session_has_unseen(&e.session, primary_osc);
            let mut badge = summary_icon_span(sess_st, bg, ctrl.anim_frame)
                .map(|seg| {
                    let mut b = Vec::new();
                    if has_unseen && (section_area.width as usize) >= 22 {
                        b.push(T::span_styled(
                            " ●",
                            Some(T::pulse_color(sess_st, ctrl.anim_frame)),
                            Some(bg),
                            true,
                        ));
                    }
                    b.push(seg);
                    b.push(T::span_styled(" ", None, Some(bg), false));
                    b
                })
                .unwrap_or_default();
            let has_delete =
                append_card_close_slot(&mut badge, cw, row_hovered, del_hovered, bg);
            let (_, short) = split_session_display(&e.session);
            let (att_icon, att_col) = T::attach_icon(is_open);
            prefix.push(T::span_styled(
                format!("{att_icon}{}", T::icon_gap(att_icon)),
                Some(att_col),
                Some(bg),
                false,
            ));
            let drawn = draw_surface_card(
                buf,
                section_area.x,
                card_y,
                section_area.width,
                card_h,
                prefix,
                short,
                if is_open || is_sel { T::TEXT } else { T::OV1 },
                is_open || is_sel,
                badge,
                bg,
                2,
                limit_y,
            );
            (drawn, has_delete)
        } else {
            let bg = T::surface_bg(&e.state, ctrl.anim_frame, is_sel, left_active, is_hov);
            let gutter = T::card_gutter(
                r.digit,
                is_sel,
                is_hov,
                left_active && !in_sessions,
                bg,
                T::VG_GUTTER_BAR,
            );
            let (g, gc) = T::state_glyph(&e.state, ctrl.anim_frame);
            let unseen = is_unseen_attention(e);
            let elapsed = is_elapsed_state(&e.state)
                .then(|| format_elapsed(e.status_since_ms, now_ms))
                .flatten();
            let prog_src = if !e.app.is_empty() {
                e.app.as_str()
            } else {
                e.title.as_str()
            };
            let (pi, pc) = T::program_icon(prog_src);
            let label = if !e.app.is_empty() {
                e.app.as_str()
            } else if !e.title.is_empty() {
                e.title.as_str()
            } else {
                e.hc_id.as_str()
            };
            let mut prefix = gutter;
            prefix.push(T::span_styled(
                format!("{g}{}", T::icon_gap(&g)),
                Some(gc),
                Some(bg),
                unseen,
            ));
            prefix.push(T::span_styled(
                format!("{pi}{}", T::icon_gap(pi)),
                Some(pc),
                Some(bg),
                false,
            ));

            let inner_w = cw.max(4);
            let close_extra = if can_delete && (cw >= DELETE_RESERVE_W || row_hovered) {
                2
            } else {
                0
            };
            let rem = inner_w.saturating_sub(T::spans_width(&prefix) + 1 + close_extra);
            let want_label = T::display_width(label).min(6);
            let dot_col = T::pulse_color(&e.state, ctrl.anim_frame);
            let mut badge = match (unseen, elapsed.as_deref()) {
                (true, Some(dur)) if rem >= want_label + 3 + dur.len() => vec![
                    T::span_styled("● ", Some(dot_col), Some(bg), true),
                    T::span_styled(format!("{dur} "), Some(T::SUB0), Some(bg), false),
                ],
                (true, _) if rem >= want_label.min(4) + 2 => {
                    vec![T::span_styled("● ", Some(dot_col), Some(bg), true)]
                }
                (false, Some(dur)) if rem >= want_label + 1 + dur.len() => {
                    vec![T::span_styled(
                        format!("{dur} "),
                        Some(T::OV1),
                        Some(bg),
                        false,
                    )]
                }
                _ => Vec::new(),
            };
            if let Some(p) = e.progress
                && matches!(e.state.as_str(), "working" | "blocked")
                && rem >= want_label + 3 + T::spans_width(&badge)
            {
                badge.insert(
                    0,
                    T::span_styled(
                        format!("{} ", T::donut_glyph(p)),
                        Some(dot_col),
                        Some(bg),
                        false,
                    ),
                );
            }
            let has_delete = can_delete
                && append_card_close_slot(&mut badge, cw, row_hovered, del_hovered, bg);

            let emph = is_sel || unseen || T::is_pulsing_state(&e.state);
            let label_fg = if emph {
                T::TEXT
            } else if e.is_open() {
                T::SUB1
            } else {
                T::OV1
            };
            let drawn = draw_surface_card(
                buf,
                section_area.x,
                card_y,
                section_area.width,
                card_h,
                prefix,
                label,
                label_fg,
                emph,
                badge,
                bg,
                1,
                limit_y,
            );
            (drawn, has_delete)
        };
        for off in 0..drawn {
            hit_map.left_rows.insert(card_y + off as u16, row_idx);
        }
        let content_off = usize::from(card_h >= 3);
        if has_delete && drawn > content_off {
            hit_map.delete_hits.push(DeleteHit {
                y: card_y + content_off as u16,
                x0: section_area.x + section_area.width - 4,
                x1: section_area.x + section_area.width - 1,
                target: DeleteTarget::LeftRow(r.key.clone()),
            });
        }
        *cur_y += drawn as u16;
    };

    if sess_pairs.is_empty() {
        let y = sess_area.y + u16::from(use_caps && sess_area.height >= 2);
        if y < sess_area.bottom() {
            T::render_spans(
                buf,
                sess_area.x,
                y,
                sess_area.width,
                vec![
                    T::span_styled("  a", Some(T::PEACH), None, true),
                    T::span_fg("  new session", T::OV1),
                ],
                None,
            );
        }
    } else {
        let mut cur_y = 0u16;
        let end = (s_scr + s_vis).min(sess_pairs.len());
        for &(row_idx, r) in &sess_pairs[s_scr..end] {
            if sess_area.y + cur_y >= sess_area.bottom() {
                break;
            }
            draw_row_card(buf, sess_area, &mut cur_y, row_idx, r, s_card_h, hit_map);
        }
    }

    if prog_pairs.is_empty() {
        let y = inbox_area.y + u16::from(use_caps && inbox_area.height >= 2);
        if y < inbox_area.bottom() {
            T::render_spans(
                buf,
                inbox_area.x,
                y,
                inbox_area.width,
                vec![
                    Span::raw("  "),
                    T::span_fg(T::ICON_CHECK, T::GREEN),
                    T::span_fg(" all clear", T::OV1),
                ],
                None,
            );
        }
    } else {
        let mut cur_y = 0u16;
        let end = (i_scr + p_vis).min(prog_pairs.len());
        for &(row_idx, r) in &prog_pairs[i_scr..end] {
            if inbox_area.y + cur_y >= inbox_area.bottom() {
                break;
            }
            draw_row_card(buf, inbox_area, &mut cur_y, row_idx, r, p_card_h, hit_map);
        }
    }

    (s_scr, i_scr)
}

fn wrap_text(text: &str, max_w: usize) -> Vec<String> {
    let joined = collapse_ws(text);
    let clean = T::ensure_pua_spacing(&joined);
    if clean.is_empty() || max_w == 0 {
        return Vec::new();
    }
    if T::display_width(&clean) <= max_w {
        return vec![clean];
    }
    let words: Vec<&str> = clean.split(' ').collect();
    let mut cur = String::new();
    for (i, &w) in words.iter().enumerate() {
        let cand = if cur.is_empty() {
            w.to_owned()
        } else {
            format!("{cur} {w}")
        };
        if T::display_width(&cand) <= max_w {
            cur = cand;
            continue;
        }
        if !cur.is_empty() {
            return vec![cur, T::truncate(&words[i..].join(" "), max_w)];
        }
        let rest = words[i + 1..].join(" ");
        return if rest.is_empty() {
            vec![T::truncate(w, max_w)]
        } else {
            vec![T::truncate(w, max_w), T::truncate(&rest, max_w)]
        };
    }
    if cur.is_empty() {
        Vec::new()
    } else {
        vec![cur]
    }
}

struct InspectedPane<'a> {
    hc_id: String,
    osc: Option<&'a StatusEntry>,
    pane: Option<&'a StatusEntry>,
}

struct InspectorView {
    header_spans: Vec<Span<'static>>,
    card_bg: Color,
    lines: Vec<Vec<Span<'static>>>,
    meta: PeekScrollMeta,
}

fn primary_osc_for_hc<'a>(
    hc_id: &str,
    primary_osc: &[&'a StatusEntry],
) -> Option<&'a StatusEntry> {
    if hc_id.is_empty() {
        return None;
    }
    primary_osc.iter().copied().find(|e| e.hc_id == hc_id)
}

fn inspector_pane_rank(osc: Option<&StatusEntry>, pane: Option<&StatusEntry>, is_active: bool) -> u8 {
    let (state, unseen) = match osc {
        Some(e) => (e.state.as_str(), is_unseen_attention(e)),
        None => match pane {
            Some(p) => (p.state.as_str(), p.unseen),
            None => ("", false),
        },
    };
    match state {
        "blocked" => 6,
        "error" => 5,
        "done" if unseen => 4,
        "working" => 3,
        "done" => 2,
        _ if is_active => 1,
        _ => 0,
    }
}

fn resolve_inspected_pane<'a>(
    row: &'a LeftRow,
    ctrl: &'a HubController,
    primary_osc: &[&'a StatusEntry],
    tile_ids: &[String],
    active_hc_ids: &[&str],
    panes_by_hc: &'a std::collections::HashMap<String, StatusEntry>,
) -> Option<InspectedPane<'a>> {
    // 1. Hovered tile takes immediate priority for effortless inspection.
    if !ctrl.hover_detail.is_empty()
        && let Some(hc) = tile_ids.iter().find(|id| {
            panes_by_hc
                .get(id.as_str())
                .is_some_and(|p| p.key == ctrl.hover_detail)
        })
    {
        return Some(InspectedPane {
            hc_id: hc.clone(),
            osc: primary_osc_for_hc(hc, primary_osc),
            pane: panes_by_hc.get(hc.as_str()),
        });
    }

    // 2. Keyboard-focused tile in Panes (or Peek entered from a selected tile) drives the Inspector live.
    if (ctrl.focus_col == FocusCol::Panes
        || (ctrl.focus_col == FocusCol::Peek && ctrl.tile_selected))
        && !tile_ids.is_empty()
    {
        let idx = ctrl.detail_sel_idx.min(tile_ids.len() - 1);
        let hc = &tile_ids[idx];
        return Some(InspectedPane {
            hc_id: hc.clone(),
            osc: primary_osc_for_hc(hc, primary_osc),
            pane: panes_by_hc.get(hc.as_str()),
        });
    }

    // 3. When an Inbox row is selected, inspect it directly.
    if !row.is_session() {
        let hc = row.entry.hc_id.clone();
        return Some(InspectedPane {
            osc: Some(&row.entry),
            pane: panes_by_hc.get(hc.as_str()),
            hc_id: hc,
        });
    }

    // 4. When a Session row is selected, auto-inspect the most urgent pane in the session.
    if tile_ids.is_empty() {
        return None;
    }
    let mut best_idx = 0usize;
    let mut best_rank = 0u8;
    for (idx, hc) in tile_ids.iter().enumerate() {
        let osc = primary_osc_for_hc(hc, primary_osc);
        let pane = panes_by_hc.get(hc.as_str());
        let is_active = active_hc_ids.contains(&hc.as_str());
        let rank = inspector_pane_rank(osc, pane, is_active);
        if idx == 0 || rank > best_rank {
            best_rank = rank;
            best_idx = idx;
        }
    }
    let hc = &tile_ids[best_idx];
    Some(InspectedPane {
        hc_id: hc.clone(),
        osc: primary_osc_for_hc(hc, primary_osc),
        pane: panes_by_hc.get(hc.as_str()),
    })
}

fn has_active_toast(ctrl: &HubController) -> bool {
    ctrl.mode == Mode::Normal && (ctrl.toast.is_some() || !ctrl.snapshot.error.is_empty())
}

fn resolve_inspector_prog(inspected: &InspectedPane<'_>) -> Option<((&'static str, Color), String)> {
    // Prefer explicit app (OSC 7501 app, then foreground command fallback on pane) over titles.
    for entry in [inspected.osc, inspected.pane].into_iter().flatten() {
        let app = collapse_ws(&entry.app);
        if !app.is_empty() {
            return Some((T::program_icon(&app), app));
        }
    }
    for entry in [inspected.pane, inspected.osc].into_iter().flatten() {
        let title = collapse_ws(&entry.title);
        if !title.is_empty() && title != entry.hc_id && !T::is_title_dir_path(&title) {
            let icon = T::program_icon_match_title(&title).unwrap_or((T::ICON_TERM, T::OV1));
            return Some((icon, title));
        }
    }
    None
}

fn build_inspector_header(
    width: usize,
    hc_id: &str,
    is_open: bool,
    prog: Option<((&'static str, Color), &str)>,
    cwd: &str,
    is_remote: bool,
) -> Vec<Span<'static>> {
    let mut left: Vec<Span<'static>> = Vec::new();
    let hc_max = if prog.is_some() {
        (width / 3).saturating_sub(5).clamp(4, 14)
    } else {
        (width / 2).saturating_sub(8).max(4)
    };
    if !hc_id.is_empty() && width >= 14 {
        let (st_icon, st_col) = T::attach_icon(is_open);
        left.push(Span::raw(" "));
        left.extend(T::chip_spans(st_icon, &T::truncate(hc_id, hc_max), st_col));
    }
    let left1_w = T::spans_width(&left);

    if let Some(((p_icon, p_col), p_label)) = prog
        && !p_label.is_empty()
    {
        let right_reserve = if cwd.is_empty() { 1 } else { 12 };
        let avail_for_prog = width.saturating_sub(left1_w + right_reserve);
        if avail_for_prog >= 9 {
            let prog_max = (avail_for_prog - 6).min(18);
            left.push(Span::raw(" "));
            left.extend(T::chip_spans(p_icon, &T::truncate(p_label, prog_max), p_col));
        }
    }
    let left_w = T::spans_width(&left);

    let mut right: Vec<Span<'static>> = Vec::new();
    let cwd_max = width.saturating_sub(left_w + 8);
    if !cwd.is_empty() && cwd_max >= 4 {
        let short = T::short_cwd(cwd, cwd_max, is_remote);
        if !short.is_empty() {
            right.extend(T::chip_spans(T::ICON_FOLDER, &short, T::PEACH));
            right.push(Span::raw(" "));
        }
    }
    let fill = width.saturating_sub(left_w + T::spans_width(&right));
    if fill > 0 {
        left.push(Span::raw(" ".repeat(fill)));
    }
    left.extend(right);
    left
}

#[derive(Default, Clone, Copy)]
struct PeekScrollMeta {
    peek_scroll: usize,
    max_scroll: usize,
    page_step: usize,
    bottom_anchored: bool,
    has_above: bool,
    has_below: bool,
}

#[allow(clippy::too_many_arguments)]
fn push_peek_tail(
    out: &mut Vec<Vec<Span<'static>>>,
    preview_lines: Option<&[String]>,
    is_open: bool,
    max_lines: usize,
    requested_scroll: usize,
    content_w: usize,
    bar_col: Color,
    card_bg: Color,
    is_alert: bool,
) -> PeekScrollMeta {
    let prefix = || {
        vec![
            Span::raw(" "),
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(bar_col), Some(card_bg), is_alert),
            T::span_styled(" ", None, Some(card_bg), false),
        ]
    };
    if let Some(lines) = preview_lines
        && !lines.is_empty()
    {
        let avail = max_lines.saturating_sub(out.len());
        let need_sep = !out.is_empty() && avail >= 3;
        if need_sep {
            let mut sep = prefix();
            sep.push(T::span_styled(
                "─".repeat(content_w),
                Some(T::SURFACE1),
                Some(card_bg),
                false,
            ));
            out.push(sep);
        }
        let rows = avail.saturating_sub(usize::from(need_sep));
        if rows == 0 {
            return PeekScrollMeta {
                page_step: 1,
                bottom_anchored: true,
                ..Default::default()
            };
        }
        let max_scroll = lines.len().saturating_sub(rows);
        let scroll = requested_scroll.min(max_scroll);
        let end = lines.len() - scroll;
        let start = end.saturating_sub(rows);
        for raw in &lines[start..end] {
            let mut segs = prefix();
            segs.extend(parse_ansi_line(raw, content_w, card_bg));
            out.push(segs);
        }
        for _ in (end - start)..rows {
            out.push(prefix());
        }
        return PeekScrollMeta {
            peek_scroll: scroll,
            max_scroll,
            page_step: (rows / 2).max(1),
            bottom_anchored: true,
            has_above: start > 0,
            has_below: scroll > 0,
        };
    }

    if out.is_empty() && preview_lines.is_some() {
        let mut row = prefix();
        row.push(T::span_styled("(empty)", Some(T::OV1), Some(card_bg), false));
        out.push(row);
    } else if out.is_empty() && is_open {
        let mut row = prefix();
        row.push(T::span_styled(
            "loading preview…",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        out.push(row);
    } else if !is_open {
        let mut hint = prefix();
        hint.push(T::span_styled(
            "detached · press ",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        hint.push(T::span_styled("p", Some(T::CYAN), Some(card_bg), true));
        hint.push(T::span_styled(" to peek", Some(T::OV1), Some(card_bg), false));
        out.push(hint);
    }

    if out.len() > max_lines {
        let max_scroll = out.len() - max_lines;
        let scroll = requested_scroll.min(max_scroll);
        *out = out.drain(..).skip(scroll).take(max_lines).collect();
        return PeekScrollMeta {
            peek_scroll: scroll,
            max_scroll,
            page_step: (max_lines / 2).max(1),
            bottom_anchored: false,
            has_above: scroll > 0,
            has_below: scroll < max_scroll,
        };
    }
    PeekScrollMeta {
        page_step: 1,
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_inspector(
    inspected: &InspectedPane<'_>,
    inspected_wid: Option<i64>,
    ctrl: &HubController,
    width: usize,
    max_lines: usize,
    now_ms: u64,
    is_remote: bool,
    fallback_cwd: &str,
) -> Option<InspectorView> {
    let inner_w = width.saturating_sub(2).max(4);
    let content_w = width.saturating_sub(5).max(4);
    let cwd = inspected
        .osc
        .map(|e| e.cwd.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            inspected
                .pane
                .map(|p| p.cwd.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(fallback_cwd);
    let header_cwd = if has_active_toast(ctrl) { "" } else { cwd };
    let is_open = inspected_wid.is_some();
    let preview_lines = inspected_wid.and_then(|wid| ctrl.preview_lines(wid));
    let has_live_preview = preview_lines.is_some_and(|l| !l.is_empty());
    let prog_owned = resolve_inspector_prog(inspected);
    let prog_ref = prog_owned
        .as_ref()
        .map(|&(icon, ref label)| (icon, label.as_str()));

    let Some(e) = inspected.osc else {
        if inspected.hc_id.is_empty() && cwd.is_empty() && !is_open {
            return None;
        }
        let header_spans = build_inspector_header(
            width,
            &inspected.hc_id,
            is_open,
            prog_ref,
            header_cwd,
            is_remote,
        );
        let mut out = Vec::new();
        let meta = push_peek_tail(
            &mut out,
            preview_lines,
            is_open,
            max_lines,
            ctrl.peek_scroll,
            content_w,
            T::SURFACE2,
            T::TILE_BG,
            false,
        );
        return Some(InspectorView {
            header_spans,
            card_bg: T::TILE_BG,
            lines: out,
            meta,
        });
    };

    let scol = T::state_color(&e.state);
    let is_alert = matches!(e.state.as_str(), "blocked" | "error" | "working" | "done");
    let card_bg = T::status_card_bg(&e.state, ctrl.anim_frame);
    let bar_col = if is_alert {
        T::pulse_color(&e.state, ctrl.anim_frame)
    } else {
        T::SURFACE2
    };
    let header_spans = build_inspector_header(
        width,
        &inspected.hc_id,
        is_open,
        prog_ref,
        header_cwd,
        is_remote,
    );

    let card_prefix = || -> Vec<Span<'static>> {
        vec![
            Span::raw(" "),
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(bar_col), Some(card_bg), is_alert),
            T::span_styled(" ", None, Some(card_bg), false),
        ]
    };

    let mut out = Vec::new();
    let unseen = is_unseen_attention(e);
    let elapsed = is_elapsed_state(&e.state)
        .then(|| format_elapsed(e.status_since_ms, now_ms))
        .flatten();
    let state_label = if is_alert {
        e.state.to_ascii_uppercase()
    } else {
        e.state.clone()
    };

    let detail = if !e.msg.is_empty() {
        e.msg.as_str()
    } else if e.title != e.app {
        e.title.as_str()
    } else {
        ""
    };

    let mut st_segs = card_prefix();
    st_segs.extend(T::state_spans(
        &e.state,
        ctrl.anim_frame,
        &state_label,
        scol,
        Some(card_bg),
        is_alert,
    ));
    if let Some(kind) = e.kind.as_deref()
        && !kind.is_empty()
    {
        st_segs.push(T::span_styled("  ", None, Some(card_bg), false));
        st_segs.extend(T::kind_spans(kind, Some(card_bg)));
    }

    let mut right_meta: Vec<Span<'static>> = Vec::new();
    if unseen {
        right_meta.push(T::span_styled(
            "●",
            Some(T::pulse_color(&e.state, ctrl.anim_frame)),
            Some(card_bg),
            true,
        ));
    }
    if let Some(ref dur) = elapsed {
        if !right_meta.is_empty() {
            right_meta.push(T::span_styled(" ", None, Some(card_bg), false));
        }
        right_meta.push(T::span_styled(
            dur.clone(),
            Some(if unseen { scol } else { T::SUB0 }),
            Some(card_bg),
            unseen,
        ));
    }
    let meta_w = T::spans_width(&right_meta);
    let mut inline_detail_used = false;
    if has_live_preview && !detail.is_empty() {
        let cur_w = T::spans_width(&st_segs);
        let avail_msg = width
            .saturating_sub(1 + cur_w + 1 + meta_w + usize::from(meta_w > 0) + 1);
        if avail_msg >= 10 {
            let short = T::truncate(&collapse_ws(detail), avail_msg);
            st_segs.push(T::span_styled(" ", None, Some(card_bg), false));
            st_segs.push(T::span_styled(
                short,
                Some(T::TEXT),
                Some(card_bg),
                e.state == "blocked",
            ));
            inline_detail_used = true;
        }
    }
    if meta_w > 0 {
        let cur_w = T::spans_width(&st_segs);
        if cur_w + 1 + meta_w < width.saturating_sub(1) {
            let gap = if inline_detail_used {
                width.saturating_sub(1 + cur_w + meta_w + 1).max(1)
            } else {
                1
            };
            st_segs.push(T::span_styled(" ".repeat(gap), None, Some(card_bg), false));
            st_segs.extend(right_meta);
        }
    }

    out.push(st_segs);

    if !detail.is_empty() && !inline_detail_used {
        let detail_lines = wrap_text(detail, inner_w.saturating_sub(4).max(8));
        let limit = if has_live_preview { 1 } else { detail_lines.len() };
        for wl in detail_lines.into_iter().take(limit) {
            let mut segs = card_prefix();
            segs.push(T::span_styled(
                wl,
                Some(T::TEXT),
                Some(card_bg),
                e.state == "blocked",
            ));
            out.push(segs);
        }
    }

    if let Some(prog) = e.progress
        && matches!(e.state.as_str(), "working" | "blocked")
    {
        let pct_str = format!(" {prog}%");
        let bw = inner_w
            .saturating_sub(4 + T::display_width(&pct_str))
            .clamp(8, 30);
        let mut bar_segs = card_prefix();
        bar_segs.extend(T::progress_bar_spans(
            prog,
            bw,
            scol,
            card_bg,
            ctrl.anim_frame,
            e.state == "working",
        ));
        bar_segs.push(T::span_styled(pct_str, Some(scol), Some(card_bg), true));
        out.push(bar_segs);
    }

    let subs = sub_agents_for(e, &ctrl.snapshot);
    if !subs.is_empty() {
        let sub_cap = if has_live_preview { 2 } else { subs.len() };
        let shown = &subs[..subs.len().min(sub_cap)];
        for (i, sub) in shown.iter().enumerate() {
            let (sg, sgc) = T::state_glyph(&sub.state, ctrl.anim_frame);
            let raw_label = if !sub.title.is_empty() {
                sub.title.as_str()
            } else if !sub.record_id.is_empty() {
                sub.record_id.rsplit('/').next().unwrap_or("sub")
            } else if !sub.app.is_empty() {
                sub.app.as_str()
            } else {
                "sub"
            };
            let pct_v = match sub.progress {
                Some(p) if matches!(sub.state.as_str(), "working" | "blocked") => {
                    format!(" {}", T::icon_text(&T::donut_glyph(p), &format!("{p}%")))
                }
                _ => String::new(),
            };
            let max_label = if !sub.msg.is_empty() {
                inner_w.saturating_sub(20).clamp(8, 22)
            } else {
                inner_w.saturating_sub(10).max(8)
            };
            let mut segs = card_prefix();
            let branch = if i + 1 == shown.len() {
                format!("{} ", T::VG_TREE_END)
            } else {
                format!("{} ", T::VG_TREE_TEE)
            };
            segs.push(T::span_styled(branch, Some(T::SURFACE2), Some(card_bg), false));
            segs.push(T::span_styled(
                T::icon_text(&sg, &T::truncate(raw_label, max_label)),
                Some(sgc),
                Some(card_bg),
                true,
            ));
            if !pct_v.is_empty() {
                segs.push(T::span_styled(pct_v, Some(sgc), Some(card_bg), false));
            }
            let sub_unseen = is_unseen_attention(sub);
            if sub_unseen && T::spans_width(&segs) + 2 <= width.saturating_sub(1) {
                segs.push(T::span_styled(
                    " ●",
                    Some(T::pulse_color(&sub.state, ctrl.anim_frame)),
                    Some(card_bg),
                    true,
                ));
            }
            if is_elapsed_state(&sub.state)
                && let Some(dur) = format_elapsed(sub.status_since_ms, now_ms)
                && T::spans_width(&segs) + 1 + T::display_width(&dur) <= width.saturating_sub(1)
            {
                segs.push(T::span_styled(
                    format!(" {dur}"),
                    Some(T::OV1),
                    Some(card_bg),
                    false,
                ));
            }
            let mb = width.saturating_sub(2 + T::spans_width(&segs));
            if !sub.msg.is_empty() && mb >= 3 {
                segs.push(T::span_styled(
                    format!(" {}", T::truncate(&sub.msg, mb)),
                    Some(T::SUB0),
                    Some(card_bg),
                    false,
                ));
            }
            out.push(segs);
        }
    }

    let meta = push_peek_tail(
        &mut out,
        preview_lines,
        is_open,
        max_lines,
        ctrl.peek_scroll,
        content_w,
        bar_col,
        card_bg,
        is_alert,
    );

    Some(InspectorView {
        header_spans,
        card_bg,
        lines: out,
        meta,
    })
}

fn draw_inspector_block(buf: &mut Buffer, area: Rect, iv: InspectorView) {
    let rem = area.height;
    if rem == 0 {
        return;
    }
    let card_w = area.width.saturating_sub(2) as usize;
    if iv.lines.is_empty() {
        if !iv.header_spans.is_empty() {
            T::render_spans(buf, area.x, area.y, area.width, iv.header_spans, None);
        }
        return;
    }
    let draw_header = rem >= 2;
    let use_caps = draw_header && rem >= 4 && card_w > 0;
    let chrome_rows = usize::from(draw_header) + if use_caps { 2 } else { 0 };
    let max_card_lines = (rem as usize).saturating_sub(chrome_rows).max(1);
    let mut sy = area.y;
    if draw_header {
        T::render_spans(buf, area.x, sy, area.width, iv.header_spans, None);
        sy += 1;
    }
    if use_caps {
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width,
            vec![
                Span::raw(" "),
                T::card_cap_top(card_w, iv.card_bg),
                Span::raw(" "),
            ],
            None,
        );
        sy += 1;
    }
    let visible: Vec<_> = iv.lines.into_iter().take(max_card_lines).collect();
    let total = visible.len();
    for (idx, mut sl) in visible.into_iter().enumerate() {
        if let Some(rail) = sl.get_mut(1) {
            rail.content = std::borrow::Cow::Owned(T::rail_char(idx, total).to_string());
        }
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width.saturating_sub(1),
            sl,
            Some(iv.card_bg),
        );
        sy += 1;
    }
    if use_caps && sy < area.bottom() {
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width,
            vec![
                Span::raw(" "),
                T::card_cap_bot(card_w, iv.card_bg),
                Span::raw(" "),
            ],
            None,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_right_details(
    buf: &mut Buffer,
    panes_box: Rect,
    panes_area: Rect,
    peek_box: Rect,
    peek_area: Rect,
    peek_status: Vec<Span<'static>>,
    fc: crate::hub::model::FrameColors,
    row: Option<&LeftRow>,
    ctrl: &HubController,
    primary_osc: &[&StatusEntry],
    now_ms: u64,
    hit_map: &mut HitMap,
) -> (Option<i64>, u16, usize) {
    let panes_col = if fc.f_panes { T::CYAN } else { T::SUB1 };
    let draw_panes_frame = |buf: &mut Buffer, scroll_hint: Vec<Span<'static>>| {
        T::draw_glass_frame(
            buf,
            panes_box,
            fc.panes,
            vec![T::span_styled(T::ICON_TAB, Some(panes_col), None, fc.f_panes)],
            scroll_hint,
            None,
        );
    };
    let peek_col = if fc.f_peek { T::CYAN } else { T::SUB1 };
    let draw_peek_frame =
        |buf: &mut Buffer, scroll_hint: Vec<Span<'static>>, status: Vec<Span<'static>>| {
            let mut right = scroll_hint;
            if !status.is_empty() {
                if !right.is_empty() {
                    right.push(Span::raw(" "));
                }
                right.extend(status);
            }
            T::draw_glass_frame(
                buf,
                peek_box,
                fc.peek,
                vec![T::span_styled(T::ICON_TERM, Some(peek_col), None, fc.f_peek)],
                right,
                None,
            );
        };

    let Some(row) = row else {
        draw_panes_frame(buf, Vec::new());
        draw_peek_frame(buf, Vec::new(), peek_status);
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

    let e = &row.entry;
    let sess_entry = find_session_entry(row, &ctrl.snapshot);
    let (machine, _) = split_session_display(&e.session);
    let fallback_cwd = if !e.cwd.is_empty() {
        e.cwd.as_str()
    } else {
        sess_entry.map_or("", |s| s.cwd.as_str())
    };

    let (tabs, panes_by_hc) = tabs_and_panes_for_row(row, &ctrl.snapshot);
    let tile_ids = ordered_tile_hc_ids(&tabs, &panes_by_hc);
    let active_hc_ids: Vec<&str> = tabs.iter().map(|t| t.active_hc_id.as_str()).collect();
    let inspected = resolve_inspected_pane(
        row,
        ctrl,
        primary_osc,
        &tile_ids,
        &active_hc_ids,
        &panes_by_hc,
    );
    let inspected_wid = inspected.as_ref().and_then(|ins| {
        ins.pane
            .and_then(|p| p.window_id)
            .or_else(|| ins.osc.and_then(|o| o.window_id))
    });
    hit_map.inspected_entry = inspected
        .as_ref()
        .and_then(|ins| ins.pane.or(ins.osc).cloned());
    hit_map.inspected_session = e.session.clone();

    let detail_focus = ctrl.focus_col == FocusCol::Panes;
    let hover_delete_tile = match ctrl.hover_delete.as_ref() {
        Some(DeleteTarget::Tile(k)) => Some(k.as_str()),
        _ => None,
    };
    let highlight_hc = if inspected.is_some() || !row.is_session() {
        inspected.as_ref().map_or("", |ins| ins.hc_id.as_str())
    } else {
        ""
    };

    let tiles_inner = Rect::new(
        panes_area.x + 1,
        panes_area.y,
        panes_area.width.saturating_sub(2),
        panes_area.height,
    );
    let tile_params = TileRenderParams {
        tabs: &tabs,
        panes_by_hc: &panes_by_hc,
        session: &e.session,
        detail_focus,
        reveal_focus: detail_focus && ctrl.reveal_selection,
        focus_idx: ctrl.detail_sel_idx,
        scroll_y: ctrl.panes_scroll,
        hover_key: &ctrl.hover_detail,
        hover_delete_key: hover_delete_tile,
        highlight_hc_id: highlight_hc,
        frame: ctrl.anim_frame,
    };
    let plan = plan_tabs_tiles(tiles_inner, &tile_params);
    let panes_hint = scroll_indicator_spans(plan.has_above, plan.has_below, fc.f_panes);
    draw_panes_frame(buf, panes_hint);
    let delete_hits = draw_planned_tiles(buf, tiles_inner, &plan, &tile_params);
    let scroll_y = plan.scroll_y;

    hit_map.tiles = plan.tiles;
    hit_map.panes_snap_ys = plan.snap_ys;
    for dh in delete_hits {
        hit_map.delete_hits.push(DeleteHit {
            y: dh.y,
            x0: dh.x0,
            x1: dh.x1,
            target: DeleteTarget::Tile(dh.key),
        });
    }
    let draw_header = peek_area.height >= 2;
    let use_caps = draw_header && peek_area.height >= 4 && peek_area.width.saturating_sub(2) > 0;
    let chrome_rows = usize::from(draw_header) + if use_caps { 2 } else { 0 };
    let max_lines = (peek_area.height as usize).saturating_sub(chrome_rows).max(1);
    let mut peek_scroll = 0usize;
    let mut peek_hint = Vec::new();
    if let Some(iv) = inspected.as_ref().and_then(|ins| {
        build_inspector(
            ins,
            inspected_wid,
            ctrl,
            peek_area.width as usize,
            max_lines,
            now_ms,
            machine.is_some(),
            fallback_cwd,
        )
    }) {
        peek_scroll = iv.meta.peek_scroll;
        hit_map.peek_max_scroll = iv.meta.max_scroll;
        hit_map.peek_page_step = iv.meta.page_step;
        hit_map.peek_bottom_anchored = iv.meta.bottom_anchored;
        peek_hint = scroll_indicator_spans(iv.meta.has_above, iv.meta.has_below, fc.f_peek);
        draw_peek_frame(buf, peek_hint, peek_status);
        draw_inspector_block(buf, peek_area, iv);
    } else {
        draw_peek_frame(buf, peek_hint, peek_status);
    }
    (inspected_wid, scroll_y, peek_scroll)
}

/// Dim rendered backdrop behind floating modals while preserving `Color::Reset` Kitty transparency.
pub(crate) fn dim_buffer(buf: &mut Buffer, area: Rect) {
    let clipped = area.intersection(buf.area);
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            let cell = &mut buf[(x, y)];
            if cell.fg != Color::Reset {
                cell.set_fg(T::mix_rgb(T::BASE, cell.fg, 0.34));
            }
            if cell.bg != Color::Reset {
                cell.set_bg(T::mix_rgb(T::BASE, cell.bg, 0.38));
            }
        }
    }
}

fn render_prompt_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    pr: &PromptState,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    hit_map.buttons.clear();
    hit_map.delete_hits.clear();
    dim_buffer(buf, area);

    let (vi, vc) = host_visual(pr.machine.is_none(), false);
    let host_lbl = pr.machine.as_deref().unwrap_or("local");
    let (accent, icon, lbl, ok_lbl, ph, sub_hint) = match pr.kind {
        PromptKind::New => (
            T::GREEN,
            T::ICON_PLUS,
            "new session",
            "create",
            "blank = random name",
            "Leave blank for a random name",
        ),
        PromptKind::Rename => (
            T::MAUVE,
            T::ICON_EDIT,
            "rename session",
            "save",
            "session name",
            "Enter a new session name",
        ),
    };

    let ring = if pr.error.is_empty() { accent } else { T::RED };
    let mw = area
        .width
        .saturating_sub(6)
        .clamp(32, 56)
        .min(area.width.saturating_sub(2).max(16));
    let mh: u16 = 7.min(area.height);
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    let mut header = vec![
        T::span_styled(icon, Some(accent), None, true),
        T::span_styled(format!("{}{lbl}", T::icon_gap(icon)), Some(accent), None, true),
    ];
    if mw >= 36 {
        header.push(T::span_fg(" · ", T::SURFACE2));
        header.push(T::span_fg(format!("{vi}{}", T::icon_gap(vi)), vc));
        header.push(T::span_fg(T::truncate(host_lbl, 14), T::SUB1));
    }

    T::draw_glass_frame(buf, modal, ring, header, Vec::new(), None);

    let content_x = modal.x + 2;
    let content_w = modal.width.saturating_sub(4).max(4);
    let hint_y = modal.y + 1;
    let field_y = (modal.y + 3).min(modal.bottom().saturating_sub(2));
    let btn_y = modal.y + 5;

    if hint_y < field_y {
        if !pr.error.is_empty() {
            let err_max = (content_w as usize).saturating_sub(4).max(4);
            T::render_spans(
                buf,
                content_x,
                hint_y,
                content_w,
                vec![
                    T::span_fg(T::ICON_ERR, T::RED),
                    T::span_styled(
                        format!(
                            "{}{}",
                            T::icon_gap(T::ICON_ERR),
                            T::truncate(&pr.error, err_max)
                        ),
                        Some(T::RED),
                        None,
                        true,
                    ),
                ],
                None,
            );
        } else {
            T::render_spans(
                buf,
                content_x,
                hint_y,
                content_w,
                vec![T::span_fg(T::truncate(sub_hint, content_w as usize), T::OV1)],
                None,
            );
        }
    }

    // Input field uses the same T::TILE_BG card surface as Hub rows/tiles.
    let tb = (content_w as usize).saturating_sub(2).max(1);
    let (before, after) = ctrl.split_prompt_at_cursor();
    let full = format!("{before}{after}");

    let mut field = vec![T::span_styled(" ", None, Some(T::TILE_BG), false)];
    let mut cur_off = 0usize;
    if full.is_empty() {
        field.push(T::span_styled(
            T::truncate(ph, tb),
            Some(T::OV0),
            Some(T::TILE_BG),
            false,
        ));
    } else {
        let scroll = T::display_width(before).saturating_sub(tb.saturating_sub(1).max(1));
        let before_chars = before.chars().count();
        let mut vis = String::new();
        let mut acc = 0usize;
        let mut vis_w = 0usize;
        for (idx, ch) in full.chars().enumerate() {
            let cw = T::char_width(ch);
            if acc + cw <= scroll {
                acc += cw;
                continue;
            }
            if vis_w + cw > tb {
                break;
            }
            if idx < before_chars {
                cur_off += cw;
            }
            vis.push(ch);
            vis_w += cw;
        }
        field.push(T::span_styled(vis, Some(T::TEXT), Some(T::TILE_BG), true));
    }
    T::render_spans(
        buf,
        content_x,
        field_y,
        content_w,
        field,
        Some(T::TILE_BG),
    );

    if btn_y + 1 < modal.bottom() {
        let b_ok = ActionBtn {
            key: "↵",
            icon: T::ICON_CHECK,
            label: ok_lbl,
            color: accent,
            primary: true,
        };
        let b_no = ActionBtn {
            key: "esc",
            icon: T::ICON_CLOSE,
            label: "cancel",
            color: T::OV1,
            primary: false,
        };
        let compact_btns = mw < 42;
        let ok_s = T::button_spans(b_ok, ctrl.hover_btn == "↵", compact_btns);
        let no_s = T::button_spans(b_no, ctrl.hover_btn == "esc", compact_btns);
        let ok_w = T::spans_width(&ok_s);
        let no_w = T::spans_width(&no_s);
        let pad = (content_w as usize).saturating_sub(ok_w + 1 + no_w);
        let ok_x = content_x + pad as u16;
        let mut line = Vec::new();
        if pad > 0 {
            line.push(Span::raw(" ".repeat(pad)));
        }
        line.extend(ok_s);
        line.push(Span::raw(" "));
        line.extend(no_s);
        hit_map.buttons.push((btn_y, ok_x, ok_x + ok_w as u16, "↵"));
        hit_map.buttons.push((
            btn_y,
            ok_x + ok_w as u16 + 1,
            ok_x + ok_w as u16 + 1 + no_w as u16,
            "esc",
        ));
        T::render_spans(buf, content_x, btn_y, content_w, line, None);
    }

    let cx = (content_x + 1 + cur_off as u16).min(content_x + content_w.saturating_sub(1));
    Some((cx, field_y))
}

fn render_confirm_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    cf: &ConfirmState,
    hit_map: &mut HitMap,
) {
    hit_map.buttons.clear();
    hit_map.delete_hits.clear();
    dim_buffer(buf, area);

    let mw = area
        .width
        .saturating_sub(6)
        .clamp(30, 50)
        .min(area.width.saturating_sub(2).max(16));
    let mh: u16 = 6.min(area.height);
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    let header = vec![
        T::span_styled(T::ICON_WARN, Some(T::RED), None, true),
        T::span_styled(
            format!("{}delete", T::icon_gap(T::ICON_WARN)),
            Some(T::RED),
            None,
            true,
        ),
    ];
    T::draw_glass_frame(buf, modal, T::RED, header, Vec::new(), None);

    let content_x = modal.x + 2;
    let content_w = modal.width.saturating_sub(4).max(4);
    let cw = content_w as usize;

    let target_y = (modal.y + 2).min(modal.bottom().saturating_sub(2));
    if target_y > modal.y && target_y < modal.bottom().saturating_sub(1) {
        let target = T::truncate(&cf.target_name, cw);
        T::render_spans(
            buf,
            content_x,
            target_y,
            content_w,
            vec![T::span_styled(target, Some(T::TEXT), None, true)],
            None,
        );
    }

    let btn_y = modal.y + 4;
    if btn_y + 1 < modal.bottom() {
        let b_y = ActionBtn {
            key: "y",
            icon: T::ICON_TRASH,
            label: "confirm",
            color: T::RED,
            primary: true,
        };
        let b_n = ActionBtn {
            key: "n",
            icon: T::ICON_CLOSE,
            label: "cancel",
            color: T::OV1,
            primary: false,
        };
        let compact = mw < 38;
        let ys = T::button_spans(b_y, ctrl.hover_btn == "y", compact);
        let ns = T::button_spans(b_n, ctrl.hover_btn == "n", compact);
        let yw = T::spans_width(&ys);
        let nw = T::spans_width(&ns);
        let pad = cw.saturating_sub(yw + 1 + nw);
        let yx = content_x + pad as u16;
        let mut line = Vec::new();
        if pad > 0 {
            line.push(Span::raw(" ".repeat(pad)));
        }
        line.extend(ys);
        line.push(Span::raw(" "));
        line.extend(ns);
        hit_map.buttons.push((btn_y, yx, yx + yw as u16, "y"));
        hit_map.buttons.push((
            btn_y,
            yx + yw as u16 + 1,
            yx + yw as u16 + 1 + nw as u16,
            "n",
        ));
        T::render_spans(buf, content_x, btn_y, content_w, line, None);
    }
}

/// Floating top-right slide-in toast clipped cleanly inside the Peek glass box.
fn render_toast(
    buf: &mut Buffer,
    peek_inner: Rect,
    ctrl: &HubController,
    now: Instant,
    hit_map: &mut HitMap,
) {
    let (raw_text, is_error, slide_p) = if let Some(t) = ctrl.toast.as_ref() {
        (t.text.as_str(), t.is_error, t.slide_progress(now))
    } else if !ctrl.snapshot.error.is_empty() {
        (ctrl.snapshot.error.as_str(), true, 1.0)
    } else {
        return;
    };
    let joined = collapse_ws(raw_text);
    let clean = T::ensure_pua_spacing(&joined);
    let y = peek_inner.y;
    if clean.is_empty()
        || peek_inner.width < 10
        || peek_inner.height == 0
        || y >= buf.area.bottom().saturating_sub(1)
    {
        return;
    }

    let is_pending = !is_error && clean.ends_with('…');
    let st = if is_error {
        "error"
    } else if is_pending {
        "working"
    } else {
        "done"
    };
    let accent = T::state_color(st);
    let cap_bg = T::blend(accent, 0.36);
    let bg = T::blend(accent, 0.20);
    let (glyph, gcol) = T::state_glyph(st, ctrl.anim_frame);
    let pad = if glyph.ends_with(' ') { "" } else { " " };
    let chrome_w = 1 + T::display_width(&format!("{glyph}{pad}")) + 1 + 1;
    let max_txt = (peek_inner.width as usize)
        .saturating_sub(chrome_w + 1)
        .min(46);
    if max_txt == 0 {
        return;
    }
    let txt = T::truncate(&clean, max_txt);
    let segs = vec![
        T::pill_left(cap_bg),
        T::span_styled(
            format!("{glyph}{pad}"),
            Some(gcol),
            Some(cap_bg),
            st != "working",
        ),
        T::span_styled(format!(" {txt}"), Some(T::TEXT), Some(bg), true),
        T::pill_right(bg),
    ];
    let toast_w = T::spans_width(&segs) as u16;
    let right_limit = peek_inner.right();
    let settled_x = right_limit
        .saturating_sub(toast_w + 1)
        .max(peek_inner.x);
    let ease = 1.0 - (1.0 - slide_p).powi(3);
    let slide_cols = ((1.0 - ease) * 8.0).round() as u16;
    let draw_x = settled_x.saturating_add(slide_cols);
    if draw_x >= right_limit {
        return;
    }
    let vis_w = (right_limit - draw_x).min(toast_w);
    let clear_x = draw_x.saturating_sub(1).max(peek_inner.x);
    T::clear_rect(buf, Rect::new(clear_x, y, right_limit - clear_x, 1));
    T::render_spans(buf, draw_x, y, vis_w, segs, None);
    hit_map.toast_rect = Some(Rect::new(draw_x, y, vis_w, 1));
}

fn render_action_bar(
    buf: &mut Buffer,
    ctrl: &HubController,
    cur: Option<&LeftRow>,
    cols: u16,
    bar_y: u16,
    hit_map: &mut HitMap,
) {
    let actions = actions_for(cur, ctrl.focus_col, &ctrl.snapshot);
    let total_w = cols as usize;
    let full_need: usize = actions
        .iter()
        .map(|&b| T::spans_width(&T::button_spans(b, false, false)))
        .sum::<usize>()
        + actions.len().saturating_sub(1);
    let compact = 1 + full_need + 1 > total_w;
    let left_limit = total_w.saturating_sub(1);

    let mut segs = vec![Span::raw(" ")];
    let mut x = 1u16;
    for (i, btn) in actions.into_iter().enumerate() {
        let bs = T::button_spans(btn, ctrl.hover_btn == btn.key, compact);
        let bw = T::spans_width(&bs);
        if T::spans_width(&segs) + usize::from(i > 0) + bw > left_limit {
            break;
        }
        if i > 0 {
            segs.push(Span::raw(" "));
            x += 1;
        }
        hit_map.buttons.push((bar_y, x, x + bw as u16, btn.key));
        segs.extend(bs);
        x += bw as u16;
    }

    let gap = total_w.saturating_sub(T::spans_width(&segs));
    if gap > 0 {
        segs.push(Span::raw(" ".repeat(gap)));
    }
    T::render_spans(buf, 0, bar_y, cols, segs, None);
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
    FrameLayout {
        hit_map: HitMap::default(),
        sessions_scroll: 0,
        inbox_scroll: 0,
        panes_scroll: 0,
        peek_scroll: 0,
        cursor_xy: None,
        inspected_window_id: None,
    }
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
    let mut hit_map = HitMap::default();

    let owned_machines;
    let machines: &[MachineItem] = if ctrl.machines.is_empty() {
        owned_machines = build_machine_items(&ctrl.snapshot);
        &owned_machines
    } else {
        &ctrl.machines
    };
    let has_host_bar = machines.len() > 1 && term_rows >= 7;
    let host_bar_h: u16 = if has_host_bar {
        if term_rows >= 10 { 2 } else { 1 }
    } else {
        0
    };
    let box_y0: u16 = host_bar_h;
    let bar_y = term_rows.saturating_sub(1);
    let box_h = bar_y.saturating_sub(box_y0).max(3);
    let body_y0 = box_y0 + 1;
    let body_h = box_h.saturating_sub(2).max(1);
    let primary_osc = primary_inbox_entries(&ctrl.snapshot.entries);
    let counts = counts_from_primary(&primary_osc);

    // Independent rounded glass boxes (stacked Sessions/Inbox on left + Panes + Peek) with a 1-col gap.
    let gap: u16 = if cols >= 64 { 1 } else { 0 };
    let avail = (cols as usize).saturating_sub(6 + 2 * gap as usize).max(3);
    let left_w = ((avail * 20) / 100).clamp(1, 28) as u16;
    let panes_w = ((avail * 36) / 100).clamp(1, 54) as u16;
    let peek_w = (avail as u16).saturating_sub(left_w + panes_w).max(1);

    let left_box = Rect::new(0, box_y0, left_w + 2, box_h);
    let panes_box = Rect::new(left_box.right() + gap, box_y0, panes_w + 2, box_h);
    let peek_box = Rect::new(panes_box.right() + gap, box_y0, peek_w + 2, box_h);

    let left_x0 = left_box.x + 1;
    let panes_x0 = panes_box.x + 1;
    let peek_x0 = peek_box.x + 1;
    let peek_inner = Rect::new(peek_x0, body_y0, peek_w, body_h);

    hit_map.left_x0 = left_x0;
    hit_map.left_x1 = left_x0 + left_w;
    hit_map.panes_x0 = panes_x0;
    hit_map.panes_x1 = panes_x0 + panes_w;
    hit_map.peek_x0 = peek_x0;
    hit_map.peek_x1 = peek_x0 + peek_w;
    hit_map.body_y0 = body_y0;
    hit_map.body_y1 = body_y0 + body_h;

    let fc = frame_colors(ctrl.focus_col, ctrl.focused_pane, ctrl.mode == Mode::Normal);

    if has_host_bar {
        render_host_bar(buf, 0, host_bar_h, cols, machines, counts, ctrl, &mut hit_map);
    }

    let peek_status = if has_host_bar {
        Vec::new()
    } else {
        global_status_spans(counts.0, counts.1, counts.2, counts.3, ctrl.anim_frame, None)
    };

    let (s_scr, i_scr) = render_left_pane(
        buf,
        left_box,
        fc,
        ctrl,
        &primary_osc,
        now_ms,
        &mut hit_map,
    );
    let cur = ctrl.current_row();
    let (inspected_window_id, panes_scroll, peek_scroll) = render_right_details(
        buf,
        panes_box,
        Rect::new(panes_x0, body_y0, panes_w, body_h),
        peek_box,
        peek_inner,
        peek_status,
        fc,
        cur,
        ctrl,
        &primary_osc,
        now_ms,
        &mut hit_map,
    );

    render_action_bar(buf, ctrl, cur, cols, bar_y, &mut hit_map);

    let cursor_xy = if ctrl.mode == Mode::Prompt
        && let Some(pr) = ctrl.prompt.as_ref()
    {
        render_prompt_modal(buf, area, ctrl, pr, &mut hit_map)
    } else if ctrl.mode == Mode::ConfirmRm
        && let Some(cf) = ctrl.confirm.as_ref()
    {
        render_confirm_modal(buf, area, ctrl, cf, &mut hit_map);
        None
    } else {
        render_toast(buf, peek_inner, ctrl, now, &mut hit_map);
        None
    };

    FrameLayout {
        hit_map,
        sessions_scroll: s_scr,
        inbox_scroll: i_scr,
        panes_scroll,
        peek_scroll,
        cursor_xy,
        inspected_window_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{SnapshotMessage, TabInfo};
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
            for x in layout.hit_map.left_x1 + 1..area.width - 1 {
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
            layout.hit_map.left_x0,
            1,
            layout.hit_map.left_x1 - layout.hit_map.left_x0,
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
        assert_eq!(ctrl.hit_map.body_y0, 1);
        let left_w = ctrl.hit_map.left_x1 - ctrl.hit_map.left_x0;
        let panes_w = ctrl.hit_map.panes_x1 - ctrl.hit_map.panes_x0;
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
            layout.hit_map.panes_x0,
            layout.hit_map.body_y0,
            area.width.saturating_sub(layout.hit_map.panes_x0 + 1),
            layout.hit_map.body_y1 - layout.hit_map.body_y0,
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
            .map(|x| buf_live[(x, layout.hit_map.body_y1)].symbol())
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
        assert_eq!(buf_live[(layout.hit_map.panes_x0 - 1, 0)].fg, T::BORDER);

        // Selected session row with error+blocked syncs highlight background to highest_status (RED) and pulses.
        let left_mid_y = layout.hit_map.body_y0 + 1;
        let left_cell = &buf_live[(layout.hit_map.left_x0 + 2, left_mid_y)];
        assert_eq!(left_cell.bg, T::surface_bg("error", 0, true, true, false));
        assert_eq!(
            buf_live[(layout.hit_map.left_x0 + 1, layout.hit_map.body_y0)].symbol(),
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
            buf_pulse[(layout.hit_map.left_x0 + 2, left_mid_y)].bg,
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
        assert!(n_text.contains("git status"), "narrow 3-col layout missing preview:\n{n_text}");

        // Detached pane (`window_id: None`) renders VG_DETACHED `t1` header and detached peek hint.
        ctrl.snapshot
            .session_panes
            .get_mut("dev")
            .unwrap()[0]
            .window_id = None;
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
            assert_eq!(has_animated_entries(&snap), want, "animation gating for {st}");
        }

        // Focused working pane renders a single CYAN VG_GUTTER_BAR and neutral TILE_BG Peek card
        // with capsule progress bar, curved sub-agent tree connectors, and radial progress donuts.
        let mut ctrl = HubController::new("sessions");
        assert_eq!(ctrl.anim_frame, 0);
        ctrl.advance_anim();
        assert_eq!(ctrl.anim_frame, 1, "30 FPS Hub advances 1 frame per 33ms tick");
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
        let cy = tile.rect.y + if tile.rect.height >= 3 { (tile.rect.height - 1) / 2 } else { 0 };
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
            tile_row.contains(T::donut_char(75)),
            "pane tile should display 75% radial donut: {tile_row:?}"
        );

        let right_area = Rect::new(
            layout.hit_map.panes_x1,
            layout.hit_map.body_y0,
            area.width - layout.hit_map.panes_x1,
            layout.hit_map.body_y1 - layout.hit_map.body_y0,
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
        assert!(
            peek_txt.contains(T::donut_char(50)),
            "Peek working sub-agent should render 50% radial donut:\n{peek_txt}"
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
                (layout.hit_map.panes_x1..area.width.saturating_sub(6)).find_map(|x| {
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
        let left_right_x = layout.hit_map.left_x1;
        let inbox_top_y = layout
            .hit_map
            .left_div_y
            .expect("expected stacked inbox box");

        // Two stacked rounded glass boxes on Left: sessions bottom at inbox_top_y - 1, inbox top at inbox_top_y.
        assert_eq!(buf_sess[(0, inbox_top_y - 1)].symbol(), T::VG_FRAME_BL.to_string());
        assert_eq!(
            buf_sess[(left_right_x, inbox_top_y - 1)].symbol(),
            T::VG_FRAME_BR.to_string()
        );
        assert_eq!(buf_sess[(0, inbox_top_y)].symbol(), T::VG_FRAME_TL.to_string());
        assert_eq!(
            buf_sess[(left_right_x, inbox_top_y)].symbol(),
            T::VG_FRAME_TR.to_string()
        );

        // Focus in Sessions -> sessions_box CYAN, inbox_box BORDER.
        assert_eq!(buf_sess[(0, 0)].fg, T::CYAN);
        assert_eq!(buf_sess[(0, inbox_top_y)].fg, T::BORDER);

        // Both Sessions and Inbox share uniform TILE_BG, exclusive CYAN selection rail, and visible shortcut digits.
        let card_x0 = layout.hit_map.left_x0 + 1;
        let sess1_mid_y = layout.hit_map.body_y0 + 1;
        assert_eq!(buf_sess[(card_x0, sess1_mid_y)].symbol(), T::VG_GUTTER_BAR.to_string());
        assert_eq!(buf_sess[(card_x0, sess1_mid_y)].fg, T::CYAN);
        assert_eq!(buf_sess[(card_x0 + 1, sess1_mid_y)].symbol(), "1");
        assert_eq!(buf_sess[(card_x0 + 1, sess1_mid_y)].fg, T::CYAN);
        assert_eq!(buf_sess[(card_x0 + 3, sess1_mid_y)].symbol(), T::VG_ATTACHED.to_string());
        assert_eq!(buf_sess[(card_x0 + 3, sess1_mid_y)].fg, T::GREEN);

        let sess2_mid_y = layout.hit_map.body_y0 + 4;
        assert_eq!(buf_sess[(card_x0, sess2_mid_y)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, sess2_mid_y)].symbol(), "2");
        assert_eq!(buf_sess[(card_x0 + 1, sess2_mid_y)].bg, T::TILE_BG);
        assert_eq!(buf_sess[(card_x0 + 1, sess2_mid_y)].fg, T::blend(T::MAUVE, 0.72));
        assert_eq!(buf_sess[(card_x0 + 3, sess2_mid_y)].symbol(), T::VG_DETACHED.to_string());
        assert_eq!(buf_sess[(card_x0 + 3, sess2_mid_y)].fg, T::OV1);

        let inbox1_top = inbox_top_y + 1;
        let inbox1_mid = inbox1_top + 1;
        let inbox1_bot = inbox1_top + 2;
        assert_eq!(buf_sess[(card_x0, inbox1_top)].symbol(), T::VG_CAP_TL.to_string());
        assert_eq!(buf_sess[(card_x0, inbox1_bot)].symbol(), T::VG_CAP_BL.to_string());
        // Unselected blocked Inbox card has NO col-0 rail (rail marks selection only) + muted MAUVE digit '1'.
        assert_eq!(buf_sess[(card_x0, inbox1_mid)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, inbox1_mid)].symbol(), "1");
        assert_eq!(buf_sess[(card_x0 + 1, inbox1_mid)].fg, T::blend(T::MAUVE, 0.44));
        let row1_bars = (card_x0..left_right_x)
            .filter(|&x| buf_sess[(x, inbox1_mid)].symbol() == T::VG_GUTTER_BAR.to_string())
            .count();
        assert_eq!(row1_bars, 0);

        let inbox2_top = inbox1_top + 3;
        let inbox2_mid = inbox2_top + 1;
        let inbox2_bot = inbox2_top + 2;
        assert_eq!(buf_sess[(card_x0, inbox2_top)].symbol(), T::VG_CAP_TL.to_string());
        assert_eq!(buf_sess[(card_x0, inbox2_bot)].symbol(), T::VG_CAP_BL.to_string());
        // Calm unselected done Inbox card shares TILE_BG with unboxed MAUVE digit '2' and no rail.
        assert_eq!(buf_sess[(card_x0, inbox2_mid)].symbol(), " ");
        assert_eq!(buf_sess[(card_x0 + 1, inbox2_mid)].symbol(), "2");
        assert_eq!(buf_sess[(card_x0 + 1, inbox2_mid)].bg, T::TILE_BG);
        assert_eq!(buf_sess[(card_x0 + 1, inbox2_mid)].fg, T::blend(T::MAUVE, 0.44));

        // Switch focus to Inbox -> sessions_box dims to BORDER, inbox_box glows CYAN, selected blocked card gets CYAN rail + CYAN digit.
        assert!(ctrl.focus_section(HUB_VIEW_INBOX));
        let mut buf_inbox = Buffer::empty(area);
        let _ = render_frame_at(&mut buf_inbox, area, &ctrl, now_ms, Instant::now());
        assert_eq!(buf_inbox[(0, 0)].fg, T::BORDER);
        assert_eq!(buf_inbox[(0, inbox_top_y)].fg, T::CYAN);
        assert_eq!(buf_inbox[(card_x0, sess1_mid_y)].symbol(), " ");
        assert_eq!(buf_inbox[(card_x0 + 1, sess2_mid_y)].fg, T::blend(T::MAUVE, 0.44));
        assert_eq!(buf_inbox[(card_x0, inbox1_mid)].symbol(), T::VG_GUTTER_BAR.to_string());
        assert_eq!(buf_inbox[(card_x0, inbox1_mid)].fg, T::CYAN);
        assert_eq!(buf_inbox[(card_x0 + 1, inbox1_mid)].symbol(), "1");
        assert_eq!(buf_inbox[(card_x0 + 1, inbox1_mid)].fg, T::CYAN);
        let sel_row_bars = (card_x0..left_right_x)
            .filter(|&x| buf_inbox[(x, inbox1_mid)].symbol() == T::VG_GUTTER_BAR.to_string())
            .count();
        assert_eq!(sel_row_bars, 1);
        assert_eq!(buf_inbox[(card_x0 + 1, inbox2_mid)].fg, T::blend(T::MAUVE, 0.72));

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
            l1.hit_map.panes_x1,
            l1.hit_map.body_y0,
            area.width - l1.hit_map.panes_x1,
            l1.hit_map.body_y1 - l1.hit_map.body_y0,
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
            l2.hit_map.panes_x1,
            l2.hit_map.body_y0,
            area.width - l2.hit_map.panes_x1,
            l2.hit_map.body_y1 - l2.hit_map.body_y0,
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
            l3.hit_map.panes_x1,
            l3.hit_map.body_y0,
            area.width - l3.hit_map.panes_x1,
            l3.hit_map.body_y1 - l3.hit_map.body_y0,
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
            Some((T::program_icon("btop"), "btop")),
            "/srv/repo",
            true,
        )
        .into_iter()
        .map(|s| s.content.into_owned())
        .collect();
        assert!(hdr_narrow.contains("t1"), "narrow header lost hc_id: {hdr_narrow:?}");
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
        let peek_x0 = l_plain.hit_map.panes_x1 + 3; // panes right border + 1-col gap + peek left border
        let hdr_plain = buf_text(
            &buf_plain,
            Rect::new(peek_x0, l_plain.hit_map.body_y0, area.width - 1 - peek_x0, 1),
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
        assert_eq!(buf[(0, 0)].fg, T::BORDER, "empty top Inbox must stay unfocused");
        assert_eq!(buf[(0, div1)].fg, T::CYAN, "bottom Sessions must carry CYAN focus");
        let top_txt = buf_text(&buf, Rect::new(0, 0, l1.hit_map.left_x1, div1));
        assert!(top_txt.contains("all clear"), "expected all clear in compact top box: {top_txt:?}");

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
        let bot_txt = buf_text(&buf_empty, Rect::new(0, div2, l2.hit_map.left_x1, 5));
        assert!(bot_txt.contains("new session"), "expected new session hint in focused bottom box: {bot_txt:?}");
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
        let top_hdr: String = (0..l1.hit_map.left_x1)
            .map(|x| buf_inbox_top[(x, 0)].symbol())
            .collect();
        let bot_hdr: String = (0..l1.hit_map.left_x1)
            .map(|x| buf_inbox_top[(x, div1)].symbol())
            .collect();
        assert!(top_hdr.contains(T::ICON_INBOX.trim()), "expected Inbox icon on top: {top_hdr:?}");
        assert!(bot_hdr.contains(T::ICON_SESSIONS.trim()), "expected Sessions icon on bottom: {bot_hdr:?}");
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
        let top_hdr3: String = (0..l3.hit_map.left_x1)
            .map(|x| buf_sess_top[(x, 0)].symbol())
            .collect();
        let bot_hdr3: String = (0..l3.hit_map.left_x1)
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
        let bot_row: String = (0..ctrl.hit_map.left_x1)
            .map(|x| buf0[(x, div_y)].symbol())
            .collect();
        assert!(top_row.contains('↓'), "expected ↓ indicator on top boxes: {top_row:?}");
        assert!(bot_row.contains('↓'), "expected ↓ indicator on bottom box: {bot_row:?}");

        // Pressing '9' jumps straight to hidden item #9 (`s09`) and scrolls it into view!
        assert!(ctrl.handle_char('9'));
        assert_eq!(ctrl.selected_key, "session:s09");
        let buf_9 = render(&mut ctrl);
        let top_txt = buf_text(&buf_9, Rect::new(0, 0, ctrl.hit_map.left_x1, div_y));
        assert!(top_txt.contains("s09") && !top_txt.contains("s01"));

        // 2. Scroll Sessions to item 12 -> shown items are s09..=s12; s09 keeps item digit '9'
        //    while items 10..=12 show blank gutter, and pressing '1' jumps back to s01!
        for _ in 0..3 {
            assert!(ctrl.handle_char('j'));
        }
        assert_eq!(ctrl.selected_key, "session:s12");
        let buf_s = render(&mut ctrl);
        assert_eq!(ctrl.sessions_scroll, 8);
        let card_x0 = ctrl.hit_map.left_x0 + 1;
        let first_mid_y = ctrl.hit_map.body_y0 + 1;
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
        let panes_cx = ctrl.hit_map.panes_x0 + 2;
        let panes_cy = ctrl.hit_map.body_y0 + 2;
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
        assert_eq!(vis_tiles[0], (1, Some(2)), "scrolled first visible tile keeps item digit 2");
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

        let left_cx = ctrl.hit_map.left_x0 + 2;
        let sess_cy = ctrl.hit_map.body_y0 + 1;
        let inbox_cy = ctrl.hit_map.left_div_y.unwrap() + 1;
        let panes_cx = ctrl.hit_map.panes_x0 + 2;
        let panes_cy = ctrl.hit_map.body_y0 + 1;
        let peek_cx = ctrl.hit_map.peek_x0 + 2;
        let peek_cy = ctrl.hit_map.body_y0 + 2;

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
        let peek_frame_x = ctrl.hit_map.peek_x0 - 1;
        assert_eq!(buf_peek_focus[(peek_frame_x, 0)].fg, T::CYAN);
        assert_eq!(buf_peek_focus[(ctrl.hit_map.panes_x0 - 1, 0)].fg, T::BORDER);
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
            ctrl.hit_map.peek_x1 - peek_frame_x + 1,
            area.height - 1,
        );
        let txt_bot = buf_text(&buf_bot, peek_rect);
        assert!(txt_bot.contains("log-line-59"), "expected latest line at bottom:\n{txt_bot}");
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
        assert!(mid_border.contains("↑↓"), "expected ↑↓ mid-scroll: {mid_border:?}");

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
                ctrl.hit_map.left_x0,
                ctrl.hit_map.body_y0,
                ctrl.hit_map.left_x1 - ctrl.hit_map.left_x0,
                3,
            ),
        );
        assert!(
            first_card_txt.contains('3') && first_card_txt.contains("s03"),
            "expected scrolled top card to show item-bound digit 3 + s03: {first_card_txt:?}"
        );
    }
}
