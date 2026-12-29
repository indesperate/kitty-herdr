use super::{
    FrameView,
    card::{
        StatusBadgeSpec, build_status_badge, card_surface_bg_on, current_session_pill,
        draw_rounded_card_on, push_session_attach_icon,
    },
    chrome::{HiddenHeaderSpec, build_hidden_header_right, scroll_indicator_spans},
};
use crate::hub::model::{
    DELETE_MIN_W, DELETE_RESERVE_W, DeleteTarget, FocusCol, Hit, HitMap, LeftRow, close_slot_span,
    entry_machine, session_highest_status,
};
use crate::hub::search::default_session_pane;
use crate::protocol::StatusSnapshot;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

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

fn tucked_hidden_count(snapshot: &StatusSnapshot, machine: &str) -> usize {
    snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && entry_machine(e) == machine && e.is_tucked_hidden())
        .count()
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
    badge.push(close_slot_span(show, delete_hovered, bg));
    true
}

fn draw_session_row(
    buf: &mut Buffer,
    area: Rect,
    r: &LeftRow,
    view: &FrameView<'_>,
    panel_bg: Color,
    resting_bg: Color,
    hit_map: &mut HitMap,
) {
    let ctrl = view.ctrl;
    let cw = area.width.saturating_sub(2) as usize;
    let left_active = ctrl.focus_col == FocusCol::Left;
    let e = &r.entry;
    let is_sel = r.key == ctrl.selected_key;
    let row_hovered = r.key == ctrl.hover.left;
    let is_hov = row_hovered && !is_sel;
    let del_hovered = matches!(
        ctrl.hover.delete.as_ref(),
        Some(DeleteTarget::LeftRow(k)) if k == &r.key
    );

    let is_open = e.is_open();
    let is_tucked = e.is_tucked_hidden();
    let sess_st = session_highest_status(e);
    let bg = card_surface_bg_on(
        sess_st,
        is_tucked,
        is_sel,
        left_active,
        is_hov,
        ctrl.anim_frame,
        resting_bg,
    );
    let mut prefix = T::card_gutter(
        r.digit,
        is_sel,
        is_hov,
        left_active,
        bg,
        T::VG_GUTTER_BAR,
        is_tucked,
    );
    let progress = (sess_st == "working")
        .then(|| default_session_pane(&e.session, &ctrl.snapshot, &view.osc_by_hc))
        .flatten()
        .and_then(|pane| {
            view.osc_by_hc
                .get(pane.hc_id.as_str())
                .and_then(|o| o.progress)
                .or(pane.progress)
        });
    let has_unseen = view.unseen_sessions.contains(e.session.as_str());
    let is_current =
        !ctrl.snapshot.current_session.is_empty() && e.session == ctrl.snapshot.current_session;
    let mut badge = build_status_badge(StatusBadgeSpec {
        raw_st: sess_st,
        progress,
        is_tucked,
        show_unseen: has_unseen && (area.width as usize) >= 22,
        bg,
        anim_frame: ctrl.anim_frame,
    });
    let (_, short) = split_session_display(&e.session);
    push_session_attach_icon(&mut prefix, is_open, e.hidden, is_sel, bg);
    let fg = if is_open {
        T::TEXT
    } else if is_tucked {
        if is_sel { T::SUB1 } else { T::SURFACE2 }
    } else if is_sel {
        T::TEXT
    } else {
        T::OV1
    };

    if append_card_close_slot(&mut badge, cw, row_hovered, del_hovered, bg) {
        hit_map.delete_hits.push(Hit {
            rect: Rect::new(area.right() - 4, area.y + area.height / 2, 3, 1),
            target: DeleteTarget::LeftRow(r.key.clone()),
        });
    }

    let inner_w = cw.max(4);
    if is_current {
        let mut cur_pill = current_session_pill(bg, badge.is_empty());
        let cur_w = T::spans_width(&cur_pill);
        if inner_w >= T::spans_width(&prefix) + T::spans_width(&badge) + cur_w + 5 {
            cur_pill.extend(badge);
            badge = cur_pill;
        }
    }
    let badge_w = T::spans_width(&badge);
    let budget = inner_w
        .saturating_sub(T::spans_width(&prefix) + badge_w + 1)
        .max(2);
    prefix.push(T::span_styled(
        T::truncate(short, budget),
        Some(fg),
        Some(bg),
        is_open || is_sel,
    ));
    draw_rounded_card_on(buf, area, prefix, badge, bg, Some(panel_bg));
    hit_map.left_rows.push(Hit {
        rect: area,
        target: r.key.clone(),
    });
}

