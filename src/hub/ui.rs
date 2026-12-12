use crate::hub::model::{
    CLOSE_SLOT, CLOSE_SLOT_BLANK, ConfirmState, DELETE_MIN_W, DELETE_RESERVE_W, DeleteHit,
    DeleteTarget, FocusCol, FrameColors, HUB_MIN_ROWS, HitMap, LeftRow, MACHINE_LOCAL, MachineItem,
    Mode, PromptKind, PromptState, RAIL_MIN_COLS, SPLIT_MIN_COLS, actions_for, build_machine_items,
    counts_from_primary, find_session_entry, frame_colors, highest_status, host_visual,
    primary_inbox_entries, sub_agents_for, tabs_and_panes_for_row,
};
use crate::hub::state::HubController;
use crate::hub::tiles::{TileRenderParams, ordered_tile_hc_ids, render_tabs_tiles};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_TREE, StatusEntry, StatusSnapshot, collapse_ws, now_epoch_ms,
};
use crate::session::split_session_display;
use crate::theme::{self as T, ActionBtn};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::time::{Duration, Instant};

pub struct FrameLayout {
    pub hit_map: HitMap,
    pub rail_scroll: usize,
    pub tree_scroll: usize,
    pub agent_scroll: usize,
    pub cursor_xy: Option<(u16, u16)>,
}

fn is_elapsed_state(state: &str) -> bool {
    matches!(state, "working" | "blocked" | "error" | "done")
}

fn is_unseen_attention(entry: &StatusEntry) -> bool {
    entry.unseen && matches!(entry.state.as_str(), "done" | "blocked" | "error")
}

fn attention_color(state: &str, frame: usize) -> Color {
    if state == "blocked" {
        T::pulse_yellow(frame)
    } else {
        T::state_color(state)
    }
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
) -> Vec<Span<'static>> {
    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    if errors > 0 {
        items.push(vec![
            T::span_fg(T::ICON_ERR, T::RED),
            T::span_fg(format!(" {errors}"), T::SUB1),
        ]);
    }
    if blocked > 0 {
        items.push(vec![
            T::span_fg(T::ICON_WARN, T::YELLOW),
            T::span_fg(format!(" {blocked}"), T::SUB1),
        ]);
    }
    if working > 0 {
        items.push(vec![
            T::span_fg(T::spinner_glyph(frame), T::CYAN),
            T::span_fg(working.to_string(), T::SUB1),
        ]);
    }
    if done > 0 {
        items.push(vec![
            T::span_fg(T::ICON_CHECK, T::GREEN),
            T::span_fg(format!(" {done}"), T::SUB1),
        ]);
    }
    let mut out = Vec::new();
    if items.is_empty() {
        out.push(T::span_fg(T::ICON_CHECK, T::GREEN));
    } else {
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                out.push(Span::raw("  "));
            }
            out.extend(item);
        }
    }
    out
}

fn machine_badge_spans(m: &MachineItem, max_lbl: usize) -> Vec<Span<'static>> {
    let offline = !matches!(m.state.as_str(), "connected" | "connecting");
    let (m_icon, m_col) = host_visual(m.key == MACHINE_LOCAL, offline);
    vec![
        T::span_fg(m_icon, m_col),
        T::span_styled(
            format!(
                "{}{} ",
                T::icon_gap(m_icon),
                T::truncate(&m.label, max_lbl.max(1))
            ),
            Some(if offline { T::OV1 } else { T::SUB1 }),
            None,
            !offline,
        ),
    ]
}

fn icon_rule_spans(
    width: usize,
    icon: &'static str,
    icon_col: Color,
    icon_bold: bool,
    rule_col: Color,
    extra: Vec<Span<'static>>,
) -> Vec<Span<'static>> {
    let iw = T::display_width(icon);
    if width < 3 + iw {
        return vec![T::span_fg("─".repeat(width), rule_col)];
    }
    let mut segs = vec![
        T::span_fg("─ ", rule_col),
        T::span_styled(icon, Some(icon_col), None, icon_bold),
        Span::raw(" "),
    ];
    segs.extend(extra);
    let fill = width.saturating_sub(T::spans_width(&segs));
    segs.push(T::span_fg("─".repeat(fill), rule_col));
    segs
}

fn status_rule_spans(
    width: usize,
    status: Vec<Span<'static>>,
    rule_col: Color,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut tail = vec![Span::raw(" ")];
    tail.extend(status);
    tail.push(T::span_fg(" ─", rule_col));
    let tw = T::spans_width(&tail);
    if tw <= width {
        let mut out = vec![T::span_fg("─".repeat(width - tw), rule_col)];
        out.extend(tail);
        out
    } else {
        tail
    }
}

#[allow(clippy::too_many_arguments)]
fn render_top_border(
    buf: &mut Buffer,
    cols: u16,
    focused_pane: &str,
    counts: (usize, usize, usize, usize),
    frame: usize,
    rail_w: u16,
    left_w: u16,
    right_w: u16,
    fc: FrameColors,
    machine_badge: Option<&MachineItem>,
) {
    let in_tree = focused_pane == HUB_VIEW_TREE;
    let mach_col = if fc.f_rail { T::CYAN } else { T::SUB1 };
    let sess_col = if fc.f_mid && in_tree {
        T::CYAN
    } else if in_tree {
        T::TEXT
    } else {
        T::SURFACE2
    };
    let status = global_status_spans(counts.0, counts.1, counts.2, counts.3, frame);

    let mut line = Vec::new();
    if rail_w > 0 && right_w > 0 {
        line.push(T::span_fg("╭", fc.outer_l));
        line.extend(icon_rule_spans(
            rail_w as usize,
            T::ICON_REMOTE,
            mach_col,
            fc.f_rail,
            fc.h_rail,
            Vec::new(),
        ));
        line.push(T::span_fg("┬", fc.sep_r));
        line.extend(icon_rule_spans(
            left_w as usize,
            T::ICON_SESSIONS,
            sess_col,
            in_tree,
            fc.h_mid,
            Vec::new(),
        ));
        line.push(T::span_fg("┬", fc.sep_v));
        line.extend(status_rule_spans(right_w as usize, status, fc.h_right));
        line.push(T::span_fg("╮", fc.outer_r));
    } else if right_w > 0 {
        let extra = if let Some(mb) = machine_badge
            && left_w >= 14
        {
            machine_badge_spans(mb, (left_w as usize).saturating_sub(10).max(3))
        } else {
            Vec::new()
        };
        line.push(T::span_fg("╭", fc.outer_l));
        line.extend(icon_rule_spans(
            left_w as usize,
            T::ICON_SESSIONS,
            sess_col,
            in_tree,
            fc.h_mid,
            extra,
        ));
        line.push(T::span_fg("┬", fc.sep_v));
        line.extend(status_rule_spans(right_w as usize, status, fc.h_right));
        line.push(T::span_fg("╮", fc.outer_r));
    } else {
        let inner = cols.saturating_sub(2) as usize;
        line.push(T::span_fg("╭", fc.outer_l));
        let mut left = vec![T::span_fg("─ ", fc.h_mid)];
        let iw = T::display_width(T::ICON_SESSIONS);
        if inner >= 3 + iw {
            left.push(T::span_styled(
                T::ICON_SESSIONS,
                Some(sess_col),
                None,
                in_tree,
            ));
            left.push(Span::raw(" "));
        }
        if let Some(mb) = machine_badge
            && inner >= 18
        {
            left.extend(machine_badge_spans(mb, 10));
        }
        let mut right = vec![Span::raw(" ")];
        right.extend(status);
        right.push(T::span_fg(" ─", fc.h_mid));
        let fill = inner.saturating_sub(T::spans_width(&left) + T::spans_width(&right));
        line.extend(left);
        line.push(T::span_fg("─".repeat(fill), fc.h_mid));
        line.extend(right);
        line.push(T::span_fg("╮", fc.outer_r));
    }
    T::render_spans(buf, 0, 0, cols, line, None, None);
}

