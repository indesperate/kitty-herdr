use super::{
    FrameView,
    card::{
        StatusBadgeSpec, build_status_badge, card_surface_bg, draw_rounded_card_clipped,
        push_session_attach_icon,
    },
    chrome::scroll_indicator_spans,
    palette::{draw_section_rule_header, layout_palette_strip, render_compact_input_bar},
};
use crate::hub::model::{
    Hit, HitMap, MACHINE_LOCAL, SearchState, resolve_pane_program_icon, session_highest_status,
    tucked_hidden_total,
};
use crate::hub::search::{CreateSpec, HighlightStyle, SearchItem, SearchTarget};
use crate::hub::tiles::format_pane_tile_label;
use crate::protocol::StatusEntry;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::Color,
    text::Span,
};
use std::ops::Range;

const SEARCH_PLACEHOLDER: &str = "filter or create (host:name)…";

enum VisualLine<'a> {
    HostHeader {
        machine_key: &'a str,
        label: &'a str,
        count: Option<usize>,
    },
    Item {
        abs_idx: usize,
        item: &'a SearchItem,
    },
}

fn build_host_target_pill(
    machine_key: &str,
    locked: bool,
    hovered: bool,
    outer_bg: Option<Color>,
) -> (Vec<Span<'static>>, usize) {
    let is_local = machine_key.is_empty();
    let label = if is_local { "local" } else { machine_key };
    let (icon, col) = T::host_visual(is_local, false);
    let bg = if hovered && !locked {
        T::blend(col, 0.30)
    } else {
        T::blend(col, 0.18)
    };
    let mut spans = vec![
        T::pill_left_on(bg, outer_bg),
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(col),
            Some(bg),
            false,
        ),
        T::span_styled(T::truncate(label, 12), Some(col), Some(bg), true),
    ];
    if !locked {
        spans.push(T::span_styled(" ⇄", Some(T::OV1), Some(bg), false));
    }
    spans.push(T::pill_right_on(bg, outer_bg));
    let w = T::spans_width(&spans);
    (spans, w)
}

fn draw_host_header(
    buf: &mut Buffer,
    area: Rect,
    machine_key: &str,
    label: &str,
    count: Option<usize>,
    query: &str,
    view: &FrameView<'_>,
) {
    let is_local = machine_key.is_empty();
    let (icon, col) = T::host_visual(is_local, false);
    let mut spans = vec![T::span_styled(
        format!("{icon}{}", T::icon_gap(icon)),
        Some(col),
        None,
        false,
    )];
    let style = HighlightStyle {
        normal_fg: if is_local { T::SUB0 } else { T::MAUVE },
        match_fg: T::CYAN,
        bg: None,
        base_bold: true,
    };
    spans.extend(
        view.ctrl
            .search_engine
            .borrow_mut()
            .highlight_spans(query, label, false, style),
    );
    draw_section_rule_header(buf, area, spans, count);
}

fn build_state_right_spans(
    is_current_session: bool,
    badge: StatusBadgeSpec<'_>,
) -> Vec<Span<'static>> {
    let status_spans = build_status_badge(badge);
    if !is_current_session {
        return status_spans;
    }
    let mut spans = vec![T::span_styled(" ", None, Some(badge.bg), false)];
    spans.extend(T::badge_pill_spans(
        "current",
        T::CYAN,
        T::blend(T::CYAN, 0.22),
        Some(badge.bg),
        false,
    ));
    if status_spans.is_empty() {
        spans.push(T::span_styled(" ", None, Some(badge.bg), false));
    } else {
        spans.extend(status_spans);
    }
    spans
}

