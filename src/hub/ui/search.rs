use super::{
    FrameView,
    card::{
        CardSlice, StatusBadgeSpec, build_status_badge, card_surface_bg, current_session_pill,
        draw_rounded_card_clipped, push_session_attach_icon,
    },
    chrome::{HiddenHeaderSpec, build_hidden_header_right, scroll_indicator_spans},
    palette::{layout_palette_strip, render_compact_input_bar},
};
use crate::hub::model::{
    Hit, HitMap, MACHINE_LOCAL, SearchState, entry_machine, offline_machine_set,
    resolve_pane_program_icon, session_highest_status,
};
use crate::hub::search::{CreateSpec, HighlightStyle, SearchItem, SearchTarget};
use crate::hub::tiles::format_pane_tile_label;
use crate::protocol::{StatusEntry, StatusSnapshot};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
    text::Span,
};

const SEARCH_PLACEHOLDER: &str = "filter or create (host:name)…";

fn tucked_hidden_total(snapshot: &StatusSnapshot) -> usize {
    let offline = offline_machine_set(snapshot);
    snapshot
        .entries
        .iter()
        .filter(|e| {
            e.section == "session" && e.is_tucked_hidden() && !offline.contains(entry_machine(e))
        })
        .count()
}

enum VisualLine<'a> {
    HostHeader {
        machine_key: &'a str,
        label: &'a str,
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
    query: &str,
    view: &FrameView<'_>,
) {
    let is_local = machine_key.is_empty();
    let (icon, col) = T::host_visual(is_local, false);
    let mut spans = vec![
        Span::raw("  "),
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(col),
            None,
            false,
        ),
    ];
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
    T::render_spans(buf, area.x, area.y, area.width, spans, None);
}

fn build_state_right_spans(
    is_current_session: bool,
    badge: StatusBadgeSpec<'_>,
) -> Vec<Span<'static>> {
    let status_spans = build_status_badge(badge);
    if !is_current_session {
        return status_spans;
    }
    let mut spans = current_session_pill(badge.bg, status_spans.is_empty());
    spans.extend(status_spans);
    spans
}

fn italic_span(text: impl Into<String>, fg: Color, bg: Option<Color>, bold: bool) -> Span<'static> {
    let mut sp = T::span_styled(text, Some(fg), bg, bold);
    sp.style = sp.style.add_modifier(Modifier::ITALIC);
    sp
}

fn action_plus_color(active: bool) -> Color {
    if active {
        T::GREEN
    } else {
        T::mix_rgb(T::OV1, T::GREEN, 0.55)
    }
}

/// Draw a create/new-session action row: unboxed transparent row at rest (never mistaken for an
/// existing `#181825` session card) and lifting cleanly into a rounded soft-green card when selected.
fn draw_action_row_clipped(
    buf: &mut Buffer,
    slice: CardSlice,
    mut content: Vec<Span<'static>>,
    badge: Vec<Span<'static>>,
    bg: Option<Color>,
) {
    if let Some(bg) = bg {
        draw_rounded_card_clipped(buf, slice, content, badge, bg);
        return;
    }
    let sub_rows = slice.sub_rows();
    if sub_rows.is_empty() || slice.width_outer == 0 || slice.card_h == 0 {
        return;
    }
    let mid_sub = slice.card_h / 2;
    let Some(y) = slice.screen_y_for_sub_row(mid_sub) else {
        return;
    };
    if y >= buf.area.bottom() {
        return;
    }
    let width = slice.width_outer.saturating_sub(2);
    let (x, w) = if width == 0 {
        (slice.x_outer, slice.width_outer)
    } else {
        (slice.x_outer + 1, width)
    };
    if !badge.is_empty() {
        let inner_w = usize::from(w).max(4);
        let badge_w = T::spans_width(&badge);
        let padding = inner_w.saturating_sub(T::spans_width(&content) + badge_w);
        if padding > 0 {
            content.push(Span::raw(" ".repeat(padding)));
        }
        content.extend(badge);
    }
    T::render_spans(buf, x, y, w, content, None);
}