fn render_bottom_border(buf: &mut Buffer, y: u16, cols: u16) {
    let inner = cols.saturating_sub(2) as usize;
    T::render_spans(
        buf,
        0,
        y,
        cols,
        vec![T::span_fg(format!("╰{}╯", "─".repeat(inner)), T::BORDER)],
        None,
        None,
    );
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

fn card_layout(cap: usize, allow_half: bool) -> (usize, usize) {
    if allow_half && cap >= 3 {
        (3, cap / 3)
    } else {
        (1, cap.max(1))
    }
}

fn summary_icon_span(
    status: &str,
    bg: Color,
    frame: usize,
    seam: Option<Color>,
) -> Option<Span<'static>> {
    match status {
        "error" => Some(T::span_full(
            format!(" {}", T::ICON_BELL),
            Some(T::RED),
            Some(bg),
            true,
            seam,
        )),
        "blocked" => Some(T::span_full(
            format!(" {}", T::ICON_BELL),
            Some(T::pulse_yellow(frame)),
            Some(bg),
            true,
            seam,
        )),
        "working" => Some(T::span_full(
            format!(" {}", T::spinner_glyph(frame)),
            Some(T::CYAN),
            Some(bg),
            false,
            seam,
        )),
        "done" => Some(T::span_full(
            format!(" {}", T::ICON_CHECK),
            Some(T::GREEN),
            Some(bg),
            false,
            seam,
        )),
        _ => None,
    }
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
    seam: Option<Color>,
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
    inner.push(T::span_full(
        T::truncate(label, budget),
        Some(label_fg),
        Some(bg),
        label_bold,
        seam,
    ));
    if !badge.is_empty() {
        let pad = inner_w.saturating_sub(T::spans_width(&inner) + bw);
        if pad > 0 {
            inner.push(T::span_full(" ".repeat(pad), None, Some(bg), false, seam));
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
            T::render_spans(buf, x, sy, width, inner.clone(), Some(bg), seam);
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
                    T::span_fg("▄".repeat(cw as usize), bg),
                    Span::raw(" "),
                ],
                None,
                None,
            );
            drawn += 1;
        }
        if y + 1 < max_y {
            T::render_spans(buf, x, y + 1, 1, vec![Span::raw(" ")], None, None);
            T::render_spans(buf, x + 1, y + 1, cw, inner, Some(bg), seam);
            T::render_spans(buf, x + 1 + cw, y + 1, 1, vec![Span::raw(" ")], None, None);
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
                    T::span_fg("▀".repeat(cw as usize), bg),
                    Span::raw(" "),
                ],
                None,
                None,
            );
            drawn += 1;
        }
    } else if y < max_y {
        T::render_spans(buf, x, y, 1, vec![Span::raw(" ")], None, None);
        T::render_spans(buf, x + 1, y, cw, inner, Some(bg), seam);
        T::render_spans(buf, x + 1 + cw, y, 1, vec![Span::raw(" ")], None, None);
        drawn += 1;
    }
    drawn
}

fn trim_trailing_space_span(spans: &mut Vec<Span<'static>>) {
    let Some(last) = spans.last_mut() else {
        return;
    };
    if let Some(trimmed) = last.content.strip_suffix(' ') {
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
    seam: Option<Color>,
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
        T::span_full(CLOSE_SLOT, Some(T::RED), Some(bg), true, seam)
    } else if show {
        T::span_full(CLOSE_SLOT, Some(T::OV1), Some(bg), false, seam)
    } else {
        T::span_full(CLOSE_SLOT_BLANK, None, Some(bg), false, seam)
    });
    true
}

fn render_machine_rail(
    buf: &mut Buffer,
    area: Rect,
    machines: &[MachineItem],
    ctrl: &HubController,
    hit_map: &mut HitMap,
) -> usize {
    let sel_idx = machines
        .iter()
        .position(|m| m.key == ctrl.active_machine)
        .unwrap_or(0);
    let height = area.height as usize;
    let (card_h, vis_cap) = card_layout(height, height >= 4);
    let r_scr = clamp_scroll(Some(sel_idx), ctrl.rail_scroll, machines.len(), vis_cap);
    let rail_focus = ctrl.focus_col == FocusCol::Rail;
    let seam = (card_h == 1).then_some(T::BLACK);

    let mut cur_y = 0u16;
    let end = (r_scr + vis_cap).min(machines.len());
    for (pos, m) in machines[r_scr..end].iter().enumerate() {
        if cur_y >= area.height {
            break;
        }
        let idx = r_scr + pos;
        let digit = (idx < 9).then_some(idx + 1);
        let is_sel = m.key == ctrl.active_machine;
        let row_hovered = ctrl.hover_rail.as_deref() == Some(m.key.as_str());
        let is_hov = row_hovered && !is_sel;
        let offline = !matches!(m.state.as_str(), "connected" | "connecting");
        let (icon, icon_col) = host_visual(m.key == MACHINE_LOCAL, offline);
        let accent = (!offline).then(|| T::status_accent(&m.status)).flatten();
        let bg = T::surface_bg(is_sel, rail_focus, is_hov, false, offline, accent);
        let gutter = T::box_gutter(digit, is_sel, is_hov, rail_focus, bg, seam, accent);
        let badge = if m.state == "connecting" {
            vec![
                T::span_full(
                    format!(" {}", T::spinner_glyph(ctrl.anim_frame)),
                    Some(T::YELLOW),
                    Some(bg),
                    false,
                    seam,
                ),
                T::span_full(" ", None, Some(bg), false, seam),
            ]
        } else if !offline
            && let Some(st_seg) = summary_icon_span(&m.status, bg, ctrl.anim_frame, seam)
        {
            vec![st_seg, T::span_full(" ", None, Some(bg), false, seam)]
        } else {
            Vec::new()
        };
        let mut prefix = vec![T::span_full(" ", None, Some(bg), false, seam)];
        prefix.extend(gutter);
        prefix.push(T::span_full(" ", None, Some(bg), false, seam));
        prefix.push(T::span_full(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(icon_col),
            Some(bg),
            false,
            seam,
        ));
        let label_fg = if is_sel {
            T::TEXT
        } else if offline {
            T::OV1
        } else {
            T::SUB1
        };
        let card_y = area.y + cur_y;
        let drawn = draw_surface_card(
            buf,
            area.x,
            card_y,
            area.width,
            card_h,
            prefix,
            &m.label,
            label_fg,
            is_sel,
            badge,
            bg,
            seam,
            1,
            area.bottom(),
        );
        for off in 0..drawn {
            hit_map.rail_rows.insert(card_y + off as u16, m.key.clone());
        }
        cur_y += drawn as u16;
    }
    r_scr
}