#[allow(clippy::too_many_arguments)]
fn draw_create_row(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: Range<usize>,
    screen_y: u16,
    spec: &CreateSpec,
    is_sel: bool,
    view: &FrameView<'_>,
) -> Option<(u16, u16)> {
    let cw = width_outer.saturating_sub(2) as usize;
    let bg = if is_sel {
        T::blend(T::GREEN, 0.22)
    } else {
        T::TILE_BG
    };
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::GREEN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(T::GREEN),
            Some(bg),
            true,
        ),
        T::span_styled("create ", Some(T::TEXT), Some(bg), is_sel),
    ];
    let locked = !view.ctrl.can_cycle_search_host(Some(spec));
    let (pill, pill_w) = build_host_target_pill(
        spec.machine_key(),
        locked,
        view.ctrl.hover.search_inline_host_pill,
        Some(bg),
    );
    let mut right = pill;
    right.push(T::span_styled(" ", None, Some(bg), false));
    let right_w = T::spans_width(&right);

    let name_budget = cw
        .saturating_sub(T::spans_width(&left) + right_w + 3)
        .max(2);
    left.push(T::span_styled(
        format!("\"{}\"", T::truncate(&spec.name, name_budget)),
        Some(T::GREEN),
        Some(bg),
        true,
    ));

    let card_x = x_outer + 1;
    let inner_w = cw.max(4);
    let left_w = T::spans_width(&left);
    let pill_x = card_x + left_w.max(inner_w.saturating_sub(right_w)) as u16;
    let outer_right = x_outer + width_outer;

    draw_rounded_card_clipped(
        buf,
        x_outer,
        width_outer,
        card_h,
        sub_rows,
        screen_y,
        left,
        right,
        bg,
    );
    (!locked && pill_x < outer_right.saturating_sub(1)).then_some((
        pill_x,
        (pill_w as u16).min(outer_right.saturating_sub(1).saturating_sub(pill_x)),
    ))
}

fn build_match_prefix(sess: &StatusEntry, is_sel: bool, bg: Color) -> Vec<Span<'static>> {
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
    ];
    push_session_attach_icon(&mut left, sess.is_open(), sess.hidden, is_sel, bg);
    left
}