fn draw_create_row(
    buf: &mut Buffer,
    slice: CardSlice,
    spec: &CreateSpec,
    is_sel: bool,
    view: &FrameView<'_>,
) -> Option<(u16, u16)> {
    let cw = slice.width_outer.saturating_sub(2) as usize;
    let bg = is_sel.then(|| T::blend(T::GREEN, 0.16));
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::GREEN), bg, true)
        } else {
            T::span_styled(" ", None, bg, false)
        },
        T::span_styled(" ", None, bg, false),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(action_plus_color(is_sel)),
            bg,
            is_sel,
        ),
        italic_span("Create ", if is_sel { T::TEXT } else { T::SUB1 }, bg, is_sel),
    ];
    let locked = !view.ctrl.can_cycle_search_host(Some(spec));
    let (pill, pill_w) = build_host_target_pill(
        spec.machine_key(),
        locked,
        view.ctrl.hover.search_inline_host_pill,
        bg,
    );
    let hint_fg = if is_sel { T::GREEN } else { T::OV0 };
    let mut right = vec![T::span_styled("↵ ", Some(hint_fg), bg, false)];
    let hint_w = T::spans_width(&right);
    right.extend(pill);
    right.push(T::span_styled(" ", None, bg, false));
    let right_w = T::spans_width(&right);

    let name_budget = cw
        .saturating_sub(T::spans_width(&left) + right_w + 3)
        .max(2);
    left.push(T::span_styled(
        format!("\"{}\"", T::truncate(&spec.name, name_budget)),
        Some(T::GREEN),
        bg,
        true,
    ));

    let card_x = slice.x_outer + 1;
    let inner_w = cw.max(4);
    let left_w = T::spans_width(&left);
    let right_x = card_x + left_w.max(inner_w.saturating_sub(right_w)) as u16;
    let pill_x = right_x + hint_w as u16;
    let outer_right = slice.x_outer + slice.width_outer;

    draw_action_row_clipped(buf, slice, left, right, bg);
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

fn draw_session_match_row(
    buf: &mut Buffer,
    slice: CardSlice,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let ctrl = view.ctrl;
    let cw = slice.width_outer.saturating_sub(2) as usize;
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
    draw_rounded_card_clipped(buf, slice, left, right, bg);
}

fn draw_pane_match_row(
    buf: &mut Buffer,
    slice: CardSlice,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let SearchTarget::Pane { pane, .. } = &item.target else {
        return;
    };
    let ctrl = view.ctrl;
    let cw = slice.width_outer.saturating_sub(2) as usize;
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

    draw_rounded_card_clipped(buf, slice, left, right, bg);
}

fn draw_new_on_machine_row(buf: &mut Buffer, slice: CardSlice, machine: &str, is_sel: bool) {
    let cw = slice.width_outer.saturating_sub(2) as usize;
    let bg = is_sel.then(|| T::blend(T::GREEN, 0.16));
    let hint_fg = if is_sel { T::GREEN } else { T::OV0 };
    let right = vec![T::span_styled("↵ create ", Some(hint_fg), bg, false)];
    let right_w = T::spans_width(&right);
    let label_budget = cw.saturating_sub(5 + right_w + 2).max(6);
    let label = T::truncate(&format!("Create session on {machine}"), label_budget);
    let left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::GREEN), bg, true)
        } else {
            T::span_styled(" ", None, bg, false)
        },
        T::span_styled(" ", None, bg, false),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(action_plus_color(is_sel)),
            bg,
            is_sel,
        ),
        italic_span(label, if is_sel { T::GREEN } else { T::OV1 }, bg, is_sel),
    ];
    draw_action_row_clipped(buf, slice, left, right, bg);
}

