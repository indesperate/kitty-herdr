use crate::hub::model::{
    ConfirmState, FocusCol, FrameColors, HUB_MIN_ROWS, HitMap, LeftRow, MACHINE_LOCAL, MachineItem,
    Mode, PromptKind, PromptState, RAIL_MIN_COLS, SPLIT_MIN_COLS, actions_for, build_machine_items,
    find_session_entry, frame_colors, highest_status, host_visual, snapshot_counts, sub_agents_for,
    tabs_and_panes_for_row,
};
use crate::hub::state::HubController;
use crate::hub::tiles::{TileRenderParams, render_tabs_tiles};
use crate::protocol::{HUB_VIEW_INBOX, HUB_VIEW_TREE, split_session_display};
use crate::theme::{self as T, ActionBtn};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

pub struct FrameLayout {
    pub hit_map: HitMap,
    pub rail_scroll: usize,
    pub tree_scroll: usize,
    pub agent_scroll: usize,
    pub cursor_xy: Option<(u16, u16)>,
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

#[allow(clippy::too_many_arguments)]
fn icon_rule_spans(
    width: usize,
    x0: u16,
    icon: &'static str,
    icon_col: Color,
    icon_bold: bool,
    rule_col: Color,
    target: &str,
    extra: Vec<Span<'static>>,
    hit_map: &mut HitMap,
) -> Vec<Span<'static>> {
    let iw = T::display_width(icon);
    if width < 3 + iw {
        return vec![T::span_fg("─".repeat(width), rule_col)];
    }
    hit_map
        .top_tabs
        .push((0, x0 + 2, x0 + 2 + iw as u16, target.to_owned()));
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
    hit_map: &mut HitMap,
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
            1,
            T::ICON_REMOTE,
            mach_col,
            fc.f_rail,
            fc.h_rail,
            "rail",
            Vec::new(),
            hit_map,
        ));
        line.push(T::span_fg("┬", fc.sep_r));
        line.extend(icon_rule_spans(
            left_w as usize,
            2 + rail_w,
            T::ICON_SESSIONS,
            sess_col,
            in_tree,
            fc.h_mid,
            HUB_VIEW_TREE,
            Vec::new(),
            hit_map,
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
            1,
            T::ICON_SESSIONS,
            sess_col,
            in_tree,
            fc.h_mid,
            HUB_VIEW_TREE,
            extra,
            hit_map,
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
            hit_map
                .top_tabs
                .push((0, 3, 3 + iw as u16, HUB_VIEW_TREE.to_owned()));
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

fn render_bottom_border(buf: &mut Buffer, y: u16, cols: u16, note: &str, is_error: bool) {
    let inner = cols.saturating_sub(2) as usize;
    let joined = note.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = T::ensure_pua_spacing(&joined);
    if clean.is_empty() || inner < 6 {
        T::render_spans(
            buf,
            0,
            y,
            cols,
            vec![T::span_fg(format!("╰{}╯", "─".repeat(inner)), T::BORDER)],
            None,
            None,
        );
        return;
    }
    let mut segs = vec![
        T::span_fg("╰─ ", T::BORDER),
        T::span_styled(
            T::truncate(&clean, inner.saturating_sub(4).max(2)),
            Some(if is_error { T::RED } else { T::SUB1 }),
            None,
            is_error,
        ),
        Span::raw(" "),
    ];
    let fill = (cols as usize).saturating_sub(T::spans_width(&segs) + 1);
    segs.push(T::span_fg("─".repeat(fill), T::BORDER));
    segs.push(T::span_fg("╯", T::BORDER));
    T::render_spans(buf, 0, y, cols, segs, None, None);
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
        let is_hov = ctrl.hover_rail.as_deref() == Some(m.key.as_str()) && !is_sel;
        let offline = !matches!(m.state.as_str(), "connected" | "connecting");
        let (icon, icon_col) = host_visual(m.key == MACHINE_LOCAL, offline);
        let bg = T::surface_bg(is_sel, rail_focus, is_hov, false, offline);
        let gutter = T::box_gutter(digit, is_sel, is_hov, rail_focus, bg, seam);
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
        let drawn = draw_surface_card(
            buf,
            area.x,
            area.y + cur_y,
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
            hit_map
                .rail_rows
                .insert(area.y + cur_y + off as u16, m.key.clone());
        }
        cur_y += drawn as u16;
    }
    r_scr
}

fn render_left_pane(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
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

    let draw_row_card = |buf: &mut Buffer,
                         cur_y: &mut u16,
                         row_idx: usize,
                         r: &LeftRow,
                         card_h: usize,
                         limit_y: u16,
                         hit_map: &mut HitMap| {
        let e = &r.entry;
        let is_sel = r.key == ctrl.selected_key;
        let is_hov = r.key == ctrl.hover_left && !is_sel;
        let seam = (card_h == 1).then_some(T::BLACK);
        let drawn = if r.kind == "session" {
            let is_open = e.state == "open";
            let bg = T::surface_bg(is_sel, left_active, is_hov, is_open, false);
            let gutter = T::box_gutter(r.digit, is_sel, is_hov, left_active && in_tree, bg, seam);
            let sess_st = highest_status(
                e.status_counts
                    .iter()
                    .filter(|(_, cnt)| *cnt > 0)
                    .map(|(st, _)| st.as_str()),
            );
            let badge = summary_icon_span(sess_st, bg, ctrl.anim_frame, seam)
                .map(|seg| vec![seg, T::span_full(" ", None, Some(bg), false, seam)])
                .unwrap_or_default();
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
            draw_surface_card(
                buf,
                area.x,
                area.y + *cur_y,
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
            )
        } else {
            let bg = T::surface_bg(is_sel, left_active, is_hov, e.is_open(), false);
            let gutter = T::box_gutter(r.digit, is_sel, is_hov, left_active && !in_tree, bg, seam);
            let (g, gc) = T::state_glyph(&e.state, ctrl.anim_frame);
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
                false,
                seam,
            ));
            prefix.push(T::span_full(
                format!("{pi}{}", T::icon_gap(pi)),
                Some(pc),
                Some(bg),
                false,
                seam,
            ));
            draw_surface_card(
                buf,
                area.x,
                area.y + *cur_y,
                area.width,
                card_h,
                prefix,
                label,
                if e.is_open() || is_sel {
                    T::TEXT
                } else {
                    T::OV1
                },
                e.is_open() || is_sel,
                Vec::new(),
                bg,
                seam,
                1,
                limit_y,
            )
        };
        for off in 0..drawn {
            hit_map
                .left_rows
                .insert(area.y + *cur_y + off as u16, row_idx);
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
        hit_map.top_tabs.push((
            div_y,
            hit_map.left_x0 + 2,
            hit_map.left_x0 + 2 + T::display_width(T::ICON_PROGRAMS) as u16,
            HUB_VIEW_INBOX.to_owned(),
        ));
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

fn build_status_lines(row: &LeftRow, ctrl: &HubController, inner_w: usize) -> Vec<StatusLine> {
    let e = &row.entry;
    let mut out = Vec::new();
    if row.kind == "session" {
        let active: Vec<(&str, usize)> = e
            .status_counts
            .iter()
            .filter(|(s, c)| s != "idle" && *c > 0)
            .map(|(s, c)| (s.as_str(), *c))
            .collect();
        if !active.is_empty() {
            let mut pills = vec![Span::raw(" ")];
            for (i, (s, c)) in active.into_iter().enumerate() {
                if i > 0 {
                    pills.push(Span::raw(" "));
                }
                let (g, _) = T::state_glyph(s, ctrl.anim_frame);
                pills.extend(T::chip_spans(
                    &g,
                    &format!("{c} {s}"),
                    T::state_color(s),
                    "",
                    "",
                    None,
                ));
            }
            out.push(StatusLine {
                spans: pills,
                width_trim: 0,
                fill_bg: None,
            });
        }
        return out;
    }

    let scol = T::state_color(&e.state);
    let (g, _) = T::state_glyph(&e.state, ctrl.anim_frame);
    let exit_v = if row.kind == "task" && e.state == "failed" {
        e.exit_code.map(|c| format!("exit {c}")).unwrap_or_default()
    } else {
        String::new()
    };
    let mut st_segs = vec![Span::raw(" ")];
    st_segs.extend(T::chip_spans(&g, &e.state, scol, &exit_v, "", None));
    if let Some(kind) = e.kind.as_deref()
        && !kind.is_empty()
        && kind != "task"
    {
        st_segs.push(Span::raw(" "));
        st_segs.extend(T::chip_spans(T::ICON_CMD, kind, T::YELLOW, "", "", None));
    }
    out.push(StatusLine {
        spans: st_segs,
        width_trim: 0,
        fill_bg: None,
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
            fill_bg: None,
        });
        let cbg = T::blend(scol, 0.11);
        for wl in wrap_text(detail, inner_w.saturating_sub(4).max(8)) {
            out.push(StatusLine {
                spans: vec![
                    Span::raw(" "),
                    T::span_styled("▎", Some(scol), Some(cbg), false),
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
            fill_bg: None,
        });
        let pct = T::chip_spans(&g, &format!("{prog}%"), scol, "", "", None);
        let bw = inner_w
            .saturating_sub(T::spans_width(&pct) + 2)
            .clamp(8, 28);
        let filled = ((prog.clamp(0, 100) as f64 / 100.0) * bw as f64).round() as usize;
        let filled = filled.min(bw);
        let mut bar_segs = vec![
            Span::raw(" "),
            T::span_fg("━".repeat(filled), scol),
            T::span_fg("━".repeat(bw - filled), T::SURFACE1),
            Span::raw(" "),
        ];
        bar_segs.extend(pct);
        out.push(StatusLine {
            spans: bar_segs,
            width_trim: 0,
            fill_bg: None,
        });
    }

    let subs = sub_agents_for(e, &ctrl.snapshot);
    if !subs.is_empty() {
        out.push(StatusLine {
            spans: Vec::new(),
            width_trim: 0,
            fill_bg: None,
        });
        let shown = &subs[..subs.len().min(4)];
        for (i, sub) in shown.iter().enumerate() {
            let (sg, _) = T::state_glyph(&sub.state, ctrl.anim_frame);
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
                Some(p) if matches!(sub.state.as_str(), "working" | "blocked") => format!("{p}%"),
                _ => String::new(),
            };
            let pct_reserve = if pct_v.is_empty() { 0 } else { pct_v.len() + 2 };
            let base_lbl = if !sub.msg.is_empty() {
                inner_w.saturating_sub(16).min(24)
            } else {
                inner_w.saturating_sub(7)
            };
            let max_label = base_lbl.saturating_sub(pct_reserve).max(8);
            let chip = T::chip_spans(
                &sg,
                &T::truncate(raw_label, max_label),
                T::state_color(&sub.state),
                &pct_v,
                "",
                None,
            );
            let mb = inner_w.saturating_sub(4 + T::spans_width(&chip));
            let mut segs = vec![
                Span::raw(" "),
                T::span_fg(if i + 1 == shown.len() { "╰ " } else { "├ " }, T::SURFACE2),
            ];
            segs.extend(chip);
            if !sub.msg.is_empty() && mb >= 3 {
                segs.push(T::span_fg(
                    format!(" {}", T::truncate(&sub.msg, mb)),
                    T::SUB0,
                ));
            }
            out.push(StatusLine {
                spans: segs,
                width_trim: 0,
                fill_bg: None,
            });
        }
    }
    out
}

fn render_right_details(
    buf: &mut Buffer,
    area: Rect,
    row: Option<&LeftRow>,
    ctrl: &HubController,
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
    let is_sess = row.kind == "session";
    let sess_entry = find_session_entry(row, &ctrl.snapshot);
    let is_open = if is_sess {
        e.state == "open"
    } else if let Some(se) = sess_entry {
        se.state == "open"
    } else {
        e.is_open()
    };
    let (machine, short) = split_session_display(&e.session);
    let host = machine.unwrap_or("local");
    let (host_icon, host_col) = host_visual(machine.is_none(), false);
    let inner_w = (area.width as usize).saturating_sub(2).max(4);

    let sess_chip = T::chip_spans(
        if is_open { "● " } else { "○ " },
        &T::truncate(
            if short.is_empty() { "session" } else { short },
            (inner_w / 2).max(4),
        ),
        if is_open { T::GREEN } else { T::OV1 },
        host,
        host_icon,
        Some(host_col),
    );
    let sw = T::spans_width(&sess_chip);
    let cwd_raw = if !e.cwd.is_empty() {
        e.cwd.as_str()
    } else {
        sess_entry.map_or("", |s| s.cwd.as_str())
    };
    let cwd_budget = inner_w.saturating_sub(sw + 6);
    let cwd_chip = if !cwd_raw.is_empty() && cwd_budget >= 3 {
        T::chip_spans(
            T::ICON_FOLDER,
            &T::short_cwd(cwd_raw, cwd_budget, machine.is_some()),
            T::PEACH,
            "",
            "",
            None,
        )
    } else {
        Vec::new()
    };
    let cw = T::spans_width(&cwd_chip);
    let gap = inner_w.saturating_sub(cw + sw).max(usize::from(cw > 0));
    let mut footer_segs = vec![Span::raw(" ")];
    footer_segs.extend(cwd_chip);
    footer_segs.push(Span::raw(" ".repeat(gap)));
    footer_segs.extend(sess_chip);
    footer_segs.push(Span::raw(" "));

    let footer_y = area.bottom() - 1;
    T::render_spans(buf, area.x, footer_y, area.width, footer_segs, None, None);
    if !is_sess && !e.session.is_empty() {
        let sx0 = area.x + 1 + cw as u16 + gap as u16;
        hit_map.session_chip = Some((footer_y, sx0, sx0 + sw as u16, e.session.clone()));
    }
    if area.height <= 1 {
        return;
    }

    // Divider above footer.
    T::render_spans(
        buf,
        area.x,
        footer_y - 1,
        area.width,
        vec![T::span_fg("─".repeat(area.width as usize), T::DIVIDER)],
        None,
        None,
    );

    let status_lines = build_status_lines(row, ctrl, inner_w);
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

    let (tile_rows_used, tiles) = render_tabs_tiles(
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
            highlight_hc_id: if is_sess { "" } else { &e.hc_id },
            frame: ctrl.anim_frame,
        },
    );
    hit_map.tiles = tiles;

    let rem = usable_h.saturating_sub(tile_rows_used);
    if !status_lines.is_empty() && rem > 0 {
        let mut sy = area.y + tile_rows_used;
        let max_lines = if rem >= 2 {
            T::render_spans(
                buf,
                area.x,
                sy,
                area.width,
                vec![T::span_fg("─".repeat(area.width as usize), T::DIVIDER)],
                None,
                None,
            );
            sy += 1;
            (rem - 1) as usize
        } else {
            1
        };
        for sl in status_lines.into_iter().take(max_lines) {
            let draw_w = area.width.saturating_sub(sl.width_trim);
            T::render_spans(buf, area.x, sy, draw_w, sl.spans, sl.fill_bg, None);
            sy += 1;
        }
    }
}

fn render_prompt_bar(
    buf: &mut Buffer,
    ctrl: &HubController,
    pr: &PromptState,
    inner_w: u16,
    sep_y: u16,
    bar_y: u16,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    let (accent, icon, lbl, ok_lbl, val, val_icon, val_col, ph) = match pr.kind {
        PromptKind::New => {
            let (vi, vc) = host_visual(pr.machine.is_none(), false);
            (
                T::GREEN,
                T::ICON_PLUS,
                "new",
                "create",
                pr.machine.as_deref().unwrap_or("local"),
                vi,
                vc,
                "blank = random name",
            )
        }
        PromptKind::Rename => {
            let (vi, vc) = host_visual(pr.machine.is_none(), false);
            (
                T::MAUVE,
                T::ICON_EDIT,
                "rename",
                "save",
                pr.machine.as_deref().unwrap_or("local"),
                vi,
                vc,
                "session name",
            )
        }
        PromptKind::AddMachine => (
            T::GREEN,
            T::ICON_PLUS,
            "add",
            "add",
            "machine",
            T::ICON_REMOTE,
            T::MAUVE,
            "ssh target [name] (e.g. vps or user@host)",
        ),
        PromptKind::RenameMachine => (
            T::MAUVE,
            T::ICON_EDIT,
            "rename",
            "save",
            pr.machine.as_deref().unwrap_or(""),
            T::ICON_REMOTE,
            T::MAUVE,
            "machine name",
        ),
    };

    let ring = if pr.error.is_empty() { accent } else { T::RED };
    let bg = T::blend(ring, 0.05);
    let iw = inner_w as usize;

    let mut left = vec![T::span_styled(" ", None, Some(bg), false)];
    left.extend(T::chip_spans(
        icon,
        lbl,
        accent,
        val,
        val_icon,
        Some(val_col),
    ));
    left.push(T::span_styled(" ", None, Some(bg), false));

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
    let mut ok_s = T::button_spans(b_ok, ctrl.hover_btn == "↵", false);
    let mut no_s = T::button_spans(b_no, ctrl.hover_btn == "esc", false);
    if T::spans_width(&left) + 13 + T::spans_width(&ok_s) + T::spans_width(&no_s) > iw {
        ok_s = T::button_spans(b_ok, ctrl.hover_btn == "↵", true);
        no_s = T::button_spans(b_no, ctrl.hover_btn == "esc", true);
    }
    let ok_w = T::spans_width(&ok_s);
    let no_w = T::spans_width(&no_s);
    let left_w = T::spans_width(&left);
    let field_w = iw.saturating_sub(left_w + 3 + ok_w + no_w).max(4);

    let err_s: Vec<Span<'static>> = if !pr.error.is_empty() && field_w >= 12 {
        let err_max = (field_w / 2).min(field_w.saturating_sub(8)).max(4);
        vec![
            T::span_styled(" ", None, Some(T::TILE_BG), false),
            T::span_styled(T::ICON_ERR, Some(T::RED), Some(T::TILE_BG), false),
            T::span_styled(
                format!(" {} ", T::truncate(&pr.error, err_max)),
                Some(T::RED),
                Some(T::TILE_BG),
                true,
            ),
        ]
    } else {
        Vec::new()
    };
    let err_w = T::spans_width(&err_s);
    let tb = field_w.saturating_sub(2 + err_w).max(1);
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
    let pad_f = field_w.saturating_sub(T::spans_width(&field) + err_w + 1);
    if pad_f > 0 {
        field.push(T::span_styled(
            " ".repeat(pad_f),
            None,
            Some(T::TILE_BG),
            false,
        ));
    }
    field.extend(err_s);
    field.push(T::span_styled(" ", None, Some(T::TILE_BG), false));

    let ok_x = (1 + left_w + field_w + 1) as u16;
    hit_map.buttons.push((bar_y, ok_x, ok_x + ok_w as u16, "↵"));
    hit_map.buttons.push((
        bar_y,
        ok_x + ok_w as u16 + 1,
        ok_x + ok_w as u16 + 1 + no_w as u16,
        "esc",
    ));

    let mut bar = left;
    bar.extend(field);
    bar.push(T::span_styled(" ", None, Some(bg), false));
    bar.extend(ok_s);
    bar.push(T::span_styled(" ", None, Some(bg), false));
    bar.extend(no_s);
    bar.push(T::span_styled(" ", None, Some(bg), false));

    T::render_spans(
        buf,
        0,
        sep_y,
        inner_w + 2,
        vec![T::span_fg(
            format!("├{}┤", "─".repeat(iw)),
            T::blend(ring, 0.55),
        )],
        None,
        None,
    );
    T::render_spans(buf, 1, bar_y, inner_w, bar, Some(bg), None);

    let cx = ((2 + left_w + cur_off) as u16).min(inner_w);
    Some((cx, bar_y))
}