fn render_left_pane(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    primary_osc: &[&StatusEntry],
    now_ms: u64,
    hit_map: &mut HitMap,
) -> (usize, usize) {
    let sess_pairs: Vec<(usize, &LeftRow)> = ctrl
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.pane == HUB_VIEW_TREE)
        .collect();
    let prog_pairs: Vec<(usize, &LeftRow)> = ctrl
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.pane == HUB_VIEW_INBOX)
        .collect();
    let height = area.height as usize;
    let avail = height.saturating_sub(1).max(2);
    let use_half = avail >= 6;
    let (s_want, p_want) = if use_half {
        (
            if sess_pairs.is_empty() {
                3
            } else {
                sess_pairs.len() * 3
            },
            if prog_pairs.is_empty() {
                2
            } else {
                prog_pairs.len() * 3
            },
        )
    } else {
        (sess_pairs.len().max(1), prog_pairs.len().max(1))
    };

    let (s_cap, p_cap) = if s_want + p_want <= avail {
        (s_want, avail - s_want)
    } else {
        let sc = s_want.min(s_want.min(avail / 2).max(avail.saturating_sub(p_want)));
        (sc, avail.saturating_sub(sc).max(1))
    };

    let (s_card_h, s_vis) = card_layout(s_cap, use_half);
    let (p_card_h, p_vis) = card_layout(p_cap, use_half);

    let sel_s = sess_pairs
        .iter()
        .position(|(_, r)| r.key == ctrl.selected_key);
    let sel_p = prog_pairs
        .iter()
        .position(|(_, r)| r.key == ctrl.selected_key);
    let t_scr = clamp_scroll(sel_s, ctrl.tree_scroll, sess_pairs.len(), s_vis);
    let a_scr = clamp_scroll(sel_p, ctrl.agent_scroll, prog_pairs.len(), p_vis);

    let in_tree = ctrl.focused_pane == HUB_VIEW_TREE;
    let left_active = ctrl.focus_col == FocusCol::Middle;
    let mut cur_y = 0u16;
    let s_limit_y = area.y + (s_cap as u16).min(area.height);
    let cw = area.width.saturating_sub(2) as usize;

    let draw_row_card = |buf: &mut Buffer,
                         cur_y: &mut u16,
                         row_idx: usize,
                         r: &LeftRow,
                         card_h: usize,
                         limit_y: u16,
                         hit_map: &mut HitMap| {
        let e = &r.entry;
        let is_sel = r.key == ctrl.selected_key;
        let row_hovered = r.key == ctrl.hover_left;
        let is_hov = row_hovered && !is_sel;
        let seam = (card_h == 1).then_some(T::BLACK);
        let can_delete = r.is_session() || !e.hc_id.is_empty();
        let del_hovered = can_delete
            && matches!(
                ctrl.hover_delete.as_ref(),
                Some(DeleteTarget::LeftRow(k)) if k == &r.key
            );
        let card_y = area.y + *cur_y;
        let (drawn, has_delete) = if r.is_session() {
            let is_open = e.state == "open";
            let sess_st = highest_status(
                e.status_counts
                    .iter()
                    .filter(|(_, cnt)| *cnt > 0)
                    .map(|(st, _)| st.as_str()),
            );
            let accent = T::status_accent(sess_st);
            let bg = T::surface_bg(is_sel, left_active, is_hov, is_open, false, accent);
            let gutter = T::box_gutter(
                r.digit,
                is_sel,
                is_hov,
                left_active && in_tree,
                bg,
                seam,
                accent,
            );
            let has_unseen = session_has_unseen(&e.session, primary_osc);
            let mut badge = summary_icon_span(sess_st, bg, ctrl.anim_frame, seam)
                .map(|seg| {
                    let mut b = Vec::new();
                    if has_unseen && (area.width as usize) >= 22 {
                        b.push(T::span_full(
                            " ●",
                            Some(attention_color(sess_st, ctrl.anim_frame)),
                            Some(bg),
                            true,
                            seam,
                        ));
                    }
                    b.push(seg);
                    b.push(T::span_full(" ", None, Some(bg), false, seam));
                    b
                })
                .unwrap_or_default();
            let has_delete =
                append_card_close_slot(&mut badge, cw, row_hovered, del_hovered, bg, seam);
            let (_, short) = split_session_display(&e.session);
            let mut prefix = vec![T::span_full(" ", None, Some(bg), false, seam)];
            prefix.extend(gutter);
            prefix.push(T::span_full(" ", None, Some(bg), false, seam));
            prefix.push(T::span_full(
                if is_open { "● " } else { "○ " },
                Some(if is_open { T::GREEN } else { T::SURFACE2 }),
                Some(bg),
                false,
                seam,
            ));
            let drawn = draw_surface_card(
                buf,
                area.x,
                card_y,
                area.width,
                card_h,
                prefix,
                short,
                if is_open || is_sel { T::TEXT } else { T::OV1 },
                is_open || is_sel,
                badge,
                bg,
                seam,
                2,
                limit_y,
            );
            (drawn, has_delete)
        } else {
            let accent = T::status_accent(&e.state);
            let bg = T::surface_bg(is_sel, left_active, is_hov, e.is_open(), false, accent);
            let gutter = T::box_gutter(
                r.digit,
                is_sel,
                is_hov,
                left_active && !in_tree,
                bg,
                seam,
                accent,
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
            let mut prefix = vec![T::span_full(" ", None, Some(bg), false, seam)];
            prefix.extend(gutter);
            prefix.push(T::span_full(" ", None, Some(bg), false, seam));
            prefix.push(T::span_full(
                format!("{g} "),
                Some(gc),
                Some(bg),
                unseen,
                seam,
            ));
            prefix.push(T::span_full(
                format!("{pi}{}", T::icon_gap(pi)),
                Some(pc),
                Some(bg),
                false,
                seam,
            ));

            let inner_w = cw.max(4);
            let close_extra = if can_delete && (cw >= DELETE_RESERVE_W || row_hovered) {
                2
            } else {
                0
            };
            let rem = inner_w.saturating_sub(T::spans_width(&prefix) + 1 + close_extra);
            let want_label = T::display_width(label).min(6);
            let dot_col = attention_color(&e.state, ctrl.anim_frame);
            let mut badge = match (unseen, elapsed.as_deref()) {
                (true, Some(dur)) if rem >= want_label + 3 + dur.len() => vec![
                    T::span_full("● ", Some(dot_col), Some(bg), true, seam),
                    T::span_full(format!("{dur} "), Some(T::SUB0), Some(bg), false, seam),
                ],
                (true, _) if rem >= want_label.min(4) + 2 => {
                    vec![T::span_full("● ", Some(dot_col), Some(bg), true, seam)]
                }
                (false, Some(dur)) if rem >= want_label + 1 + dur.len() => {
                    vec![T::span_full(
                        format!("{dur} "),
                        Some(T::OV1),
                        Some(bg),
                        false,
                        seam,
                    )]
                }
                _ => Vec::new(),
            };
            let has_delete = can_delete
                && append_card_close_slot(&mut badge, cw, row_hovered, del_hovered, bg, seam);

            let emph = e.is_open() || is_sel || unseen;
            let drawn = draw_surface_card(
                buf,
                area.x,
                card_y,
                area.width,
                card_h,
                prefix,
                label,
                if emph { T::TEXT } else { T::OV1 },
                emph,
                badge,
                bg,
                seam,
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
                x0: area.x + area.width - 4,
                x1: area.x + area.width - 1,
                target: DeleteTarget::LeftRow(r.key.clone()),
            });
        }
        *cur_y += drawn as u16;
    };

    if sess_pairs.is_empty() {
        if use_half && s_cap >= 2 {
            cur_y += 1;
        }
        if (cur_y as usize) < s_cap && area.y + cur_y < area.bottom() {
            T::render_spans(
                buf,
                area.x,
                area.y + cur_y,
                area.width,
                vec![
                    T::span_styled("  a", Some(T::PEACH), None, true),
                    T::span_fg("  new session", T::OV1),
                ],
                None,
                None,
            );
        }
    } else {
        let end = (t_scr + s_vis).min(sess_pairs.len());
        for &(row_idx, r) in &sess_pairs[t_scr..end] {
            if area.y + cur_y >= s_limit_y {
                break;
            }
            draw_row_card(buf, &mut cur_y, row_idx, r, s_card_h, s_limit_y, hit_map);
        }
    }
    cur_y = (s_cap as u16).min(area.height);

    // Programs divider.
    if cur_y < area.height {
        let prog_col = if left_active && !in_tree {
            T::CYAN
        } else if !in_tree {
            T::TEXT
        } else {
            T::SURFACE2
        };
        let div_y = area.y + cur_y;
        hit_map.inbox_div_y = Some(div_y);
        let mut div = vec![
            T::span_fg("─ ", T::DIVIDER),
            T::span_styled(T::ICON_PROGRAMS, Some(prog_col), None, !in_tree),
            Span::raw(" "),
        ];
        let fill = (area.width as usize).saturating_sub(T::spans_width(&div));
        div.push(T::span_fg("─".repeat(fill), T::DIVIDER));
        T::render_spans(buf, area.x, div_y, area.width, div, None, None);
        cur_y += 1;
    }

    if prog_pairs.is_empty() {
        if use_half && (cur_y as usize) + 2 <= height {
            cur_y += 1;
        }
        if cur_y < area.height {
            T::render_spans(
                buf,
                area.x,
                area.y + cur_y,
                area.width,
                vec![
                    Span::raw("  "),
                    T::span_fg(T::ICON_CHECK, T::GREEN),
                    T::span_fg(" all clear", T::OV1),
                ],
                None,
                None,
            );
        }
    } else {
        let end = (a_scr + p_vis).min(prog_pairs.len());
        for &(row_idx, r) in &prog_pairs[a_scr..end] {
            if cur_y >= area.height {
                break;
            }
            draw_row_card(
                buf,
                &mut cur_y,
                row_idx,
                r,
                p_card_h,
                area.bottom(),
                hit_map,
            );
        }
    }

    (t_scr, a_scr)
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
    divider_spans: Vec<Span<'static>>,
    card_bg: Color,
    lines: Vec<Vec<Span<'static>>>,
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

    // 2. Keyboard-focused tile in Column 3 drives the Inspector live.
    if ctrl.focus_col == FocusCol::Right && !tile_ids.is_empty() {
        let idx = ctrl.detail_sel_idx.min(tile_ids.len() - 1);
        let hc = &tile_ids[idx];
        return Some(InspectedPane {
            hc_id: hc.clone(),
            osc: primary_osc_for_hc(hc, primary_osc),
            pane: panes_by_hc.get(hc.as_str()),
        });
    }

    // 3. In Inbox view, inspect the selected program row directly.
    if !row.is_session() {
        let hc = row.entry.hc_id.clone();
        return Some(InspectedPane {
            osc: Some(&row.entry),
            pane: panes_by_hc.get(hc.as_str()),
            hc_id: hc,
        });
    }

    // 4. In Tree view (session selected), auto-inspect the most urgent pane in the session.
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

