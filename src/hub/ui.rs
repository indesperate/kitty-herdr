use crate::hub::model::{
    ConfirmState, DeleteHit, DeleteTarget, FocusCol, HUB_MIN_ROWS, HitMap, HostHitKind,
    HostPillHit, LeftRow, MACHINE_LOCAL, MachineItem, Mode, PromptKind, PromptState,
    SPLIT_MIN_COLS, actions_for, build_machine_items, find_session_entry, highest_status,
    host_visual, primary_inbox_entries, snapshot_counts, sub_agents_for, tabs_and_panes_for_row,
};
use crate::hub::state::HubController;
use crate::hub::tiles::{TileRenderParams, render_tabs_tiles};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_TREE, StatusEntry, StatusSnapshot, split_session_display,
};
use crate::theme::{self as T, ActionBtn};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct FrameLayout {
    pub hit_map: HitMap,
    pub tree_scroll: usize,
    pub agent_scroll: usize,
    pub cursor_xy: Option<(u16, u16)>,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn is_elapsed_state(state: &str) -> bool {
    matches!(
        state,
        "working" | "running" | "blocked" | "error" | "failed" | "done" | "finished"
    )
}

fn is_unseen_attention(entry: &StatusEntry) -> bool {
    entry.unseen
        && matches!(
            entry.state.as_str(),
            "done" | "finished" | "blocked" | "error" | "failed"
        )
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

fn session_has_unseen(session: &str, snapshot: &StatusSnapshot) -> bool {
    !session.is_empty()
        && primary_inbox_entries(snapshot)
            .into_iter()
            .any(|e| e.session == session && is_unseen_attention(e))
}

fn fill_rect_bg(buf: &mut Buffer, area: Rect, bg: Color) {
    let clip = area.intersection(buf.area);
    for y in clip.top()..clip.bottom() {
        for x in clip.left()..clip.right() {
            let cell = &mut buf[(x, y)];
            cell.set_symbol(" ");
            cell.set_bg(bg);
        }
    }
}

fn dim_buffer(buf: &mut Buffer, area: Rect) {
    let clip = area.intersection(buf.area);
    for y in clip.top()..clip.bottom() {
        for x in clip.left()..clip.right() {
            let cell = &mut buf[(x, y)];
            if cell.fg != Color::Reset {
                cell.fg = T::mix_rgb(T::BLACK, cell.fg, 0.36);
            }
            if cell.bg != Color::Reset {
                cell.bg = T::mix_rgb(T::BLACK, cell.bg, 0.48);
            }
        }
    }
}

/// Live-only alert pills (`errors`, `blocked`, `working`). Idle/done counts are suppressed.
fn live_alert_spans(
    errors: usize,
    blocked: usize,
    working: usize,
    frame: usize,
    pill_mode: bool,
    base_bg: Option<Color>,
) -> Vec<Span<'static>> {
    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    if errors > 0 {
        let bg = if pill_mode {
            Some(T::blend(T::RED, 0.20))
        } else {
            base_bg
        };
        items.push(vec![
            T::span_styled(" ", Some(T::RED), bg, false),
            T::span_styled(T::ICON_ERR, Some(T::RED), bg, true),
            T::span_styled(
                format!("{}{} ", T::icon_gap(T::ICON_ERR), errors),
                Some(T::RED),
                bg,
                true,
            ),
        ]);
    }
    if blocked > 0 {
        let py = T::pulse_yellow(frame);
        let bw = T::pulse_wave(frame, 42);
        let bg = if pill_mode {
            Some(T::blend(T::YELLOW, 0.14 + 0.16 * bw))
        } else {
            base_bg
        };
        items.push(vec![
            T::span_styled(" ", Some(py), bg, false),
            T::span_styled(T::ICON_WARN, Some(py), bg, true),
            T::span_styled(
                format!("{}{} ", T::icon_gap(T::ICON_WARN), blocked),
                Some(py),
                bg,
                true,
            ),
        ]);
    }
    if working > 0 {
        let bg = if pill_mode {
            Some(T::blend(T::CYAN, 0.18))
        } else {
            base_bg
        };
        items.push(vec![
            T::span_styled(
                format!(" {}{} ", T::spinner_glyph(frame), working),
                Some(T::CYAN),
                bg,
                true,
            ),
        ]);
    }
    let mut out = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push(T::span_styled(" ", None, base_bg, false));
        }
        out.extend(item);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_icon_rule(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    icon: Option<&'static str>,
    icon_col: Color,
    icon_bold: bool,
    rule_col: Color,
    rule_bold: bool,
    panel_bg: Option<Color>,
    right_extra: Vec<Span<'static>>,
) {
    let w = width as usize;
    if w == 0 || y >= buf.area.bottom() {
        return;
    }
    let mut segs: Vec<Span<'static>> = Vec::new();
    if let Some(ic) = icon {
        let iw = T::display_width(ic);
        if w >= 4 + iw {
            segs.push(T::span_styled("── ", Some(rule_col), panel_bg, rule_bold));
            segs.push(T::span_styled(ic, Some(icon_col), panel_bg, icon_bold));
            segs.push(T::span_styled(" ", None, panel_bg, false));
        }
    }
    let mut tail: Vec<Span<'static>> = Vec::new();
    if !right_extra.is_empty() {
        tail.push(T::span_styled(" ", None, panel_bg, false));
        tail.extend(right_extra);
        tail.push(T::span_styled(" ─", Some(rule_col), panel_bg, rule_bold));
    }
    let left_w = T::spans_width(&segs);
    let tail_w = T::spans_width(&tail);
    if left_w + tail_w <= w {
        let fill = w - left_w - tail_w;
        if fill > 0 {
            segs.push(T::span_styled(
                "─".repeat(fill),
                Some(rule_col),
                panel_bg,
                rule_bold,
            ));
        }
        segs.extend(tail);
    } else if left_w < w {
        segs.push(T::span_styled(
            "─".repeat(w - left_w),
            Some(rule_col),
            panel_bg,
            rule_bold,
        ));
    }
    T::render_spans(buf, x, y, width, segs, panel_bg, None);
}

fn render_host_bar(
    buf: &mut Buffer,
    cols: u16,
    machines: &[MachineItem],
    ctrl: &HubController,
    counts: (usize, usize, usize, usize),
    hit_map: &mut HitMap,
) {
    let alerts = live_alert_spans(counts.0, counts.1, counts.2, ctrl.anim_frame, true, None);
    let alerts_w = T::spans_width(&alerts);
    let right_limit = if alerts_w > 0 && (cols as usize) > alerts_w + 14 {
        (cols as usize).saturating_sub(alerts_w + 2)
    } else {
        (cols as usize).saturating_sub(1)
    };

    let mut segs: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut cx = 1usize;

    // `[` previous-host button
    let prev_hov = ctrl.hover_host == Some(HostHitKind::Prev);
    let prev_bg = if prev_hov { T::SURFACE1 } else { T::TILE_BG };
    let prev_fg = if prev_hov { T::CYAN } else { T::OV0 };
    if cx + 3 <= right_limit {
        hit_map.host_pills.push(HostPillHit {
            y: 0,
            x0: cx as u16,
            x1: (cx + 3) as u16,
            kind: HostHitKind::Prev,
        });
        segs.push(T::span_styled(" [ ", Some(prev_fg), Some(prev_bg), prev_hov));
        cx += 3;
    }

    // Reserve room for ` ] ` at the end of the host cluster.
    let pills_limit = right_limit.saturating_sub(4);
    let max_lbl = if machines.len() <= 3 { 16 } else { 10 };

    for m in machines {
        let offline = !matches!(m.state.as_str(), "connected" | "connecting");
        let (h_icon, h_col) = host_visual(m.key == MACHINE_LOCAL, offline);
        let sel = m.key == ctrl.active_machine;
        let hov = matches!(
            ctrl.hover_host.as_ref(),
            Some(HostHitKind::Machine(k)) if k == &m.key
        );
        let bg = if sel {
            T::blend(h_col, 0.28)
        } else if hov {
            T::blend(h_col, 0.16)
        } else if offline {
            T::blend(T::RED, 0.10)
        } else {
            T::TILE_BG
        };
        let label = T::truncate(&m.label, max_lbl);
        let mut pill = vec![
            T::span_styled(" ", None, Some(bg), false),
            T::span_styled(
                format!("{h_icon}{}", T::icon_gap(h_icon)),
                Some(if sel || hov { h_col } else { T::OV1 }),
                Some(bg),
                sel,
            ),
            T::span_styled(
                format!("{label} "),
                Some(if sel {
                    T::TEXT
                } else if offline {
                    T::OV1
                } else {
                    T::SUB0
                }),
                Some(bg),
                sel,
            ),
        ];
        if m.state == "connecting" {
            pill.push(T::span_styled(
                format!("{} ", T::spinner_char(ctrl.anim_frame)),
                Some(T::YELLOW),
                Some(bg),
                false,
            ));
        } else if !offline {
            match m.status.as_str() {
                "error" => pill.push(T::span_styled(
                    format!("{} ", T::ICON_ERR),
                    Some(T::RED),
                    Some(bg),
                    true,
                )),
                "blocked" => pill.push(T::span_styled(
                    format!("{} ", T::ICON_WARN),
                    Some(T::pulse_yellow(ctrl.anim_frame)),
                    Some(bg),
                    true,
                )),
                "working" => pill.push(T::span_styled(
                    format!("{} ", T::spinner_char(ctrl.anim_frame)),
                    Some(T::CYAN),
                    Some(bg),
                    true,
                )),
                _ => {}
            }
        }
        let pw = T::spans_width(&pill);
        if cx + 1 + pw > pills_limit {
            break;
        }
        segs.push(Span::raw(" "));
        cx += 1;
        hit_map.host_pills.push(HostPillHit {
            y: 0,
            x0: cx as u16,
            x1: (cx + pw) as u16,
            kind: HostHitKind::Machine(m.key.clone()),
        });
        segs.extend(pill);
        cx += pw;
    }

    // `]` next-host button
    let next_hov = ctrl.hover_host == Some(HostHitKind::Next);
    let next_bg = if next_hov { T::SURFACE1 } else { T::TILE_BG };
    let next_fg = if next_hov { T::CYAN } else { T::OV0 };
    if cx + 4 <= right_limit {
        segs.push(Span::raw(" "));
        cx += 1;
        hit_map.host_pills.push(HostPillHit {
            y: 0,
            x0: cx as u16,
            x1: (cx + 3) as u16,
            kind: HostHitKind::Next,
        });
        segs.push(T::span_styled(" ] ", Some(next_fg), Some(next_bg), next_hov));
        cx += 3;
    }

    // Right-aligned live alerts
    if alerts_w > 0 && cx + 1 + alerts_w < cols as usize {
        let pad = (cols as usize) - 1 - alerts_w - cx;
        segs.push(Span::raw(" ".repeat(pad)));
        segs.extend(alerts);
    }

    T::render_spans(buf, 0, 0, cols, segs, None, None);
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
            format!(" {}", T::ICON_ERR),
            Some(T::RED),
            Some(bg),
            true,
            seam,
        )),
        "blocked" => Some(T::span_full(
            format!(" {}", T::ICON_WARN),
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
    panel_bg: Option<Color>,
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
    let margin = T::span_styled(" ", None, panel_bg, false);
    if card_h >= 3 {
        if y < max_y {
            T::render_spans(
                buf,
                x,
                y,
                width,
                vec![
                    margin.clone(),
                    T::span_styled("▄".repeat(cw as usize), Some(bg), panel_bg, false),
                    margin.clone(),
                ],
                panel_bg,
                None,
            );
            drawn += 1;
        }
        if y + 1 < max_y {
            T::render_spans(buf, x, y + 1, 1, vec![margin.clone()], panel_bg, None);
            T::render_spans(buf, x + 1, y + 1, cw, inner, Some(bg), seam);
            T::render_spans(
                buf,
                x + 1 + cw,
                y + 1,
                1,
                vec![margin.clone()],
                panel_bg,
                None,
            );
            drawn += 1;
        }
        if y + 2 < max_y {
            T::render_spans(
                buf,
                x,
                y + 2,
                width,
                vec![
                    margin.clone(),
                    T::span_styled("▀".repeat(cw as usize), Some(bg), panel_bg, false),
                    margin,
                ],
                panel_bg,
                None,
            );
            drawn += 1;
        }
    } else if y < max_y {
        T::render_spans(buf, x, y, 1, vec![margin.clone()], panel_bg, None);
        T::render_spans(buf, x + 1, y, cw, inner, Some(bg), seam);
        T::render_spans(buf, x + 1 + cw, y, 1, vec![margin], panel_bg, None);
        drawn += 1;
    }
    drawn
}

const CLOSE_SLOT: &str = " \u{00d7} ";
const CLOSE_SLOT_BLANK: &str = "   ";
const CARD_DELETE_MIN_W: usize = 10;
const CARD_DELETE_RESERVE_W: usize = 22;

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
    if cw < CARD_DELETE_MIN_W {
        return false;
    }
    let reserve = cw >= CARD_DELETE_RESERVE_W;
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

#[allow(clippy::too_many_arguments)]
fn render_left_pane(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    left_focused: bool,
    panel_bg: Option<Color>,
    now_ms: u64,
    hit_map: &mut HitMap,
) -> (usize, usize) {
    if area.height == 0 || area.width == 0 {
        return (ctrl.tree_scroll, ctrl.agent_scroll);
    }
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
        let seam = (card_h == 1).then_some(panel_bg.unwrap_or(T::BLACK));
        let can_delete = r.kind == "session" || !e.hc_id.is_empty();
        let del_hovered = can_delete
            && matches!(
                ctrl.hover_delete.as_ref(),
                Some(DeleteTarget::LeftRow(k)) if k == &r.key
            );
        let card_y = area.y + *cur_y;
        let (drawn, has_delete) = if r.kind == "session" {
            let is_open = e.state == "open";
            let bg = T::surface_bg(is_sel, left_focused, is_hov, is_open, false);
            let gutter = T::box_gutter(r.digit, is_sel, is_hov, left_focused && in_tree, bg, seam);
            let sess_st = highest_status(
                e.status_counts
                    .iter()
                    .filter(|(_, cnt)| *cnt > 0)
                    .map(|(st, _)| st.as_str()),
            );
            let has_unseen = session_has_unseen(&e.session, &ctrl.snapshot);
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
                panel_bg,
                seam,
                2,
                limit_y,
            );
            (drawn, has_delete)
        } else {
            let bg = T::surface_bg(is_sel, left_focused, is_hov, e.is_open(), false);
            let gutter =
                T::box_gutter(r.digit, is_sel, is_hov, left_focused && !in_tree, bg, seam);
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
            let label = if e.section == "task" {
                e.title.as_str()
            } else if !e.app.is_empty() {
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
            let close_extra = if can_delete && (cw >= CARD_DELETE_RESERVE_W || row_hovered) {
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
                panel_bg,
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
                    T::span_styled("  ", None, panel_bg, false),
                    T::span_styled(" a ", Some(T::BASE), Some(T::GREEN), true),
                    T::span_styled("  new", Some(T::OV1), panel_bg, false),
                ],
                panel_bg,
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

    // Icon-only Agents/Inbox divider (`ICON_PROGRAMS`).
    if cur_y < area.height {
        let prog_focus = left_focused && !in_tree;
        let prog_col = if prog_focus {
            T::CYAN
        } else if !in_tree {
            T::TEXT
        } else {
            T::SURFACE2
        };
        let rule_col = if prog_focus { T::CYAN } else { T::SURFACE1 };
        let div_y = area.y + cur_y;
        hit_map.inbox_div_y = Some(div_y);
        draw_icon_rule(
            buf,
            area.x,
            div_y,
            area.width,
            Some(T::ICON_PROGRAMS),
            prog_col,
            !in_tree,
            rule_col,
            prog_focus,
            panel_bg,
            Vec::new(),
        );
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
                    T::span_styled("  ", None, panel_bg, false),
                    T::span_styled(T::ICON_CHECK, Some(T::GREEN), panel_bg, false),
                ],
                panel_bg,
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
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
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

struct StatusLine {
    spans: Vec<Span<'static>>,
    width_trim: u16,
    fill_bg: Option<Color>,
}

fn build_status_lines(
    row: &LeftRow,
    ctrl: &HubController,
    inner_w: usize,
    panel_bg: Option<Color>,
    now_ms: u64,
) -> Vec<StatusLine> {
    // Session panes already surface live statuses on each spatial tile; skip duplicate chips.
    if row.kind == "session" {
        return Vec::new();
    }

    let e = &row.entry;
    let mut out = Vec::new();
    let scol = T::state_color(&e.state);
    let (g, _) = T::state_glyph(&e.state, ctrl.anim_frame);
    let exit_v = if row.kind == "task" && e.state == "failed" {
        e.exit_code.map(|c| format!("exit {c}")).unwrap_or_default()
    } else {
        String::new()
    };
    let unseen = is_unseen_attention(e);
    let elapsed = is_elapsed_state(&e.state)
        .then(|| format_elapsed(e.status_since_ms, now_ms))
        .flatten();
    let mut st_segs = vec![T::span_styled(" ", None, panel_bg, false)];
    st_segs.extend(T::chip_spans(&g, &e.state, scol, &exit_v, "", None));
    if let Some(kind) = e.kind.as_deref()
        && !kind.is_empty()
        && kind != "task"
    {
        st_segs.push(T::span_styled(" ", None, panel_bg, false));
        st_segs.extend(T::chip_spans(T::ICON_CMD, kind, T::YELLOW, "", "", None));
    }
    if unseen && T::spans_width(&st_segs) + 2 <= inner_w {
        st_segs.push(T::span_styled(
            " ●",
            Some(attention_color(&e.state, ctrl.anim_frame)),
            panel_bg,
            true,
        ));
    }
    if let Some(ref dur) = elapsed
        && T::spans_width(&st_segs) + 1 + T::display_width(dur) <= inner_w
    {
        st_segs.push(T::span_styled(
            format!(" {dur}"),
            Some(if unseen { scol } else { T::OV1 }),
            panel_bg,
            unseen,
        ));
    }
    out.push(StatusLine {
        spans: st_segs,
        width_trim: 0,
        fill_bg: panel_bg,
    });

    let detail = if row.kind == "task" {
        e.title.as_str()
    } else if !e.msg.is_empty() {
        e.msg.as_str()
    } else if e.title != e.app {
        e.title.as_str()
    } else {
        ""
    };
    if !detail.is_empty() {
        out.push(StatusLine {
            spans: Vec::new(),
            width_trim: 0,
            fill_bg: panel_bg,
        });
        let cbg = T::blend(scol, 0.11);
        for wl in wrap_text(detail, inner_w.saturating_sub(4).max(8)) {
            out.push(StatusLine {
                spans: vec![
                    T::span_styled(" ", None, panel_bg, false),
                    T::span_styled("▎", Some(scol), Some(cbg), true),
                    T::span_styled(
                        format!(" {wl}"),
                        Some(T::TEXT),
                        Some(cbg),
                        e.state == "blocked",
                    ),
                ],
                width_trim: 1,
                fill_bg: Some(cbg),
            });
        }
    }

    if let Some(prog) = e.progress
        && matches!(e.state.as_str(), "working" | "blocked")
    {
        out.push(StatusLine {
            spans: Vec::new(),
            width_trim: 0,
            fill_bg: panel_bg,
        });
        let pct_txt = format!(" {prog}%");
        let bw = inner_w
            .saturating_sub(T::display_width(&pct_txt) + 3)
            .clamp(8, 28);
        let filled = ((prog.clamp(0, 100) as f64 / 100.0) * bw as f64).round() as usize;
        let filled = filled.min(bw);
        let bar_segs = vec![
            T::span_styled(" ", None, panel_bg, false),
            T::span_styled("━".repeat(filled), Some(scol), panel_bg, false),
            T::span_styled("━".repeat(bw - filled), Some(T::SURFACE1), panel_bg, false),
            T::span_styled(pct_txt, Some(scol), panel_bg, true),
        ];
        out.push(StatusLine {
            spans: bar_segs,
            width_trim: 0,
            fill_bg: panel_bg,
        });
    }

    let subs = sub_agents_for(e, &ctrl.snapshot);
    if !subs.is_empty() {
        out.push(StatusLine {
            spans: Vec::new(),
            width_trim: 0,
            fill_bg: panel_bg,
        });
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
                Some(p) if matches!(sub.state.as_str(), "working" | "blocked") => {
                    format!(" {p}%")
                }
                _ => String::new(),
            };
            let max_label = inner_w.saturating_sub(14 + pct_v.len()).clamp(8, 24);
            let mut segs = vec![
                T::span_styled(" ", None, panel_bg, false),
                T::span_styled(
                    if i + 1 == shown.len() { "╰ " } else { "├ " },
                    Some(T::SURFACE2),
                    panel_bg,
                    false,
                ),
                T::span_styled(sg, Some(sgc), panel_bg, false),
                T::span_styled(
                    T::truncate(raw_label, max_label),
                    Some(T::SUB1),
                    panel_bg,
                    false,
                ),
            ];
            if !pct_v.is_empty() {
                segs.push(T::span_styled(
                    pct_v,
                    Some(T::state_color(&sub.state)),
                    panel_bg,
                    true,
                ));
            }
            let sub_unseen = is_unseen_attention(sub);
            if sub_unseen && T::spans_width(&segs) + 2 <= inner_w {
                segs.push(T::span_styled(
                    " ●",
                    Some(attention_color(&sub.state, ctrl.anim_frame)),
                    panel_bg,
                    true,
                ));
            }
            if is_elapsed_state(&sub.state)
                && let Some(dur) = format_elapsed(sub.status_since_ms, now_ms)
                && T::spans_width(&segs) + 1 + T::display_width(&dur) <= inner_w
            {
                segs.push(T::span_styled(format!(" {dur}"), Some(T::OV0), panel_bg, false));
            }
            let mb = inner_w.saturating_sub(1 + T::spans_width(&segs));
            if !sub.msg.is_empty() && mb >= 3 {
                segs.push(T::span_styled(
                    format!(" {}", T::truncate(&sub.msg, mb)),
                    Some(T::OV1),
                    panel_bg,
                    false,
                ));
            }
            out.push(StatusLine {
                spans: segs,
                width_trim: 0,
                fill_bg: panel_bg,
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_right_details(
    buf: &mut Buffer,
    area: Rect,
    row: Option<&LeftRow>,
    ctrl: &HubController,
    panel_bg: Option<Color>,
    now_ms: u64,
    hit_map: &mut HitMap,
) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let Some(row) = row else {
        let msg = vec![
            T::span_styled(" a ", Some(T::BASE), Some(T::GREEN), true),
            T::span_styled("  new session", Some(T::OV0), panel_bg, false),
        ];
        let pad = (area.width as usize).saturating_sub(T::spans_width(&msg)) / 2;
        let mut line = vec![T::span_styled(" ".repeat(pad), None, panel_bg, false)];
        line.extend(msg);
        T::render_spans(
            buf,
            area.x,
            area.y + area.height / 2,
            area.width,
            line,
            panel_bg,
            None,
        );
        return;
    };

    let e = &row.entry;
    let is_sess = row.kind == "session";
    let sess_entry = find_session_entry(row, &ctrl.snapshot);
    let (machine, short) = split_session_display(&e.session);
    let inner_w = (area.width as usize).saturating_sub(2).max(4);

    // Compact footer: only CWD for sessions; CWD + clickable cross-session pill for inbox entries.
    let sess_chip: Vec<Span<'static>> = if !is_sess && !e.session.is_empty() {
        let lbl = T::truncate(
            if short.is_empty() { "session" } else { short },
            (inner_w / 3).max(4),
        );
        vec![T::span_styled(
            format!(" {lbl} "),
            Some(T::MAUVE),
            Some(T::blend(T::MAUVE, 0.16)),
            true,
        )]
    } else {
        Vec::new()
    };
    let sw = T::spans_width(&sess_chip);
    let cwd_raw = if !e.cwd.is_empty() {
        e.cwd.as_str()
    } else {
        sess_entry.map_or("", |s| s.cwd.as_str())
    };
    let cwd_budget = inner_w.saturating_sub(sw + 4);
    let cwd_segs = if !cwd_raw.is_empty() && cwd_budget >= 3 {
        vec![
            T::span_styled(
                format!("{}{}", T::ICON_FOLDER, T::icon_gap(T::ICON_FOLDER)),
                Some(T::PEACH),
                panel_bg,
                false,
            ),
            T::span_styled(
                T::short_cwd(cwd_raw, cwd_budget, machine.is_some()),
                Some(if is_sess { T::OV1 } else { T::SUB0 }),
                panel_bg,
                false,
            ),
        ]
    } else {
        Vec::new()
    };
    let cw = T::spans_width(&cwd_segs);
    let mut footer_segs = vec![T::span_styled(" ", None, panel_bg, false)];
    footer_segs.extend(cwd_segs);
    if sw > 0 {
        let gap = inner_w.saturating_sub(cw + sw).max(usize::from(cw > 0));
        footer_segs.push(T::span_styled(" ".repeat(gap), None, panel_bg, false));
        footer_segs.extend(sess_chip);
        let footer_y = area.bottom() - 1;
        let sx0 = area.x + 1 + cw as u16 + gap as u16;
        hit_map.session_chip = Some((footer_y, sx0, sx0 + sw as u16, e.session.clone()));
    }
    let footer_y = area.bottom() - 1;
    T::render_spans(
        buf,
        area.x,
        footer_y,
        area.width,
        footer_segs,
        panel_bg,
        None,
    );
    if area.height <= 1 {
        return;
    }

    // Subtle divider above footer.
    T::render_spans(
        buf,
        area.x,
        footer_y - 1,
        area.width,
        vec![T::span_styled(
            "─".repeat(area.width as usize),
            Some(T::SURFACE0),
            panel_bg,
            false,
        )],
        panel_bg,
        None,
    );

    let status_lines = build_status_lines(row, ctrl, inner_w, panel_bg, now_ms);
    let (tabs, panes_by_hc) = tabs_and_panes_for_row(row, &ctrl.snapshot);
    let detail_focus = ctrl.focus_col == FocusCol::Right;

    let tiles_min: u16 = if !tabs.is_empty() && area.height >= 5 {
        2
    } else {
        0
    };
    let want_status: u16 = if status_lines.is_empty() {
        0
    } else {
        1 + status_lines.len() as u16
    };
    let usable_h = area.height.saturating_sub(2);
    let tiles_avail = usable_h
        .saturating_sub(want_status)
        .max(tiles_min)
        .min(usable_h);

    let hover_delete_tile = match ctrl.hover_delete.as_ref() {
        Some(DeleteTarget::Tile(k)) => Some(k.as_str()),
        _ => None,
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
            highlight_hc_id: if is_sess { "" } else { &e.hc_id },
            panel_bg,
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
    if !status_lines.is_empty() && rem > 0 {
        let mut sy = area.y + tile_rows_used;
        let max_lines = if rem >= 2 {
            T::render_spans(
                buf,
                area.x,
                sy,
                area.width,
                vec![T::span_styled(
                    "─".repeat(area.width as usize),
                    Some(T::SURFACE0),
                    panel_bg,
                    false,
                )],
                panel_bg,
                None,
            );
            sy += 1;
            (rem - 1) as usize
        } else {
            1
        };
        for sl in status_lines.into_iter().take(max_lines) {
            let draw_w = area.width.saturating_sub(sl.width_trim);
            T::render_spans(
                buf,
                area.x,
                sy,
                draw_w,
                sl.spans,
                sl.fill_bg.or(panel_bg),
                None,
            );
            sy += 1;
        }
    }
}

fn render_footer(
    buf: &mut Buffer,
    y: u16,
    cols: u16,
    ctrl: &HubController,
    cur: Option<&LeftRow>,
    multi_host: bool,
    hit_map: &mut HitMap,
) {
    if y >= buf.area.bottom() || cols < 4 {
        return;
    }
    let actions = actions_for(cur, ctrl.focus_col, &ctrl.snapshot);
    let pos_txt = if ctrl.focus_col == FocusCol::Right && !hit_map.tiles.is_empty() {
        format!(
            "{}/{}",
            (ctrl.detail_sel_idx + 1).min(hit_map.tiles.len()),
            hit_map.tiles.len()
        )
    } else {
        let p_rows: Vec<&LeftRow> = ctrl
            .rows
            .iter()
            .filter(|r| r.pane == ctrl.focused_pane)
            .collect();
        if p_rows.is_empty() {
            String::new()
        } else {
            let idx = p_rows
                .iter()
                .position(|r| r.key == ctrl.selected_key)
                .unwrap_or(0);
            format!("{}/{}", idx + 1, p_rows.len())
        }
    };

    let mut right_segs: Vec<Span<'static>> = Vec::new();
    if !pos_txt.is_empty() {
        right_segs.push(T::span_fg(format!("{pos_txt}  "), T::OV0));
    }
    right_segs.push(T::span_fg("Esc ", T::OV0));
    let rw = T::spans_width(&right_segs);

    let iw = cols.saturating_sub(2) as usize;
    let host_hint: Vec<Span<'static>> = if multi_host && ctrl.focus_col == FocusCol::Middle {
        vec![
            T::span_styled(" [ ] ", Some(T::MAUVE), Some(T::SURFACE0), true),
            T::span_fg(" host  ", T::OV1),
        ]
    } else {
        Vec::new()
    };
    let host_hint_w = T::spans_width(&host_hint);
    let full_need: usize = host_hint_w
        + actions
            .iter()
            .map(|&b| T::spans_width(&T::button_spans(b, false, false)))
            .sum::<usize>()
        + actions.len().saturating_sub(1);
    let compact = full_need > iw.saturating_sub(rw + 1).max(1);

    let mut segs: Vec<Span<'static>> = Vec::new();
    let mut x = 1u16;
    if !compact && !host_hint.is_empty() && host_hint_w + rw + 6 <= iw {
        segs.extend(host_hint);
        x += host_hint_w as u16;
    }

    for (i, btn) in actions.into_iter().enumerate() {
        let bs = T::button_spans(btn, ctrl.hover_btn == btn.key, compact);
        let bw = T::spans_width(&bs);
        if T::spans_width(&segs) + usize::from(i > 0) + bw > iw.saturating_sub(rw) {
            break;
        }
        if i > 0 {
            segs.push(Span::raw(" "));
            x += 1;
        }
        hit_map.buttons.push((y, x, x + bw as u16, btn.key));
        segs.extend(bs);
        x += bw as u16;
    }

    let used = T::spans_width(&segs);
    if used + rw <= iw {
        segs.push(Span::raw(" ".repeat(iw - used - rw)));
        segs.extend(right_segs);
    }
    T::render_spans(buf, 1, y, cols.saturating_sub(2), segs, None, None);
}

fn draw_modal_frame(
    buf: &mut Buffer,
    rect: Rect,
    border_col: Color,
    header_spans: Vec<Span<'static>>,
    bottom_right_spans: Vec<Span<'static>>,
) {
    if rect.width < 4 || rect.height < 3 {
        return;
    }
    fill_rect_bg(buf, rect, T::TILE_BG);
    let inner = rect.width.saturating_sub(2) as usize;

    // Top border
    let mut top = vec![T::span_styled("╭", Some(border_col), Some(T::TILE_BG), false)];
    if !header_spans.is_empty() && inner >= T::spans_width(&header_spans) + 3 {
        top.push(T::span_styled("─ ", Some(border_col), Some(T::TILE_BG), false));
        top.extend(header_spans);
        top.push(T::span_styled(" ", None, Some(T::TILE_BG), false));
        let fill = inner.saturating_sub(T::spans_width(&top).saturating_sub(1));
        top.push(T::span_styled(
            "─".repeat(fill),
            Some(border_col),
            Some(T::TILE_BG),
            false,
        ));
    } else {
        top.push(T::span_styled(
            "─".repeat(inner),
            Some(border_col),
            Some(T::TILE_BG),
            false,
        ));
    }
    top.push(T::span_styled("╮", Some(border_col), Some(T::TILE_BG), false));
    T::render_spans(buf, rect.x, rect.y, rect.width, top, Some(T::TILE_BG), None);

    // Side rails
    for y in rect.y + 1..rect.bottom().saturating_sub(1) {
        T::render_spans(
            buf,
            rect.x,
            y,
            1,
            vec![T::span_styled("│", Some(border_col), Some(T::TILE_BG), false)],
            Some(T::TILE_BG),
            None,
        );
        T::render_spans(
            buf,
            rect.right() - 1,
            y,
            1,
            vec![T::span_styled("│", Some(border_col), Some(T::TILE_BG), false)],
            Some(T::TILE_BG),
            None,
        );
    }

    // Bottom border
    let bot_y = rect.bottom() - 1;
    let br_w = T::spans_width(&bottom_right_spans);
    let mut bot = vec![T::span_styled("╰", Some(border_col), Some(T::TILE_BG), false)];
    if br_w > 0 && br_w + 3 <= inner {
        let fill = inner.saturating_sub(br_w + 2);
        bot.push(T::span_styled(
            "─".repeat(fill),
            Some(border_col),
            Some(T::TILE_BG),
            false,
        ));
        bot.push(T::span_styled(" ", None, Some(T::TILE_BG), false));
        bot.extend(bottom_right_spans);
        bot.push(T::span_styled(" ─", Some(border_col), Some(T::TILE_BG), false));
    } else {
        bot.push(T::span_styled(
            "─".repeat(inner),
            Some(border_col),
            Some(T::TILE_BG),
            false,
        ));
    }
    bot.push(T::span_styled("╯", Some(border_col), Some(T::TILE_BG), false));
    T::render_spans(buf, rect.x, bot_y, rect.width, bot, Some(T::TILE_BG), None);
}

fn render_prompt_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    pr: &PromptState,
    multi_host: bool,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    dim_buffer(buf, area);

    let (accent, icon, ok_lbl, ph) = match pr.kind {
        PromptKind::New => (T::GREEN, T::ICON_PLUS, "create", "blank = random name"),
        PromptKind::Rename => (T::MAUVE, T::ICON_EDIT, "save", "session name"),
    };
    let ring = if pr.error.is_empty() { accent } else { T::RED };

    let mw = area.width.saturating_sub(4).clamp(24, 52).min(area.width);
    let mh: u16 = if area.height >= 7 { 5 } else { 3.min(area.height) };
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    // Header: icon (+ remote/multi-host badge if helpful)
    let mut header = vec![T::span_styled(icon, Some(accent), Some(T::TILE_BG), true)];
    if multi_host || pr.machine.is_some() {
        let host = pr.machine.as_deref().unwrap_or("local");
        let (hi, hc) = host_visual(pr.machine.is_none(), false);
        header.push(T::span_styled(
            format!(" {hi}{}", T::icon_gap(hi)),
            Some(hc),
            Some(T::TILE_BG),
            false,
        ));
        header.push(T::span_styled(
            T::truncate(host, 14),
            Some(T::SUB1),
            Some(T::TILE_BG),
            false,
        ));
    }

    let b_ok = ActionBtn {
        key: "↵",
        label: ok_lbl,
        color: accent,
        primary: true,
    };
    let b_no = ActionBtn {
        key: "esc",
        label: "",
        color: T::OV1,
        primary: false,
    };
    let ok_s = T::button_spans(b_ok, ctrl.hover_btn == "↵", mw < 34);
    let no_s = T::button_spans(b_no, ctrl.hover_btn == "esc", true);
    let ok_w = T::spans_width(&ok_s);
    let no_w = T::spans_width(&no_s);

    let mut btns = ok_s;
    btns.push(T::span_styled(" ", None, Some(T::TILE_BG), false));
    btns.extend(no_s);
    let btns_w = T::spans_width(&btns);

    draw_modal_frame(buf, modal, ring, header, btns);

    let bot_y = modal.bottom() - 1;
    let inner = modal.width.saturating_sub(2) as usize;
    if btns_w + 3 <= inner {
        let ok_x = modal.x + 1 + (inner - btns_w - 2) as u16 + 1;
        hit_map.buttons.push((bot_y, ok_x, ok_x + ok_w as u16, "↵"));
        hit_map.buttons.push((
            bot_y,
            ok_x + ok_w as u16 + 1,
            ok_x + ok_w as u16 + 1 + no_w as u16,
            "esc",
        ));
    }

    // Inline error line when tall enough (mh >= 5)
    let field_y = if mh >= 5 { modal.y + 2 } else { modal.y + 1 };
    if mh >= 5 && !pr.error.is_empty() {
        let err_max = (modal.width as usize).saturating_sub(8).max(4);
        T::render_spans(
            buf,
            modal.x + 2,
            modal.y + 1,
            modal.width.saturating_sub(4),
            vec![
                T::span_styled(T::ICON_ERR, Some(T::RED), Some(T::TILE_BG), false),
                T::span_styled(
                    format!("{}{}", T::icon_gap(T::ICON_ERR), T::truncate(&pr.error, err_max)),
                    Some(T::RED),
                    Some(T::TILE_BG),
                    true,
                ),
            ],
            Some(T::TILE_BG),
            None,
        );
    }

    // Input box on T::BASE
    let field_x = modal.x + 2;
    let field_w = modal.width.saturating_sub(4).max(4);
    let tb = (field_w as usize).saturating_sub(2).max(1);
    let (before, after) = ctrl.split_prompt_at_cursor();
    let full = format!("{before}{after}");

    let mut field = vec![T::span_styled(" ", None, Some(T::BASE), false)];
    let mut cur_off = 0usize;
    if full.is_empty() {
        field.push(T::span_styled(
            T::truncate(ph, tb),
            Some(T::OV0),
            Some(T::BASE),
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
        field.push(T::span_styled(vis, Some(T::TEXT), Some(T::BASE), true));
    }
    T::render_spans(buf, field_x, field_y, field_w, field, Some(T::BASE), None);

    let cx = (field_x + 1 + cur_off as u16).min(field_x + field_w.saturating_sub(1));
    Some((cx, field_y))
}

fn render_confirm_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    cf: &ConfirmState,
    hit_map: &mut HitMap,
) {
    dim_buffer(buf, area);

    let mw = area.width.saturating_sub(4).clamp(26, 48).min(area.width);
    let mh: u16 = if area.height >= 7 { 5 } else { 3.min(area.height) };
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);
    hit_map.modal_rect = Some(modal);

    let header = vec![
        T::span_styled(T::ICON_WARN, Some(T::RED), Some(T::TILE_BG), true),
        T::span_styled(
            format!("{}{}", T::icon_gap(T::ICON_WARN), cf.label),
            Some(T::RED),
            Some(T::TILE_BG),
            true,
        ),
    ];
    draw_modal_frame(buf, modal, T::RED, header, Vec::new());

    let b_y = ActionBtn {
        key: "y",
        label: "",
        color: T::RED,
        primary: true,
    };
    let b_n = ActionBtn {
        key: "n",
        label: "",
        color: T::OV1,
        primary: false,
    };
    let ys = T::button_spans(b_y, ctrl.hover_btn == "y", true);
    let ns = T::button_spans(b_n, ctrl.hover_btn == "n", true);
    let yw = T::spans_width(&ys);
    let nw = T::spans_width(&ns);
    let rw = yw + 1 + nw;

    let row_y = modal.y + mh / 2;
    let content_x = modal.x + 2;
    let content_w = modal.width.saturating_sub(4);
    let cw = content_w as usize;
    let target_budget = cw.saturating_sub(rw + 2).max(4);
    let target = T::truncate(&cf.target_name, target_budget);
    let tw = T::display_width(&target);
    let gap = cw.saturating_sub(tw + rw).max(1);

    let mut line = vec![
        T::span_styled(target, Some(T::TEXT), Some(T::TILE_BG), true),
        T::span_styled(" ".repeat(gap), None, Some(T::TILE_BG), false),
    ];
    let yx = content_x + (tw + gap) as u16;
    hit_map.buttons.push((row_y, yx, yx + yw as u16, "y"));
    hit_map.buttons.push((
        row_y,
        yx + yw as u16 + 1,
        yx + yw as u16 + 1 + nw as u16,
        "n",
    ));
    line.extend(ys);
    line.push(T::span_styled(" ", None, Some(T::TILE_BG), false));
    line.extend(ns);
    T::render_spans(
        buf,
        content_x,
        row_y,
        content_w,
        line,
        Some(T::TILE_BG),
        None,
    );
}

fn render_toast(buf: &mut Buffer, cols: u16, y: u16, note: &str, is_error: bool) {
    let joined = note.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = T::ensure_pua_spacing(&joined);
    if clean.is_empty() || cols < 12 || y >= buf.area.bottom() {
        return;
    }
    let col = if is_error { T::RED } else { T::CYAN };
    let bg = T::blend(col, 0.22);
    let max_txt = ((cols as usize) / 2).clamp(8, 44).min((cols as usize).saturating_sub(5));
    let txt = T::truncate(&clean, max_txt);
    let segs = vec![
        T::span_styled("▎", Some(col), Some(bg), true),
        T::span_styled(format!(" {txt} "), Some(T::TEXT), Some(bg), true),
    ];
    let w = T::spans_width(&segs) as u16;
    let x = cols.saturating_sub(1 + w);
    T::render_spans(buf, x, y, w, segs, Some(bg), None);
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
    let inner_w = cols.saturating_sub(2).max(1);
    let show_split = (cols as usize) >= SPLIT_MIN_COLS;
    let left_w = if show_split {
        (((inner_w as usize) * 35) / 100).clamp(24, 42) as u16
    } else {
        inner_w
    };
    let right_x = 1 + left_w + 2;
    let right_w = if show_split {
        inner_w.saturating_sub(left_w + 2)
    } else {
        0
    };
    let panel_h = rows.saturating_sub(2).max(1);
    let left_rect = Rect::new(1, 0, left_w, panel_h);
    fill_rect_bg(buf, left_rect, T::BASE);

    let in_tree = focused_pane == HUB_VIEW_TREE;
    draw_icon_rule(
        buf,
        1,
        0,
        left_w,
        Some(T::ICON_SESSIONS),
        if in_tree { T::CYAN } else { T::SURFACE2 },
        in_tree,
        T::CYAN,
        true,
        Some(T::BASE),
        Vec::new(),
    );
    if right_w > 0 {
        draw_icon_rule(
            buf,
            right_x,
            0,
            right_w,
            None,
            T::SURFACE1,
            false,
            T::SURFACE1,
            false,
            None,
            Vec::new(),
        );
    }

    let shimmer = T::pulse_wave(frame, 30);
    let skel_bg = T::mix_rgb(T::TILE_BG, T::SURFACE0, shimmer * 0.75);
    if rows >= 3 {
        T::render_spans(
            buf,
            2,
            1,
            left_w.saturating_sub(2),
            vec![T::span_styled(
                format!(" {} ", T::spinner_glyph(frame)),
                Some(T::CYAN),
                Some(T::BASE),
                true,
            )],
            Some(T::BASE),
            None,
        );
    }
    let bar_w = left_w.saturating_sub(4).max(2);
    for i in 0..3u16 {
        let sy = 3 + i * 2;
        if sy >= panel_h {
            break;
        }
        let w = (bar_w as usize * (85 - (i as usize) * 14) / 100).max(4) as u16;
        T::render_spans(buf, 2, sy, w, Vec::new(), Some(skel_bg), None);
    }
    if right_w > 4 {
        let rw = right_w.saturating_sub(4);
        for i in 0..2u16 {
            let sy = 2 + i * 4;
            if sy + 2 >= panel_h {
                break;
            }
            for dy in 0..2 {
                T::render_spans(buf, right_x + 2, sy + dy, rw, Vec::new(), Some(skel_bg), None);
            }
        }
    }

    FrameLayout {
        hit_map,
        tree_scroll: 0,
        agent_scroll: 0,
        cursor_xy: None,
    }
}

pub fn render_frame(buf: &mut Buffer, area: Rect, ctrl: &HubController) -> FrameLayout {
    render_frame_at(buf, area, ctrl, now_epoch_ms())
}

fn render_frame_at(buf: &mut Buffer, area: Rect, ctrl: &HubController, now_ms: u64) -> FrameLayout {
    if ctrl.mode == Mode::Peek
        && let Some(peek) = ctrl.peek.as_ref()
    {
        return crate::hub::peek::render_peek_frame(buf, area, ctrl, peek);
    }

    let cols = area.width.max(8);
    let term_rows = area.height.max(HUB_MIN_ROWS);
    let mut hit_map = HitMap::default();

    let owned_machines;
    let machines: &[MachineItem] = if ctrl.machines.is_empty() {
        owned_machines = build_machine_items(&ctrl.snapshot);
        &owned_machines
    } else {
        &ctrl.machines
    };
    let multi_host = machines.len() > 1;
    let show_host_bar = multi_host && term_rows >= 6;
    let counts = snapshot_counts(&ctrl.snapshot);

    if show_host_bar {
        render_host_bar(buf, cols, machines, ctrl, counts, &mut hit_map);
    }

    let panel_y: u16 = if show_host_bar { 2 } else { 0 };
    let footer_y = term_rows - 1;
    let footer_gap: u16 = u16::from(term_rows.saturating_sub(panel_y) >= 6);
    let panel_h = footer_y.saturating_sub(panel_y + footer_gap).max(1);

    let inner_w = cols.saturating_sub(2).max(1);
    let show_split = (cols as usize) >= SPLIT_MIN_COLS;
    let (left_x, left_w, right_x, right_w) = if show_split {
        let lw = (((inner_w as usize) * 35) / 100).clamp(24, 42) as u16;
        let gutter = 2u16;
        let rw = inner_w.saturating_sub(lw + gutter);
        (1u16, lw, 1 + lw + gutter, rw)
    } else {
        (1u16, inner_w, 0u16, 0u16)
    };

    hit_map.body_y0 = panel_y;
    hit_map.body_y1 = panel_y + panel_h;
    hit_map.left_x0 = left_x;
    hit_map.left_x1 = left_x + left_w;
    hit_map.left_panel = Rect::new(left_x, panel_y, left_w, panel_h);
    if right_w > 0 {
        hit_map.right_x0 = right_x;
        hit_map.right_x1 = right_x + right_w;
        hit_map.right_panel = Rect::new(right_x, panel_y, right_w, panel_h);
    }

    let normal = ctrl.mode == Mode::Normal;
    let left_focused = normal && (ctrl.focus_col == FocusCol::Middle || right_w == 0);
    let right_focused = normal && ctrl.focus_col == FocusCol::Right && right_w > 0;
    let left_bg = left_focused.then_some(T::BASE);
    let right_bg = right_focused.then_some(T::BASE);

    if let Some(bg) = left_bg {
        fill_rect_bg(buf, hit_map.left_panel, bg);
    }
    if let Some(bg) = right_bg {
        fill_rect_bg(buf, hit_map.right_panel, bg);
    }

    let in_tree = ctrl.focused_pane == HUB_VIEW_TREE;
    let sess_focus = left_focused && in_tree;
    let sess_icon_col = if sess_focus {
        T::CYAN
    } else if in_tree {
        T::TEXT
    } else {
        T::SURFACE2
    };
    let left_rule_col = if sess_focus { T::CYAN } else { T::SURFACE1 };
    let single_host_alerts = if !show_host_bar {
        live_alert_spans(
            counts.0,
            counts.1,
            counts.2,
            ctrl.anim_frame,
            false,
            if right_w > 0 { right_bg } else { left_bg },
        )
    } else {
        Vec::new()
    };

    draw_icon_rule(
        buf,
        left_x,
        panel_y,
        left_w,
        Some(T::ICON_SESSIONS),
        sess_icon_col,
        in_tree,
        left_rule_col,
        sess_focus,
        left_bg,
        if right_w == 0 {
            single_host_alerts.clone()
        } else {
            Vec::new()
        },
    );

    let body_y = panel_y + 1;
    let body_h = panel_h.saturating_sub(1);
    let (t_scr, a_scr) = render_left_pane(
        buf,
        Rect::new(left_x, body_y, left_w, body_h),
        ctrl,
        left_focused,
        left_bg,
        now_ms,
        &mut hit_map,
    );

    let cur = ctrl.current_row();
    if right_w > 0 {
        let right_rule_col = if right_focused { T::CYAN } else { T::SURFACE1 };
        draw_icon_rule(
            buf,
            right_x,
            panel_y,
            right_w,
            None,
            right_rule_col,
            false,
            right_rule_col,
            right_focused,
            right_bg,
            single_host_alerts,
        );
        render_right_details(
            buf,
            Rect::new(right_x, body_y, right_w, body_h),
            cur,
            ctrl,
            right_bg,
            now_ms,
            &mut hit_map,
        );
    }

    render_footer(buf, footer_y, cols, ctrl, cur, multi_host, &mut hit_map);

    // Floating modal overlay (Prompt / ConfirmRm) or top-right Toast.
    let cursor_xy = if ctrl.mode == Mode::Prompt
        && let Some(pr) = ctrl.prompt.as_ref()
    {
        hit_map.buttons.clear();
        render_prompt_modal(buf, area, ctrl, pr, multi_host, &mut hit_map)
    } else if ctrl.mode == Mode::ConfirmRm
        && let Some(cf) = ctrl.confirm.as_ref()
    {
        hit_map.buttons.clear();
        render_confirm_modal(buf, area, ctrl, cf, &mut hit_map);
        None
    } else {
        let (note, is_err) = if !ctrl.snapshot.error.is_empty() {
            (ctrl.snapshot.error.as_str(), true)
        } else {
            let lower = ctrl.status_note.to_ascii_lowercase();
            let err = lower.contains("error")
                || lower.contains("failed")
                || lower.contains("offline");
            (ctrl.status_note.as_str(), err)
        };
        if !note.is_empty() {
            let toast_y = if show_host_bar { 1 } else { 0 };
            render_toast(buf, cols, toast_y, note, is_err);
        }
        None
    };

    FrameLayout {
        hit_map,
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

        let snap = SnapshotMessage {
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
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
            current_session: "dev".into(),
        };

        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 120, 26);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms);

        // Single-host snapshot collapses the top host strip completely!
        assert_eq!(layout.hit_map.body_y0, 0);
        assert!(layout.hit_map.host_pills.is_empty());

        let text = buf_text(&buf, area);
        assert!(text.contains("3m"), "expected 3m elapsed in:\n{text}");
        assert!(
            text.contains("12s"),
            "expected 12s sub-agent elapsed in:\n{text}"
        );
        assert!(text.contains("1h"), "expected 1h elapsed in:\n{text}");

        // Verify the unseen green dot renders bold in the detail pane for the selected done entry.
        let mut found_green_unseen_dot = false;
        for y in layout.hit_map.body_y0..layout.hit_map.body_y1 {
            for x in layout.hit_map.right_x0..layout.hit_map.right_x1 {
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
        let _ = render_frame_at(&mut narrow_buf, narrow, &ctrl, now_ms);
    }

    #[test]
    fn idle_entry_suppresses_elapsed_and_unseen_dot() {
        let now_ms = 1_700_000_000_000u64;
        let snap = SnapshotMessage {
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
            shown: true,
            view: Some(HUB_VIEW_INBOX.into()),
            current_session: "dev".into(),
        };
        let mut ctrl = HubController::new(HUB_VIEW_INBOX);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 100, 20);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms);
        let text = buf_text(&buf, area);
        assert!(
            !text.contains("45s"),
            "idle entry must not show elapsed:\n{text}"
        );
        let left_area = Rect::new(
            layout.hit_map.left_x0,
            layout.hit_map.body_y0,
            layout.hit_map.left_x1 - layout.hit_map.left_x0,
            layout.hit_map.body_y1 - layout.hit_map.body_y0,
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
    fn multi_host_shows_top_host_strip_and_floating_modals_record_rect() {
        let now_ms = 1_700_000_000_000u64;
        let snap = SnapshotMessage {
            entries: vec![
                StatusEntry {
                    key: "session:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "dev".into(),
                    cwd: "/tmp/proj".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:prod".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:prod".into(),
                    cwd: "/srv/app".into(),
                    ..Default::default()
                },
            ],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: vec![("vps".into(), "connected".into())],
            error: String::new(),
            shown: true,
            view: Some(HUB_VIEW_TREE.into()),
            current_session: "dev".into(),
        };
        let mut ctrl = HubController::new(HUB_VIEW_TREE);
        ctrl.apply_snapshot(snap);

        let area = Rect::new(0, 0, 100, 24);
        let mut buf = Buffer::empty(area);
        let layout = render_frame_at(&mut buf, area, &ctrl, now_ms);
        assert_eq!(layout.hit_map.body_y0, 2);
        assert!(
            layout
                .hit_map
                .host_pills
                .iter()
                .any(|h| h.kind == HostHitKind::Prev)
        );
        assert!(
            layout
                .hit_map
                .host_pills
                .iter()
                .any(|h| h.kind == HostHitKind::Machine("vps".into()))
        );
        assert!(
            layout
                .hit_map
                .host_pills
                .iter()
                .any(|h| h.kind == HostHitKind::Next)
        );
        // Focused left card uses BASE backdrop while unfocused right card stays transparent.
        assert_eq!(buf[(layout.hit_map.left_x0, 2)].bg, T::BASE);
        assert_eq!(buf[(layout.hit_map.right_x0, 2)].bg, Color::Reset);

        // Prompt modal opens centered and exposes modal_rect + cursor_xy + clickable buttons.
        assert!(ctrl.handle_char('n'));
        let mut modal_buf = Buffer::empty(area);
        let modal_layout = render_frame_at(&mut modal_buf, area, &ctrl, now_ms);
        assert!(modal_layout.hit_map.modal_rect.is_some());
        assert!(modal_layout.cursor_xy.is_some());
        assert!(modal_layout.hit_map.buttons.iter().any(|b| b.3 == "↵"));
        assert!(modal_layout.hit_map.buttons.iter().any(|b| b.3 == "esc"));
    }
}