/// Render the full-height Sessions tonal column panel (`100%` height, 3-row rounded cards).
pub(super) fn render_left_pane(
    buf: &mut Buffer,
    area: Rect,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> usize {
    let ctrl = view.ctrl;
    let focused = view.focus.sessions;
    let panel_bg = if focused { T::TERM_BG } else { T::TILE_BG };
    let resting_bg = if focused {
        T::TILE_BG
    } else {
        T::PANEL_TILE_BG
    };
    let body = hit_map.left;
    let height = body.height as usize;
    let allow_caps = height >= 6;
    let (card_h, visible) = card_layout(height, allow_caps);
    let reveal = ctrl
        .reveal_selection
        .then(|| ctrl.rows.iter().position(|r| r.key == ctrl.selected_key))
        .flatten();
    let scroll = clamp_scroll(reveal, ctrl.sessions_scroll, ctrl.rows.len(), visible);
    let tucked_hidden = tucked_hidden_count(&ctrl.snapshot, &ctrl.active_machine);
    let show_hidden = ctrl.snapshot.show_hidden;

    let sess_icon = T::session_rex_icon(ctrl.active_machine != crate::hub::model::MACHINE_LOCAL);
    let hdr_fg = if focused { T::CYAN } else { T::OV1 };
    let mut left_spans = vec![T::span_styled(
        sess_icon,
        Some(hdr_fg),
        Some(panel_bg),
        focused,
    )];
    if area.width >= 15 {
        left_spans.push(T::span_styled(
            format!("{}sessions", T::icon_gap(sess_icon)),
            Some(hdr_fg),
            Some(panel_bg),
            focused,
        ));
    }
    let header_rect = Rect::new(area.x, T::tonal_panel_header_y(area), area.width, 1);
    let scroll_hint = scroll_indicator_spans(
        scroll > 0,
        scroll + visible < ctrl.rows.len(),
        focused,
        Some(panel_bg),
    );
    let right_spans = build_hidden_header_right(
        HiddenHeaderSpec {
            header_rect,
            inset: 1,
            left_w: T::spans_width(&left_spans),
            tucked: tucked_hidden,
            show_hidden,
            bg: Some(panel_bg),
        },
        scroll_hint,
        hit_map,
    );

    let (_, panel_bg) = T::draw_tonal_panel(buf, area, focused, left_spans, right_spans);

    hit_map.sessions_max_scroll = ctrl.rows.len().saturating_sub(visible);
    if body.is_empty() {
        return scroll;
    }
    if ctrl.rows.is_empty() {
        let hint = if tucked_hidden > 0 {
            vec![
                T::span_styled("  a", Some(T::PEACH), Some(panel_bg), true),
                T::span_styled(" new · ", Some(T::OV1), Some(panel_bg), false),
                T::span_styled(".", Some(T::CYAN), Some(panel_bg), true),
                T::span_styled(
                    format!(" {tucked_hidden} hidden"),
                    Some(T::OV1),
                    Some(panel_bg),
                    false,
                ),
            ]
        } else {
            vec![
                T::span_styled("  a", Some(T::PEACH), Some(panel_bg), true),
                T::span_styled("  new session", Some(T::OV1), Some(panel_bg), false),
            ]
        };
        let y = body.y + u16::from(card_h == 3);
        T::render_spans(buf, body.x, y, body.width, hint, Some(panel_bg));
        return scroll;
    }

    let row_h = card_h as u16;
    for (i, row) in ctrl.rows.iter().skip(scroll).take(visible).enumerate() {
        let y = body.y + i as u16 * row_h;
        if y + row_h > body.bottom() {
            break;
        }
        let card = Rect::new(body.x, y, body.width, row_h);
        draw_session_row(buf, card, row, view, panel_bg, resting_bg, hit_map);
    }
    scroll
}