fn draw_visual_line(
    buf: &mut Buffer,
    slice: CardSlice,
    line: &VisualLine<'_>,
    search: &SearchState,
    view: &FrameView<'_>,
) -> Option<(u16, u16)> {
    let query = search.input.value();
    match line {
        VisualLine::HostHeader { machine_key, label } => {
            if slice.contains_sub_row(0) {
                draw_host_header(
                    buf,
                    Rect::new(slice.x_outer, slice.screen_y, slice.width_outer, 1),
                    machine_key,
                    label,
                    query,
                    view,
                );
            }
            None
        }
        VisualLine::Item { abs_idx, item } => {
            let is_sel = *abs_idx == search.sel_idx;
            match &item.target {
                SearchTarget::Create(spec) => draw_create_row(buf, slice, spec, is_sel, view),
                SearchTarget::NewOnMachine { machine } => {
                    draw_new_on_machine_row(
                        buf,
                        slice,
                        machine.as_deref().unwrap_or(MACHINE_LOCAL),
                        is_sel,
                    );
                    None
                }
                SearchTarget::Session { .. } => {
                    draw_session_match_row(buf, slice, item, is_sel, query, view);
                    None
                }
                SearchTarget::Pane { .. } => {
                    draw_pane_match_row(buf, slice, item, is_sel, query, view);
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
            format!("Create \"{name}\""),
        ),
        None => (
            search.target_machine.as_str(),
            "Create random session".to_owned(),
        ),
    };

    let locked = !ctrl.can_cycle_search_host(search.create_spec.as_ref());
    let (pill, pill_w) =
        build_host_target_pill(target_key, locked, ctrl.hover.search_footer_host_pill, None);
    let hovered = ctrl.hover.search_footer_create;
    let mut spans = vec![
        Span::raw(" "),
        T::span_styled(
            format!("{}{}", T::ICON_PLUS, T::icon_gap(T::ICON_PLUS)),
            Some(action_plus_color(hovered)),
            None,
            hovered,
        ),
        italic_span(
            T::truncate(&label_txt, tw.saturating_sub(pill_w + 6).max(4)),
            if hovered { T::GREEN } else { T::OV1 },
            None,
            hovered,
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

/// Render the compact single-column `Alt+K` Session Switcher float inside Kitty's native 1pt rounded Crust shell.
pub(super) fn render_search_pane(
    buf: &mut Buffer,
    area: Rect,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Option<(u16, u16)>) {
    let ctrl = view.ctrl;
    T::clear_rect(buf, area);
    let header_rect = Rect::new(area.x, area.y, area.width, u16::from(area.height > 0));
    let body = Rect::new(
        area.x,
        area.y.saturating_add(1),
        area.width,
        area.height.saturating_sub(1),
    );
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
            lines.push(VisualLine::HostHeader {
                machine_key: m_key,
                label,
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
    let bar_gap: u16 = u16::from(body.height >= input_h + 6);
    let footer_rows: u16 = if show_footer { 2 + bar_gap } else { bar_gap };
    let list_y = body.y + input_h;
    let list_h = body.height.saturating_sub(input_h + footer_rows) as usize;
    let card_h: usize = if list_h >= 6 { 3 } else { 1 };

    let vp = layout_palette_strip(
        &lines,
        list_h,
        card_h,
        search.scroll,
        search.reveal_selection,
        sel_line_idx,
        |l| matches!(l, VisualLine::HostHeader { .. }),
    );
    hit_map.palette_max_scroll = vp.max_scroll;
    hit_map.palette_page_step = vp.page_step;

    // Clean unboxed top header: Rex Session capsule + `sessions` on left, clickable `👻 K` + scroll arrows on right.
    let sess_icon = T::session_rex_icon(
        split_session_display(&ctrl.snapshot.current_session)
            .0
            .is_some(),
    );
    let left_hdr = vec![
        T::span_styled(sess_icon, Some(T::TEXT), None, false),
        T::span_styled(
            format!("{}sessions", T::icon_gap(sess_icon)),
            Some(T::TEXT),
            None,
            true,
        ),
    ];
    let right_hdr = build_hidden_header_right(
        HiddenHeaderSpec {
            header_rect,
            inset: 1,
            left_w: T::spans_width(&left_hdr),
            tucked: tucked_hidden_total(&ctrl.snapshot),
            show_hidden: ctrl.snapshot.show_hidden,
            bg: None,
        },
        scroll_indicator_spans(vp.has_above, vp.has_below, true, None),
        hit_map,
    );

    T::draw_header_row(buf, header_rect, 1, left_hdr, right_hdr, None);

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
            let list_area = Rect::new(body.x, list_y, body.width, list_h as u16);
            let mid_sub = card_h / 2;

            for (line, slice) in vp.visible_slices(&lines, list_area, card_h) {
                let pill_hit = draw_visual_line(buf, slice, line, search, view);
                if let VisualLine::Item { item, .. } = line {
                    hit_map.palette_rows.push(Hit {
                        rect: slice.hit_rect(),
                        target: item.key.clone(),
                    });
                    if let Some((pill_x, pill_w)) = pill_hit
                        && let Some(mid_y) = slice.screen_y_for_sub_row(mid_sub)
                    {
                        hit_map.search_inline_host_pill = Some(Rect::new(pill_x, mid_y, pill_w, 1));
                    }
                }
            }
        }
    }

    if show_footer {
        let footer_y = body.bottom() - 1 - bar_gap;
        let div_y = footer_y - 1;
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
            Rect::new(body.x, footer_y, body.width, 1),
            search,
            view,
            hit_map,
        );
    }

    (vp.scroll, cursor_xy)
}