#[allow(clippy::too_many_arguments)]
fn draw_session_match_row(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: Range<usize>,
    screen_y: u16,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let ctrl = view.ctrl;
    let cw = width_outer.saturating_sub(2) as usize;
    let sess = &item.session_entry;
    let is_open = sess.is_open();
    let is_tucked = sess.is_tucked_hidden();
    let is_current_session =
        !ctrl.snapshot.current_session.is_empty() && sess.session == ctrl.snapshot.current_session;

    let raw_st = session_highest_status(sess);
    let osc = item
        .preview_pane
        .as_ref()
        .and_then(|p| view.osc_by_hc.get(p.hc_id.as_str()).copied());
    let progress = osc
        .and_then(|o| o.progress)
        .or_else(|| item.preview_pane.as_ref().and_then(|p| p.progress));

    let bg = card_surface_bg(raw_st, is_tucked, is_sel, true, false, ctrl.anim_frame);
    let mut left = build_match_prefix(sess, is_sel, bg);
    let show_unseen = view.unseen_sessions.contains(sess.session.as_str());
    let right = build_state_right_spans(
        is_current_session,
        StatusBadgeSpec {
            raw_st,
            progress,
            is_tucked,
            show_unseen,
            bg,
            anim_frame: ctrl.anim_frame,
        },
    );
    let right_w = T::spans_width(&right);

    let (machine_opt, short_sess) = split_session_display(&sess.session);
    let sess_fg = if is_open || is_sel {
        T::TEXT
    } else if is_tucked {
        T::OV0
    } else {
        T::SUB1
    };
    let style = HighlightStyle {
        normal_fg: sess_fg,
        match_fg: T::CYAN,
        bg: Some(bg),
        base_bold: (is_open || is_sel) && !is_tucked,
    };

    let sess_budget = cw
        .saturating_sub(T::spans_width(&left) + right_w + 1)
        .max(2);
    let truncated = T::truncate(short_sess, sess_budget);
    left.extend(
        ctrl.search_engine
            .borrow_mut()
            .highlight_session_under_host(query, machine_opt.unwrap_or("local"), &truncated, style),
    );
    draw_rounded_card_clipped(
        buf,
        x_outer,
        width_outer,
        card_h,
        sub_rows,
        screen_y,
        left,
        right,
        bg,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pane_match_row(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: Range<usize>,
    screen_y: u16,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let SearchTarget::Pane { pane, .. } = &item.target else {
        return;
    };
    let ctrl = view.ctrl;
    let cw = width_outer.saturating_sub(2) as usize;
    let sess = &item.session_entry;
    let is_open = sess.is_open();
    let is_tucked = sess.is_tucked_hidden();

    let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
    let (st, progress) = match osc {
        Some(o) => (o.state.as_str(), o.progress.or(pane.progress)),
        None => (pane.state.as_str(), pane.progress),
    };
    let raw_st = if T::is_program_status(st) { st } else { "" };
    let show_unseen = osc.map_or(pane.is_unseen_attention(), StatusEntry::is_unseen_attention);

    let bg = card_surface_bg(raw_st, is_tucked, is_sel, true, false, ctrl.anim_frame);
    let mut left = build_match_prefix(sess, is_sel, bg);
    let right = build_state_right_spans(
        false,
        StatusBadgeSpec {
            raw_st,
            progress,
            is_tucked,
            show_unseen,
            bg,
            anim_frame: ctrl.anim_frame,
        },
    );
    let right_w = T::spans_width(&right);

    let (machine_opt, short_sess) = split_session_display(&sess.session);
    let sess_fg = if is_open || is_sel {
        T::TEXT
    } else if is_tucked {
        T::OV0
    } else {
        T::SUB1
    };
    let hl = |normal_fg: Color, base_bold: bool| HighlightStyle {
        normal_fg,
        match_fg: T::CYAN,
        bg: Some(bg),
        base_bold,
    };

    let mut engine = ctrl.search_engine.borrow_mut();
    let sess_budget = cw
        .saturating_sub(T::spans_width(&left) + right_w + 1)
        .clamp(2, 18);
    let truncated = T::truncate(short_sess, sess_budget);
    left.extend(engine.highlight_spans(query, &truncated, false, hl(sess_fg, true)));
    let rem = cw.saturating_sub(T::spans_width(&left) + right_w + 1);
    if rem >= 8 {
        let (pi, pc) = resolve_pane_program_icon(Some(pane), osc);
        left.push(T::span_styled(" › ", Some(T::OV0), Some(bg), false));
        left.push(T::span_styled(
            format!("{pi}{}", T::icon_gap(pi)),
            Some(pc),
            Some(bg),
            false,
        ));
        let label_budget = cw.saturating_sub(T::spans_width(&left) + right_w + 1);
        if label_budget >= 3 {
            let raw_label = format_pane_tile_label(pane, machine_opt.is_some(), label_budget);
            let label = T::truncate(&raw_label, label_budget);
            left.extend(engine.highlight_spans(
                query,
                &label,
                false,
                hl(if is_sel { T::SUB1 } else { T::SUB0 }, false),
            ));
        }
    }
    drop(engine);

    draw_rounded_card_clipped(
        buf,
        x_outer,
        width_outer,
        card_h,
        sub_rows,
        screen_y,
        left,
        right,
        bg,
    );
}

fn draw_new_on_machine_row(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: Range<usize>,
    screen_y: u16,
    is_sel: bool,
) {
    let bg = card_surface_bg("", false, is_sel, true, false, 0);
    let left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(T::GREEN),
            Some(bg),
            is_sel,
        ),
        T::span_styled(
            "new session",
            Some(if is_sel { T::TEXT } else { T::SUB1 }),
            Some(bg),
            is_sel,
        ),
    ];
    draw_rounded_card_clipped(
        buf,
        x_outer,
        width_outer,
        card_h,
        sub_rows,
        screen_y,
        left,
        Vec::new(),
        bg,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_visual_line(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    line: &VisualLine<'_>,
    sub_rows: Range<usize>,
    screen_y: u16,
    search: &SearchState,
    view: &FrameView<'_>,
) -> Option<(u16, u16)> {
    let query = search.input.value();
    match line {
        VisualLine::HostHeader {
            machine_key,
            label,
            count,
        } => {
            if sub_rows.contains(&0) {
                draw_host_header(
                    buf,
                    Rect::new(x_outer, screen_y, width_outer, 1),
                    machine_key,
                    label,
                    *count,
                    query,
                    view,
                );
            }
            None
        }
        VisualLine::Item { abs_idx, item } => {
            let is_sel = *abs_idx == search.sel_idx;
            match &item.target {
                SearchTarget::Create(spec) => draw_create_row(
                    buf,
                    x_outer,
                    width_outer,
                    card_h,
                    sub_rows,
                    screen_y,
                    spec,
                    is_sel,
                    view,
                ),
                SearchTarget::NewOnMachine { .. } => {
                    draw_new_on_machine_row(
                        buf,
                        x_outer,
                        width_outer,
                        card_h,
                        sub_rows,
                        screen_y,
                        is_sel,
                    );
                    None
                }
                SearchTarget::Session { .. } => {
                    draw_session_match_row(
                        buf,
                        x_outer,
                        width_outer,
                        card_h,
                        sub_rows,
                        screen_y,
                        item,
                        is_sel,
                        query,
                        view,
                    );
                    None
                }
                SearchTarget::Pane { .. } => {
                    draw_pane_match_row(
                        buf,
                        x_outer,
                        width_outer,
                        card_h,
                        sub_rows,
                        screen_y,
                        item,
                        is_sel,
                        query,
                        view,
                    );
                    None
                }
            }
        }
    }
}

fn draw_footer(
    buf: &mut Buffer,
    area: Rect,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let ctrl = view.ctrl;
    let x = area.x + 1;
    let w = area.width.saturating_sub(2);
    let tw = w as usize;
    if tw < 6 {
        return;
    }
    let (target_key, label_txt): (&str, String) = match &search.create_spec {
        Some(CreateSpec { machine, name, .. }) => (
            machine.as_deref().unwrap_or(MACHINE_LOCAL),
            format!("create \"{name}\""),
        ),
        None => (
            search.target_machine.as_str(),
            "new random session".to_owned(),
        ),
    };

    let locked = !ctrl.can_cycle_search_host(search.create_spec.as_ref());
    let (pill, pill_w) =
        build_host_target_pill(target_key, locked, ctrl.hover.search_footer_host_pill, None);
    let label_fg = if ctrl.hover.search_footer_create {
        T::GREEN
    } else {
        T::TEXT
    };
    let mut spans = vec![
        Span::raw(" "),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(T::GREEN),
            None,
            true,
        ),
        T::span_styled(
            T::truncate(&label_txt, tw.saturating_sub(pill_w + 6).max(4)),
            Some(label_fg),
            None,
            ctrl.hover.search_footer_create,
        ),
    ];
    let left_w = T::spans_width(&spans);
    hit_map.search_footer_create = Some(Rect::new(x, area.y, (left_w as u16).min(w), 1));

    let gap = tw.saturating_sub(left_w + pill_w);
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
    }
    let pill_x = x + T::spans_width(&spans) as u16;
    spans.extend(pill);
    T::render_spans(buf, x, area.y, w, spans, None);
    if !locked && pill_x < x + w {
        hit_map.search_footer_host_pill = Some(Rect::new(
            pill_x,
            area.y,
            (pill_w as u16).min((x + w) - pill_x),
            1,
        ));
    }
}