fn build_inspector_divider(
    width: usize,
    rule_col: Color,
    hc_id: &str,
    is_open: bool,
    cwd: &str,
    is_remote: bool,
) -> Vec<Span<'static>> {
    let mut left: Vec<Span<'static>> = Vec::new();
    let hc_max = (width / 2).saturating_sub(8).max(4);
    if !hc_id.is_empty() && width >= 14 {
        let short_hc = T::truncate(hc_id, hc_max);
        let (st_icon, st_col) = if is_open {
            ("●", T::GREEN)
        } else {
            ("○", T::OV1)
        };
        left.push(T::span_fg("─ ", rule_col));
        left.extend(T::chip_spans(st_icon, &short_hc, st_col));
        left.push(T::span_fg(" ", rule_col));
    }
    let left_w = T::spans_width(&left);

    let mut right: Vec<Span<'static>> = Vec::new();
    let cwd_max = width.saturating_sub(left_w + 11);
    if !cwd.is_empty() && cwd_max >= 4 {
        let short = T::short_cwd(cwd, cwd_max, is_remote);
        if !short.is_empty() {
            right.push(T::span_fg(" ", rule_col));
            right.extend(T::chip_spans(T::ICON_FOLDER, &short, T::PEACH));
            right.push(T::span_fg(" ─", rule_col));
        }
    }
    let right_w = T::spans_width(&right);
    let fill = width.saturating_sub(left_w + right_w);
    if fill > 0 {
        left.push(T::span_fg("─".repeat(fill), rule_col));
    }
    left.extend(right);
    left
}

fn push_cmd_lines(
    out: &mut Vec<Vec<Span<'static>>>,
    cmd_text: &str,
    inner_w: usize,
    bar_col: Color,
    card_bg: Color,
    is_alert: bool,
) {
    let icon_prefix = format!("{}{}", T::ICON_TERM, T::icon_gap(T::ICON_TERM));
    let icon_w = T::display_width(&icon_prefix);
    let wrap_w = inner_w.saturating_sub(4 + icon_w).max(8);
    let wrapped = wrap_text(cmd_text, wrap_w);
    for (i, wl) in wrapped.into_iter().take(2).enumerate() {
        let mut segs = vec![
            Span::raw(" "),
            T::span_styled("▎", Some(bar_col), Some(card_bg), is_alert),
            T::span_styled(" ", None, Some(card_bg), false),
        ];
        if i == 0 {
            segs.push(T::span_styled(
                icon_prefix.clone(),
                Some(T::CYAN),
                Some(card_bg),
                false,
            ));
        } else {
            segs.push(T::span_styled(
                " ".repeat(icon_w),
                None,
                Some(card_bg),
                false,
            ));
        }
        segs.push(T::span_styled(wl, Some(T::TEXT), Some(card_bg), false));
        out.push(segs);
    }
}