fn render_confirm_bar(
    buf: &mut Buffer,
    ctrl: &HubController,
    cf: &ConfirmState,
    inner_w: u16,
    sep_y: u16,
    bar_y: u16,
    hit_map: &mut HitMap,
) {
    let bg = T::blend(T::RED, 0.06);
    let iw = inner_w as usize;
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
    let mut ys = T::button_spans(b_y, ctrl.hover_btn == "y", false);
    let mut ns = T::button_spans(b_n, ctrl.hover_btn == "n", false);
    if T::spans_width(&ys) + T::spans_width(&ns) + T::display_width(&cf.label) + 14 > iw {
        ys = T::button_spans(b_y, ctrl.hover_btn == "y", true);
        ns = T::button_spans(b_n, ctrl.hover_btn == "n", true);
    }
    let yw = T::spans_width(&ys);
    let nw = T::spans_width(&ns);
    let rw = yw + nw + 2;
    let target_budget = iw
        .saturating_sub(rw + T::display_width(&cf.label) + 10)
        .max(4);
    let mut left = vec![T::span_styled(" ", None, Some(bg), false)];
    left.extend(T::chip_spans(
        T::ICON_WARN,
        &cf.label,
        T::RED,
        &T::truncate(&cf.target_name, target_budget),
        "",
        None,
    ));
    let left_w = T::spans_width(&left);
    let gap = iw.saturating_sub(left_w + rw).max(1);
    let yx = (1 + left_w + gap) as u16;
    hit_map.buttons.push((bar_y, yx, yx + yw as u16, "y"));
    hit_map.buttons.push((
        bar_y,
        yx + yw as u16 + 1,
        yx + yw as u16 + 1 + nw as u16,
        "n",
    ));

    let mut bar = left;
    bar.push(T::span_styled(" ".repeat(gap), None, Some(bg), false));
    bar.extend(ys);
    bar.push(T::span_styled(" ", None, Some(bg), false));
    bar.extend(ns);
    bar.push(T::span_styled(" ", None, Some(bg), false));

    T::render_spans(
        buf,
        0,
        sep_y,
        inner_w + 2,
        vec![T::span_fg(
            format!("├{}┤", "─".repeat(iw)),
            T::blend(T::RED, 0.55),
        )],
        None,
        None,
    );
    T::render_spans(buf, 1, bar_y, inner_w, bar, Some(bg), None);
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

    let actions = actions_for(cur, ctrl.focus_col, &ctrl.snapshot, &ctrl.active_machine);
    let pos_txt = if ctrl.focus_col == FocusCol::Rail && !machines.is_empty() {
        let idx = machines
            .iter()
            .position(|m| m.key == ctrl.active_machine)
            .unwrap_or(0);
        format!("{}/{}", idx + 1, machines.len())
    } else if ctrl.focus_col == FocusCol::Right && !hit_map.tiles.is_empty() {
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
    let pos_span = if pos_txt.is_empty() {
        Span::raw(" ")
    } else {
        T::span_fg(format!(" {pos_txt} "), T::OV0)
    };
    let pw = T::display_width(pos_span.content.as_ref());
    let iw = inner_w as usize;
    let full_need: usize = actions
        .iter()
        .map(|&b| T::spans_width(&T::button_spans(b, false, false)))
        .sum::<usize>()
        + actions.len().saturating_sub(1);
    let compact = full_need > iw.saturating_sub(pw + 1).max(1);

    let mut segs = vec![Span::raw(" ")];
    let mut x = 2u16;
    for (i, btn) in actions.into_iter().enumerate() {
        let bs = T::button_spans(btn, ctrl.hover_btn == btn.key, compact);
        let bw = T::spans_width(&bs);
        if T::spans_width(&segs) + usize::from(i > 0) + bw > iw.saturating_sub(pw) {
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
    let gap = iw.saturating_sub(T::spans_width(&segs) + pw);
    segs.push(Span::raw(" ".repeat(gap)));
    segs.push(pos_span);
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
    let mut hit_map = HitMap::default();
    let fc = frame_colors(FocusCol::Middle, false, false, false);
    render_top_border(
        buf,
        cols,
        focused_pane,
        (0, 0, 0, 0),
        frame,
        &mut hit_map,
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
        render_bottom_border(buf, rows - 1, cols, "", false);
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
    let counts = snapshot_counts(&ctrl.snapshot);

    let (rail_w, left_w, right_w, right_x0) = if show_rail {
        let rw = (((inner as usize * 20) / 100).clamp(20, 24)) as u16;
        let rem = inner.saturating_sub(rw + 1);
        let lw = (((rem as usize * 36) / 100).clamp(20, 40)) as u16;
        let riw = rem.saturating_sub(lw + 1);
        hit_map.rail_x0 = 1;
        hit_map.rail_x1 = 1 + rw;
        hit_map.left_x0 = 2 + rw;
        hit_map.left_x1 = 2 + rw + lw;
        (rw, lw, riw, 3 + rw + lw)
    } else {
        let show_split = (cols as usize) >= SPLIT_MIN_COLS;
        let lw = if show_split {
            (((inner as usize * 36) / 100).clamp(24, 46)) as u16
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
        &mut hit_map,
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
        &mut hit_map,
    );
    let cur = ctrl.current_row();
    if right_w > 0 {
        render_right_details(
            buf,
            Rect::new(right_x0, 1, right_w, body_h),
            cur,
            ctrl,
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

    let cursor_xy = if ctrl.mode == Mode::Prompt
        && let Some(pr) = ctrl.prompt.as_ref()
    {
        render_prompt_bar(buf, ctrl, pr, inner, sep_y, bar_y, &mut hit_map)
    } else if ctrl.mode == Mode::ConfirmRm
        && let Some(cf) = ctrl.confirm.as_ref()
    {
        render_confirm_bar(buf, ctrl, cf, inner, sep_y, bar_y, &mut hit_map);
        None
    } else {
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
        None
    };

    if bar_y < term_rows {
        draw_outer_borders(buf, bar_y, cols, T::BORDER, T::BORDER);
    }
    if bot_y < term_rows {
        let note = if ctrl.snapshot.error.is_empty() {
            ctrl.status_note.as_str()
        } else {
            ctrl.snapshot.error.as_str()
        };
        render_bottom_border(buf, bot_y, cols, note, !ctrl.snapshot.error.is_empty());
    }

    FrameLayout {
        hit_map,
        rail_scroll: r_scr,
        tree_scroll: t_scr,
        agent_scroll: a_scr,
        cursor_xy,
    }
}