/// Render the compact single-column `Alt+K` Session Switcher float using Hub's 3-row rounded cards.
pub(super) fn render_search_pane(
    buf: &mut Buffer,
    area: Rect,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Option<(u16, u16)>) {
    let ctrl = view.ctrl;
    let body = area.inner(Margin::new(1, 1));
    hit_map.palette_box = body;

    // Build visual lines: machine headers + Hub rounded session/pane/empty-host/create cards.
    let mut lines: Vec<VisualLine<'_>> = Vec::with_capacity(search.results.len() + 4);
    let mut last_host: Option<&str> = None;
    let mut sel_line_idx: Option<usize> = None;
    for (idx, item) in search.results.iter().enumerate() {
        if item.is_create() {
            if idx == search.sel_idx {
                sel_line_idx = Some(lines.len());
            }
            lines.push(VisualLine::Item { abs_idx: idx, item });
            continue;
        }
        let m_key = item.machine_key();
        if last_host != Some(m_key) {
            let label = if m_key.is_empty() { "local" } else { m_key };
            let real_count = search.results[idx..]
                .iter()
                .take_while(|other| !other.is_create() && other.machine_key() == m_key)
                .filter(|other| !matches!(other.target, SearchTarget::NewOnMachine { .. }))
                .count();
            lines.push(VisualLine::HostHeader {
                machine_key: m_key,
                label,
                count: (real_count > 0).then_some(real_count),
            });
            last_host = Some(m_key);
        }
        if idx == search.sel_idx {
            sel_line_idx = Some(lines.len());
        }
        lines.push(VisualLine::Item { abs_idx: idx, item });
    }

    let input_h: u16 = if body.height >= 10 { 3 } else { 1 };
    let show_footer = body.height >= input_h + 5;
    let footer_rows: u16 = if show_footer { 2 } else { 0 };
    let list_y = body.y + input_h;
    let list_h = body.height.saturating_sub(input_h + footer_rows) as usize;
    let card_h: usize = if list_h >= 6 { 3 } else { 1 };

    let line_height = |l: &VisualLine<'_>| match l {
        VisualLine::HostHeader { .. } => 1,
        VisualLine::Item { .. } => card_h,
    };
    let vp = layout_palette_strip(
        &lines,
        list_h,
        card_h,
        search.scroll,
        search.reveal_selection,
        sel_line_idx,
        line_height,
        |l| matches!(l, VisualLine::HostHeader { .. }),
    );
    hit_map.palette_max_scroll = vp.max_scroll;
    hit_map.palette_page_step = vp.page_step;

    // Top glass border: `ICON_SESSIONS sessions` on left, clickable `👻 K` + scroll arrows on right.
    let left_hdr = vec![
        T::span_styled(T::ICON_SESSIONS, Some(T::CYAN), None, true),
        T::span_styled(
            format!("{}sessions", T::icon_gap(T::ICON_SESSIONS)),
            Some(T::CYAN),
            None,
            true,
        ),
    ];
    let mut right_hdr = Vec::new();
    let tucked = tucked_hidden_total(&ctrl.snapshot);
    let show_hidden = ctrl.snapshot.show_hidden;
    let mut ghost_w = 0usize;
    if tucked > 0 || show_hidden {
        let (col, bold) = if show_hidden {
            (T::CYAN, true)
        } else {
            (T::OV0, false)
        };
        let ghost = T::span_styled(
            format!("{}{}{}", T::ICON_GHOST, T::icon_gap(T::ICON_GHOST), tucked),
            Some(col),
            None,
            bold,
        );
        ghost_w = T::display_width(ghost.content.as_ref());
        right_hdr.push(ghost);
    }
    let scroll_hint = scroll_indicator_spans(vp.has_above, vp.has_below, true);
    if !scroll_hint.is_empty() {
        if !right_hdr.is_empty() {
            right_hdr.push(Span::raw(" "));
        }
        right_hdr.extend(scroll_hint);
    }
    if ghost_w > 0
        && let Some(rx) =
            T::frame_header_right_x(area, T::spans_width(&left_hdr), T::spans_width(&right_hdr))
    {
        hit_map.hidden_toggle = Some(Rect::new(rx, area.y, ghost_w as u16, 1));
    }

    T::draw_glass_frame(buf, area, T::CYAN, left_hdr, right_hdr, None);

    if body.is_empty() {
        return (vp.scroll, None);
    }

    let cursor_xy = render_compact_input_bar(
        buf,
        Rect::new(body.x, body.y, body.width, input_h),
        &search.input,
        SEARCH_PLACEHOLDER,
        ctrl.hover.palette_clear,
        &mut hit_map.palette_clear,
    );

    if list_h > 0 {
        if lines.is_empty() {
            let msg = if search.input.value().trim().is_empty() {
                "No sessions — type a name or press Alt+N"
            } else {
                "No matching sessions"
            };
            let msg_w = T::display_width(msg);
            let pad = (body.width as usize).saturating_sub(msg_w) / 2;
            T::render_spans(
                buf,
                body.x,
                list_y + (list_h as u16) / 3,
                body.width,
                vec![Span::raw(" ".repeat(pad)), T::span_fg(msg, T::OV1)],
                None,
            );
        } else {
            let v_start = vp.scroll;
            let v_end = vp.scroll + list_h;
            let mid_sub = card_h / 2;

            for (line, span) in lines.iter().zip(vp.spans.iter()) {
                if span.row_end <= v_start || span.row_start >= v_end {
                    continue;
                }
                let vis_top = span.row_start.max(v_start);
                let vis_bot = span.row_end.min(v_end);
                let sub_rows = (vis_top - span.row_start)..(vis_bot - span.row_start);
                let screen_y = list_y + (vis_top - v_start) as u16;
                let pill_hit = draw_visual_line(
                    buf,
                    body.x,
                    body.width,
                    card_h,
                    line,
                    sub_rows.clone(),
                    screen_y,
                    search,
                    view,
                );
                if let VisualLine::Item { item, .. } = line {
                    hit_map.palette_rows.push(Hit {
                        rect: Rect::new(body.x, screen_y, body.width, (vis_bot - vis_top) as u16),
                        target: item.key.clone(),
                    });
                    if let Some((pill_x, pill_w)) = pill_hit
                        && sub_rows.contains(&mid_sub)
                    {
                        let mid_y = screen_y + (mid_sub - sub_rows.start) as u16;
                        hit_map.search_inline_host_pill = Some(Rect::new(pill_x, mid_y, pill_w, 1));
                    }
                }
            }
        }
    }

    if show_footer {
        let div_y = body.bottom() - 2;
        let div_x = body.x + 1;
        let div_w = body.width.saturating_sub(2);
        if div_w > 0 {
            T::render_spans(
                buf,
                div_x,
                div_y,
                div_w,
                vec![T::span_fg(
                    T::VG_FRAME_H.to_string().repeat(div_w as usize),
                    T::DIVIDER,
                )],
                None,
            );
        }
        draw_footer(
            buf,
            Rect::new(body.x, body.bottom() - 1, body.width, 1),
            search,
            view,
            hit_map,
        );
    }

    (vp.scroll, cursor_xy)
}