fn build_inspector(
    inspected: &InspectedPane<'_>,
    row: &LeftRow,
    ctrl: &HubController,
    width: usize,
    now_ms: u64,
    is_remote: bool,
    fallback_cwd: &str,
) -> Option<InspectorView> {
    let inner_w = width.saturating_sub(2).max(4);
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
    let is_open = inspected.osc.is_some_and(StatusEntry::is_open)
        || inspected.pane.is_some_and(StatusEntry::is_open);
    let pane_cmd = inspected
        .pane
        .map(|p| p.title.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    let Some(e) = inspected.osc else {
        if inspected.hc_id.is_empty() && cwd.is_empty() && pane_cmd.is_empty() {
            return None;
        }
        let divider_spans = build_inspector_divider(
            width,
            T::DIVIDER,
            &inspected.hc_id,
            is_open,
            cwd,
            is_remote,
        );
        let card_bg = T::TILE_BG;
        let mut out = Vec::new();
        if !pane_cmd.is_empty() {
            push_cmd_lines(&mut out, pane_cmd, inner_w, T::SURFACE2, card_bg, false);
        }
        return Some(InspectorView {
            divider_spans,
            card_bg,
            lines: out,
        });
    };

    let scol = T::state_color(&e.state);
    let is_alert = matches!(e.state.as_str(), "blocked" | "error" | "working" | "done");
    let card_bg = if is_alert {
        T::blend(scol, 0.13)
    } else {
        T::TILE_BG
    };
    let bar_col = if is_alert { scol } else { T::SURFACE2 };
    let rule_col = if is_alert {
        T::blend(scol, 0.48)
    } else {
        T::DIVIDER
    };
    let divider_spans = build_inspector_divider(
        width,
        rule_col,
        &inspected.hc_id,
        is_open,
        cwd,
        is_remote,
    );

    let card_prefix = || -> Vec<Span<'static>> {
        vec![
            Span::raw(" "),
            T::span_styled("▎", Some(bar_col), Some(card_bg), is_alert),
            T::span_styled(" ", None, Some(card_bg), false),
        ]
    };

    let mut out = Vec::new();
    let (g, _) = T::state_glyph(&e.state, ctrl.anim_frame);
    let unseen = is_unseen_attention(e);
    let elapsed = is_elapsed_state(&e.state)
        .then(|| format_elapsed(e.status_since_ms, now_ms))
        .flatten();
    let state_label = if is_alert {
        e.state.to_ascii_uppercase()
    } else {
        e.state.clone()
    };

    let mut st_segs = card_prefix();
    st_segs.extend(T::chip_spans(&g, &state_label, scol));
    if let Some(kind) = e.kind.as_deref()
        && !kind.is_empty()
    {
        st_segs.push(T::span_styled(" ", None, Some(card_bg), false));
        st_segs.extend(T::chip_spans(T::ICON_CMD, kind, T::YELLOW));
    }
    if unseen && T::spans_width(&st_segs) + 2 <= width.saturating_sub(1) {
        st_segs.push(T::span_styled(
            " ●",
            Some(attention_color(&e.state, ctrl.anim_frame)),
            Some(card_bg),
            true,
        ));
    }
    if let Some(ref dur) = elapsed
        && T::spans_width(&st_segs) + 1 + T::display_width(dur) <= width.saturating_sub(1)
    {
        st_segs.push(T::span_styled(
            format!(" {dur}"),
            Some(if unseen { scol } else { T::SUB0 }),
            Some(card_bg),
            unseen,
        ));
    }

    // In Tree view, surface compact summary badges for other active programs in this session.
    if row.is_session() {
        let mut other_counts: Vec<(&str, usize)> = Vec::new();
        for (st, c) in &row.entry.status_counts {
            if st == "idle" || *c == 0 {
                continue;
            }
            let adj = if st == &e.state {
                c.saturating_sub(1)
            } else {
                *c
            };
            if adj > 0 {
                other_counts.push((st.as_str(), adj));
            }
        }
        if !other_counts.is_empty() {
            let mut extra: Vec<Span<'static>> = Vec::new();
            for (i, (st, c)) in other_counts.into_iter().enumerate() {
                if i > 0 {
                    extra.push(T::span_styled(" ", None, Some(card_bg), false));
                }
                let (og, ogc) = T::state_glyph(st, ctrl.anim_frame);
                extra.push(T::span_styled(
                    format!("+{c} {og}"),
                    Some(ogc),
                    Some(card_bg),
                    false,
                ));
            }
            let ew = T::spans_width(&extra);
            let cur_w = T::spans_width(&st_segs);
            if cur_w + 2 + ew < width.saturating_sub(1) {
                let gap = width.saturating_sub(1 + cur_w + ew + 1);
                st_segs.push(T::span_styled(" ".repeat(gap), None, Some(card_bg), false));
                st_segs.extend(extra);
                st_segs.push(T::span_styled(" ", None, Some(card_bg), false));
            }
        }
    }

    out.push(st_segs);

    let detail = if !e.msg.is_empty() {
        e.msg.as_str()
    } else if e.title != e.app {
        e.title.as_str()
    } else {
        ""
    };
    if !detail.is_empty() {
        for wl in wrap_text(detail, inner_w.saturating_sub(4).max(8)) {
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
        let filled = ((prog.clamp(0, 100) as f64 / 100.0) * bw as f64).round() as usize;
        let filled = filled.min(bw);
        let mut bar_segs = card_prefix();
        bar_segs.push(T::span_styled("━".repeat(filled), Some(scol), Some(card_bg), false));
        bar_segs.push(T::span_styled(
            "━".repeat(bw - filled),
            Some(T::SURFACE1),
            Some(card_bg),
            false,
        ));
        bar_segs.push(T::span_styled(pct_str, Some(scol), Some(card_bg), true));
        out.push(bar_segs);
    }

    let subs = sub_agents_for(e, &ctrl.snapshot);
    if !subs.is_empty() {
        let shown = &subs[..subs.len().min(4)];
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
                Some(p) if matches!(sub.state.as_str(), "working" | "blocked") => format!(" {p}%"),
                _ => String::new(),
            };
            let max_label = if !sub.msg.is_empty() {
                inner_w.saturating_sub(20).clamp(8, 22)
            } else {
                inner_w.saturating_sub(10).max(8)
            };
            let mut segs = card_prefix();
            segs.push(T::span_styled(
                if i + 1 == shown.len() { "╰ " } else { "├ " },
                Some(T::SURFACE2),
                Some(card_bg),
                false,
            ));
            segs.push(T::span_styled(
                format!("{sg}{}", T::truncate(raw_label, max_label)),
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
                    Some(attention_color(&sub.state, ctrl.anim_frame)),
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

    if !pane_cmd.is_empty()
        && !pane_cmd.eq_ignore_ascii_case(&e.app)
        && pane_cmd != detail
    {
        push_cmd_lines(&mut out, pane_cmd, inner_w, bar_col, card_bg, is_alert);
    }

    Some(InspectorView {
        divider_spans,
        card_bg,
        lines: out,
    })
}

fn render_right_details(
    buf: &mut Buffer,
    area: Rect,
    row: Option<&LeftRow>,
    ctrl: &HubController,
    primary_osc: &[&StatusEntry],
    now_ms: u64,
    hit_map: &mut HitMap,
) {
    let Some(row) = row else {
        let msg = vec![
            T::span_fg("Press ", T::OV0),
            T::span_styled("a", Some(T::TEXT), None, true),
            T::span_fg(" or click ", T::OV0),
            T::span_styled("new", Some(T::GREEN), None, true),
            T::span_fg(" below to create a session", T::OV0),
        ];
        let pad = (area.width as usize).saturating_sub(T::spans_width(&msg)) / 2;
        let mut line = vec![Span::raw(" ".repeat(pad))];
        line.extend(msg);
        T::render_spans(
            buf,
            area.x,
            area.y + area.height / 2,
            area.width,
            line,
            None,
            None,
        );
        return;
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
    let inspector = inspected.as_ref().and_then(|ins| {
        build_inspector(
            ins,
            row,
            ctrl,
            area.width as usize,
            now_ms,
            machine.is_some(),
            fallback_cwd,
        )
    });

    let detail_focus = ctrl.focus_col == FocusCol::Right;
    let usable_h = area.height;
    let tiles_min: u16 = if !tabs.is_empty() && usable_h >= 6 {
        3
    } else if !tabs.is_empty() && usable_h >= 4 {
        2
    } else {
        0
    };
    let card_w = area.width.saturating_sub(2) as usize;
    // Reserve divider + rounded card caps (▄/▀) + content rows so even a single-line status
    // renders as a 3-row rounded glass card matching the Session and Pane rows.
    let want_inspector: u16 = inspector.as_ref().map_or(0, |iv| {
        if iv.lines.is_empty() {
            1
        } else {
            3 + iv.lines.len() as u16
        }
    });
    let max_reserved: u16 = if tabs.is_empty() {
        usable_h
    } else {
        let cap = ((usable_h as usize * 60) / 100).max(6) as u16;
        usable_h.saturating_sub(tiles_min).min(cap)
    };
    let reserved_inspector = want_inspector.min(max_reserved);
    let tiles_avail = usable_h.saturating_sub(reserved_inspector);

    let hover_delete_tile = match ctrl.hover_delete.as_ref() {
        Some(DeleteTarget::Tile(k)) => Some(k.as_str()),
        _ => None,
    };
    let highlight_hc = if inspector.is_some() || !row.is_session() {
        inspected.as_ref().map_or("", |ins| ins.hc_id.as_str())
    } else {
        ""
    };
    let tile_out = render_tabs_tiles(
        buf,
        Rect::new(
            area.x + 1,
            area.y,
            area.width.saturating_sub(2),
            tiles_avail,
        ),
        &TileRenderParams {
            tabs: &tabs,
            panes_by_hc: &panes_by_hc,
            session: &e.session,
            detail_focus,
            focus_idx: ctrl.detail_sel_idx,
            hover_key: &ctrl.hover_detail,
            hover_delete_key: hover_delete_tile,
            highlight_hc_id: highlight_hc,
            frame: ctrl.anim_frame,
        },
    );
    let tile_rows_used = tile_out.rows_used;
    hit_map.tiles = tile_out.tiles;
    for dh in tile_out.delete_hits {
        hit_map.delete_hits.push(DeleteHit {
            y: dh.y,
            x0: dh.x0,
            x1: dh.x1,
            target: DeleteTarget::Tile(dh.key),
        });
    }

    let rem = usable_h.saturating_sub(tile_rows_used);
    if let Some(iv) = inspector
        && rem > 0
    {
        if iv.lines.is_empty() {
            if !iv.divider_spans.is_empty() {
                let sy = area
                    .bottom()
                    .saturating_sub(1)
                    .max(area.y + tile_rows_used);
                T::render_spans(buf, area.x, sy, area.width, iv.divider_spans, None, None);
            }
            return;
        }
        let draw_divider = rem >= 2;
        let use_caps = draw_divider && rem >= 4 && card_w > 0;
        let chrome_rows = usize::from(draw_divider) + if use_caps { 2 } else { 0 };
        let max_card_lines = (rem as usize).saturating_sub(chrome_rows).max(1);
        let card_lines_to_draw = iv.lines.len().min(max_card_lines);
        let block_h = (chrome_rows + card_lines_to_draw) as u16;
        // Anchor Inspector to the bottom of the right pane (with clean breathing space when short,
        // or flush below tiles when tall).
        let mut sy = area
            .bottom()
            .saturating_sub(block_h)
            .max(area.y + tile_rows_used);
        if draw_divider {
            T::render_spans(buf, area.x, sy, area.width, iv.divider_spans, None, None);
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
                    T::span_fg("▄".repeat(card_w), iv.card_bg),
                    Span::raw(" "),
                ],
                None,
                None,
            );
            sy += 1;
        }
        for sl in iv.lines.into_iter().take(card_lines_to_draw) {
            T::render_spans(
                buf,
                area.x,
                sy,
                area.width.saturating_sub(1),
                sl,
                Some(iv.card_bg),
                None,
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
                    T::span_fg("▀".repeat(card_w), iv.card_bg),
                    Span::raw(" "),
                ],
                None,
                None,
            );
        }
    }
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

fn draw_modal_frame(
    buf: &mut Buffer,
    rect: Rect,
    border_col: Color,
    header_spans: Vec<Span<'static>>,
) {
    T::draw_glass_frame(buf, rect, border_col, header_spans, Vec::new(), None);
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

    draw_modal_frame(buf, modal, ring, header);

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
        None,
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
        T::render_spans(buf, content_x, btn_y, content_w, line, None, None);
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
    draw_modal_frame(buf, modal, T::RED, header);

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
        T::render_spans(buf, content_x, btn_y, content_w, line, None, None);
    }
}

/// Floating top-right slide-in toast clipped cleanly inside the outer right frame border.
fn render_toast(
    buf: &mut Buffer,
    cols: u16,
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
    if clean.is_empty() || cols < 16 || buf.area.height < 3 {
        return;
    }

    let is_pending = !is_error && clean.ends_with('…');
    let accent = if is_error {
        T::RED
    } else if is_pending {
        T::CYAN
    } else {
        T::GREEN
    };
    let icon = if is_error {
        T::ICON_ERR.to_owned()
    } else if is_pending {
        T::spinner_glyph(ctrl.anim_frame)
    } else {
        T::ICON_CHECK.to_owned()
    };
    let bg = T::blend(accent, 0.22);
    let max_txt = ((cols as usize) / 2)
        .clamp(10, 46)
        .min((cols as usize).saturating_sub(9));
    let txt = T::truncate(&clean, max_txt);
    let segs = vec![
        T::span_styled("▎", Some(accent), Some(bg), true),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(icon, Some(accent), Some(bg), true),
        T::span_styled(format!("{txt} "), Some(T::TEXT), Some(bg), true),
    ];
    let toast_w = T::spans_width(&segs) as u16;
    let right_limit = cols.saturating_sub(1);
    let settled_x = right_limit.saturating_sub(toast_w + 1).max(1);
    let ease = 1.0 - (1.0 - slide_p).powi(3);
    let slide_cols = ((1.0 - ease) * 8.0).round() as u16;
    let draw_x = settled_x.saturating_add(slide_cols);
    if draw_x >= right_limit {
        return;
    }
    let vis_w = (right_limit - draw_x).min(toast_w);
    let y = 1u16;
    T::render_spans(buf, draw_x, y, vis_w, segs, Some(bg), None);
    hit_map.toast_rect = Some(Rect::new(draw_x, y, vis_w, 1));
}

#[allow(clippy::too_many_arguments)]
fn render_action_bar(
    buf: &mut Buffer,
    ctrl: &HubController,
    cur: Option<&LeftRow>,
    machines: &[MachineItem],
    inner_w: u16,
    sep_y: u16,
    bar_y: u16,
    rail_w: u16,
    left_w: u16,
    right_w: u16,
    fc: FrameColors,
    hit_map: &mut HitMap,
) {
    let sep = if rail_w > 0 && right_w > 0 {
        vec![
            T::span_fg("├", fc.outer_l),
            T::span_fg("─".repeat(rail_w as usize), fc.h_rail),
            T::span_fg("┴", fc.sep_r),
            T::span_fg("─".repeat(left_w as usize), fc.h_mid),
            T::span_fg("┴", fc.sep_v),
            T::span_fg("─".repeat(right_w as usize), fc.h_right),
            T::span_fg("┤", fc.outer_r),
        ]
    } else if right_w > 0 {
        vec![
            T::span_fg("├", fc.outer_l),
            T::span_fg("─".repeat(left_w as usize), fc.h_mid),
            T::span_fg("┴", fc.sep_v),
            T::span_fg("─".repeat(right_w as usize), fc.h_right),
            T::span_fg("┤", fc.outer_r),
        ]
    } else {
        vec![
            T::span_fg("├", fc.outer_l),
            T::span_fg("─".repeat(inner_w as usize), fc.h_mid),
            T::span_fg("┤", fc.outer_r),
        ]
    };
    T::render_spans(buf, 0, sep_y, inner_w + 2, sep, None, None);

    let actions = actions_for(cur, ctrl.focus_col, &ctrl.snapshot);
    let has_host_btn = machines.len() > 1;
    let iw = inner_w as usize;
    let host_parts = |compact_host: bool| {
        T::split_button_spans(
            "[",
            "]",
            T::ICON_REMOTE,
            "host",
            T::BLUE,
            ctrl.hover_btn == "[",
            ctrl.hover_btn == "]",
            compact_host,
        )
    };
    let host_full_w = if has_host_btn {
        let (l, m, r) = host_parts(false);
        T::spans_width(&l) + T::spans_width(&m) + T::spans_width(&r)
    } else {
        0
    };
    let full_need: usize = actions
        .iter()
        .map(|&b| T::spans_width(&T::button_spans(b, false, false)))
        .sum::<usize>()
        + actions.len().saturating_sub(1);
    let full_right = if has_host_btn { host_full_w + 2 } else { 1 };
    let compact = 1 + full_need + full_right > iw;

    let host_btn = has_host_btn.then(|| {
        let (l, m, r) = host_parts(compact);
        let lw = T::spans_width(&l);
        let mw = T::spans_width(&m);
        let rw = T::spans_width(&r);
        (l, m, r, lw, mw, rw)
    });
    let host_w = host_btn.as_ref().map_or(0, |h| h.3 + h.4 + h.5);
    let left_limit = if host_w > 0 {
        iw.saturating_sub(host_w + 2)
    } else {
        iw.saturating_sub(1)
    };

    let mut segs = vec![Span::raw(" ")];
    let mut x = 2u16;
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

    let used = T::spans_width(&segs);
    let min_gap = usize::from(used > 1);
    if let Some((hl, hm, hr, lw, mw, rw)) = host_btn
        && used + min_gap + host_w < iw
    {
        let gap = iw - used - host_w - 1;
        let host_x = 1 + (used + gap) as u16;
        hit_map.buttons.push((bar_y, host_x, host_x + lw as u16, "["));
        hit_map.buttons.push((
            bar_y,
            host_x + lw as u16,
            host_x + (lw + mw + rw) as u16,
            "]",
        ));
        if gap > 0 {
            segs.push(Span::raw(" ".repeat(gap)));
        }
        segs.extend(hl);
        segs.extend(hm);
        segs.extend(hr);
        segs.push(Span::raw(" "));
    } else {
        let gap = iw.saturating_sub(used);
        if gap > 0 {
            segs.push(Span::raw(" ".repeat(gap)));
        }
    }
    T::render_spans(buf, 1, bar_y, inner_w, segs, None, None);
}

fn draw_outer_borders(buf: &mut Buffer, y: u16, cols: u16, left_col: Color, right_col: Color) {
    if cols == 0 || y >= buf.area.bottom() {
        return;
    }
    T::render_spans(buf, 0, y, 1, vec![T::span_fg("│", left_col)], None, None);
    if cols >= 2 {
        T::render_spans(
            buf,
            cols - 1,
            y,
            1,
            vec![T::span_fg("│", right_col)],
            None,
            None,
        );
    }
}

pub fn render_loading_frame(
    buf: &mut Buffer,
    area: Rect,
    focused_pane: &str,
    frame: usize,
) -> FrameLayout {
    let cols = area.width.max(8);
    let rows = area.height.max(HUB_MIN_ROWS);
    let hit_map = HitMap::default();
    let fc = frame_colors(FocusCol::Middle, false, false, false);
    render_top_border(
        buf,
        cols,
        focused_pane,
        (0, 0, 0, 0),
        frame,
        0,
        0,
        0,
        fc,
        None,
    );
    if rows >= 2 {
        draw_outer_borders(buf, 1, cols, T::BORDER, T::BORDER);
        T::render_spans(
            buf,
            1,
            1,
            cols.saturating_sub(2),
            vec![Span::raw(" "), T::span_fg(T::spinner_glyph(frame), T::CYAN)],
            None,
            None,
        );
    }
    for y in 2..rows.saturating_sub(1) {
        draw_outer_borders(buf, y, cols, T::BORDER, T::BORDER);
    }
    if rows >= 2 {
        render_bottom_border(buf, rows - 1, cols);
    }
    FrameLayout {
        hit_map,
        rail_scroll: 0,
        tree_scroll: 0,
        agent_scroll: 0,
        cursor_xy: None,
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
    let cols = area.width.max(8);
    let term_rows = area.height.max(HUB_MIN_ROWS);
    let inner = cols.saturating_sub(2).max(1);
    let body_h = term_rows.saturating_sub(4).max(1);
    let mut hit_map = HitMap::default();

    let owned_machines;
    let machines: &[MachineItem] = if ctrl.machines.is_empty() {
        owned_machines = build_machine_items(&ctrl.snapshot);
        &owned_machines
    } else {
        &ctrl.machines
    };
    let show_rail = (cols as usize) >= RAIL_MIN_COLS;
    let active_m = machines
        .iter()
        .find(|m| m.key == ctrl.active_machine)
        .unwrap_or(&machines[0]);
    let primary_osc = primary_inbox_entries(&ctrl.snapshot);
    let counts = counts_from_primary(&primary_osc);

    let (rail_w, left_w, right_w, right_x0) = if show_rail {
        let rw = (((inner as usize * 22) / 100).clamp(20, 30)) as u16;
        let rem = inner.saturating_sub(rw + 1);
        let lw = (((rem as usize * 42) / 100).clamp(26, 52)) as u16;
        let riw = rem.saturating_sub(lw + 1);
        hit_map.rail_x0 = 1;
        hit_map.rail_x1 = 1 + rw;
        hit_map.left_x0 = 2 + rw;
        hit_map.left_x1 = 2 + rw + lw;
        (rw, lw, riw, 3 + rw + lw)
    } else {
        let show_split = (cols as usize) >= SPLIT_MIN_COLS;
        let lw = if show_split {
            (((inner as usize * 42) / 100).clamp(24, 46)) as u16
        } else {
            inner
        };
        let riw = if show_split {
            inner.saturating_sub(lw + 1)
        } else {
            0
        };
        hit_map.left_x0 = 1;
        hit_map.left_x1 = 1 + lw;
        (0, lw, riw, 2 + lw)
    };
    hit_map.body_y1 = 1 + body_h;
    if right_w > 0 {
        hit_map.right_x0 = right_x0;
        hit_map.right_x1 = right_x0 + right_w;
    }

    let active_col = if ctrl.focus_col == FocusCol::Rail && show_rail {
        FocusCol::Rail
    } else if ctrl.focus_col == FocusCol::Right && right_w > 0 {
        FocusCol::Right
    } else {
        FocusCol::Middle
    };
    let fc = frame_colors(
        active_col,
        show_rail,
        right_w > 0,
        ctrl.mode == Mode::Normal,
    );

    render_top_border(
        buf,
        cols,
        ctrl.focused_pane,
        counts,
        ctrl.anim_frame,
        rail_w,
        left_w,
        right_w,
        fc,
        (!show_rail && machines.len() > 1).then_some(active_m),
    );

    let r_scr = if show_rail {
        render_machine_rail(
            buf,
            Rect::new(1, 1, rail_w, body_h),
            machines,
            ctrl,
            &mut hit_map,
        )
    } else {
        0
    };
    let (t_scr, a_scr) = render_left_pane(
        buf,
        Rect::new(hit_map.left_x0, 1, left_w, body_h),
        ctrl,
        &primary_osc,
        now_ms,
        &mut hit_map,
    );
    let cur = ctrl.current_row();
    if right_w > 0 {
        render_right_details(
            buf,
            Rect::new(right_x0, 1, right_w, body_h),
            cur,
            ctrl,
            &primary_osc,
            now_ms,
            &mut hit_map,
        );
    }

    // Outer and vertical column dividers for body rows.
    for row in 0..body_h {
        let y = 1 + row;
        draw_outer_borders(buf, y, cols, fc.outer_l, fc.outer_r);
        if show_rail && right_w > 0 {
            T::render_spans(
                buf,
                1 + rail_w,
                y,
                1,
                vec![T::span_fg("│", fc.sep_r)],
                None,
                None,
            );
            T::render_spans(
                buf,
                2 + rail_w + left_w,
                y,
                1,
                vec![T::span_fg("│", fc.sep_v)],
                None,
                None,
            );
        } else if right_w > 0 {
            T::render_spans(
                buf,
                1 + left_w,
                y,
                1,
                vec![T::span_fg("│", fc.sep_v)],
                None,
                None,
            );
        }
    }

    let sep_y = 1 + body_h;
    let bar_y = sep_y + 1;
    let bot_y = bar_y + 1;

    render_action_bar(
        buf,
        ctrl,
        cur,
        machines,
        inner,
        sep_y,
        bar_y,
        rail_w,
        left_w,
        right_w,
        fc,
        &mut hit_map,
    );
    if bar_y < term_rows {
        draw_outer_borders(buf, bar_y, cols, T::BORDER, T::BORDER);
    }
    if bot_y < term_rows {
        render_bottom_border(buf, bot_y, cols);
    }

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
        render_toast(buf, cols, ctrl, now, &mut hit_map);
        None
    };

    FrameLayout {
        hit_map,
        rail_scroll: r_scr,
        tree_scroll: t_scr,
        agent_scroll: a_scr,
        cursor_xy,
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
                title: "main".into(),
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

        let area = Rect::new(0, 0, 120, 26);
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
                title: "tab1".into(),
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
            view: Some(HUB_VIEW_TREE.into()),
        };
        let mut ctrl = HubController::new(HUB_VIEW_TREE);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 104, 20);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
        let right_area = Rect::new(
            layout.hit_map.right_x0,
            1,
            layout.hit_map.right_x1 - layout.hit_map.right_x0,
            area.height - 4,
        );
        let right_text = buf_text(&buf, right_area);

        // Balanced 3-column proportions (~22% rail / ~33% middle / ~45% detail).
        let rail_w = layout.hit_map.rail_x1 - layout.hit_map.rail_x0;
        let left_w = layout.hit_map.left_x1 - layout.hit_map.left_x0;
        assert!(
            (20..=24).contains(&rail_w)
                && (31..=36).contains(&left_w)
                && (43..=48).contains(&right_area.width),
            "expected ~22:33:45 3-column split at 104w, got rail={rail_w} left={left_w} right={}",
            right_area.width
        );

        // Tree view auto-inspects the most urgent pane (`t2` blocked) with `● t2` + cwd on the divider.
        let div_line = right_text
            .lines()
            .find(|l| l.contains("t2") && l.contains("app"))
            .unwrap_or("");
        assert!(
            div_line.contains('●')
                && right_text.contains("BLOCKED")
                && right_text.contains("Allow cargo test?"),
            "expected Tree-view inspector to show `● t2` + cwd on divider and urgent blocked pane:\n{right_text}"
        );
        // Inspector card renders with ▄ / ▀ rounded half-block caps matching session & pane cards.
        assert!(
            right_text.contains('▄') && right_text.contains('▀'),
            "expected rounded half-block card caps in Inspector:\n{right_text}"
        );

        // Button-like cwd chip uses peach tinted background on the Inspector divider.
        let mut found_cwd_chip_bg = false;
        for y in right_area.top()..right_area.bottom() {
            for x in right_area.left()..right_area.right() {
                if buf[(x, y)].bg == T::blend(T::PEACH, 0.22) {
                    found_cwd_chip_bg = true;
                }
            }
        }
        assert!(
            found_cwd_chip_bg,
            "expected two-tone peach cwd button chip on Inspector divider:\n{right_text}"
        );

        // Selected session row with error+blocked syncs highlight background to highest_status (RED, not cyan).
        let left_mid_y = 2u16;
        let left_cell = &buf[(layout.hit_map.left_x0 + 2, left_mid_y)];
        assert_eq!(left_cell.bg, T::blend(T::RED, 0.25));

        // Blocked tile (`t2`) has a yellow-tinted glass background and yellow left accent bar.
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
        let edge_cell = &buf[(t2_tile.rect.x, cy)];
        assert_eq!(edge_cell.symbol(), "▎");
        assert_eq!(edge_cell.fg, T::YELLOW);
        assert_eq!(edge_cell.bg, T::blend(T::YELLOW, 0.15));

        // Focusing tile 3 (`t3`, error) switches the Inspector live to cargo's error message + full command.
        ctrl.focus_col = FocusCol::Right;
        ctrl.detail_sel_idx = 2;
        let mut buf2 = Buffer::empty(area);
        let _ = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
        let right_text2 = buf_text(&buf2, right_area);
        assert!(
            right_text2.contains("t3")
                && right_text2.contains("ERROR")
                && right_text2.contains("build failed exit 101")
                && right_text2.contains("oscrun cargo"),
            "expected live Inspector to follow focused tile 3 with full cmd:\n{right_text2}"
        );

        // Focusing plain shell tile 1 (`t1`) shows `● t1` + cwd on divider and shell-icon command.
        ctrl.detail_sel_idx = 0;
        let mut buf3 = Buffer::empty(area);
        let _ = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
        let right_text3 = buf_text(&buf3, right_area);
        let t1_div = right_text3
            .lines()
            .find(|l| l.contains("t1") && l.contains("app"))
            .unwrap_or("");
        assert!(
            t1_div.contains('●')
                && right_text3.contains(T::ICON_TERM.trim())
                && right_text3.contains("nvim"),
            "expected plain tile 1 to show `● t1` + cwd divider and shell-icon cmd:\n{right_text3}"
        );

        // Detached pane (`window_id: None`) renders `○` on its divider chip.
        ctrl.snapshot
            .session_panes
            .get_mut("dev")
            .unwrap()[0]
            .window_id = None;
        let mut buf4 = Buffer::empty(area);
        let _ = render_frame_at(&mut buf4, area, &ctrl, now_ms, Instant::now());
        let right_text4 = buf_text(&buf4, right_area);
        let det_div = right_text4
            .lines()
            .find(|l| l.contains("t1") && l.contains("app"))
            .unwrap_or("");
        assert!(
            det_div.contains('○') && !det_div.contains('●'),
            "expected detached tile 1 to show `○ t1` on divider:\n{right_text4}"
        );
    }
}
