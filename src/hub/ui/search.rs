use super::{
    FrameView,
    card::{card_surface_bg, draw_rounded_card, push_session_attach_icon},
    chrome::scroll_indicator_spans,
    palette::{layout_grouped_lines, render_compact_input_bar},
};
use crate::hub::model::{
    Hit, HitMap, MACHINE_LOCAL, SearchState, host_visual, resolve_pane_program_icon,
    session_highest_status, tucked_hidden_total,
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

const SEARCH_PLACEHOLDER: &str = "filter or create (host:name)…";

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
    let (icon, col) = host_visual(is_local, false);
    let bg = if hovered && !locked {
        T::blend(col, 0.30)
    } else {
        T::blend(col, 0.18)
    };
    let mut spans = vec![
        T::span_styled(T::VG_BTN_L.to_string(), Some(bg), outer_bg, false),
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
    spans.push(T::span_styled(
        T::VG_BTN_R.to_string(),
        Some(bg),
        outer_bg,
        false,
    ));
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
    let (icon, col) = host_visual(is_local, false);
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

struct SearchBadgeSpec<'a> {
    raw_st: &'a str,
    progress: Option<i64>,
    is_tucked: bool,
    is_current_session: bool,
    has_unseen: bool,
    bg: Color,
    frame: usize,
}

fn build_state_right_spans(spec: SearchBadgeSpec<'_>) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if spec.is_current_session {
        let pill_bg = T::SURFACE0;
        spans.push(T::span_styled(" ", None, Some(spec.bg), false));
        spans.push(T::span_styled(
            T::VG_BTN_L.to_string(),
            Some(pill_bg),
            Some(spec.bg),
            false,
        ));
        spans.push(T::span_styled(
            "current",
            Some(T::SUB0),
            Some(pill_bg),
            false,
        ));
        spans.push(T::span_styled(
            T::VG_BTN_R.to_string(),
            Some(pill_bg),
            Some(spec.bg),
            false,
        ));
    }
    if T::is_program_status(spec.raw_st) {
        if spec.has_unseen {
            spans.push(T::span_styled(
                format!(" {}", T::ICON_UNSEEN),
                Some(T::pulse_color(spec.raw_st, spec.frame)),
                Some(spec.bg),
                true,
            ));
        }
        let (glyph, mut col) = T::state_glyph_with_progress(spec.raw_st, spec.progress, spec.frame);
        if spec.is_tucked && spec.raw_st == "working" {
            col = T::SURFACE2;
        }
        let bold = matches!(spec.raw_st, "error" | "blocked");
        spans.push(T::span_styled(
            format!(" {glyph}"),
            Some(col),
            Some(spec.bg),
            bold,
        ));
    }
    if !spans.is_empty() {
        spans.push(T::span_styled(" ", None, Some(spec.bg), false));
    }
    spans
}

fn draw_create_row(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    spec: &CreateSpec,
    is_sel: bool,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let cw = area.width.saturating_sub(2) as usize;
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
    let (pill, pill_w) = build_host_target_pill(
        spec.machine_key(),
        spec.explicit_host,
        view.ctrl.hover.search_host_pill,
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

    let card_x = area.x + 1;
    let inner_w = cw.max(4);
    let left_w = T::spans_width(&left);
    let pill_x = card_x + left_w.max(inner_w.saturating_sub(right_w)) as u16;

    let mid_y = area.y + area.height / 2;
    draw_rounded_card(buf, area, left, right, bg);
    if !spec.explicit_host && pill_x < area.right().saturating_sub(1) {
        hit_map.search_host_pills.push(Hit {
            rect: Rect::new(
                pill_x,
                mid_y,
                (pill_w as u16).min(area.right().saturating_sub(1).saturating_sub(pill_x)),
                1,
            ),
            target: (),
        });
    }
    hit_map.search_rows.push(Hit {
        rect: area,
        target: item.key.clone(),
    });
}

fn finish_match_row(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    bg: Color,
    hit_map: &mut HitMap,
) {
    draw_rounded_card(buf, area, left, right, bg);
    hit_map.search_rows.push(Hit {
        rect: area,
        target: item.key.clone(),
    });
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
    area: Rect,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let ctrl = view.ctrl;
    let cw = area.width.saturating_sub(2) as usize;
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
    let has_unseen = view.unseen_sessions.contains(sess.session.as_str());
    let right = build_state_right_spans(SearchBadgeSpec {
        raw_st,
        progress,
        is_tucked,
        is_current_session,
        has_unseen,
        bg,
        frame: ctrl.anim_frame,
    });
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
    finish_match_row(buf, area, item, left, right, bg, hit_map);
}

fn draw_pane_match_row(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let SearchTarget::Pane { pane, .. } = &item.target else {
        return;
    };
    let ctrl = view.ctrl;
    let cw = area.width.saturating_sub(2) as usize;
    let sess = &item.session_entry;
    let is_open = sess.is_open();
    let is_tucked = sess.is_tucked_hidden();

    let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
    let (st, progress) = match osc {
        Some(o) => (o.state.as_str(), o.progress.or(pane.progress)),
        None => (pane.state.as_str(), pane.progress),
    };
    let raw_st = if T::is_program_status(st) { st } else { "" };
    let has_unseen = osc.map_or(pane.is_unseen_attention(), StatusEntry::is_unseen_attention);

    let bg = card_surface_bg(raw_st, is_tucked, is_sel, true, false, ctrl.anim_frame);
    let mut left = build_match_prefix(sess, is_sel, bg);
    let right = build_state_right_spans(SearchBadgeSpec {
        raw_st,
        progress,
        is_tucked,
        is_current_session: false,
        has_unseen,
        bg,
        frame: ctrl.anim_frame,
    });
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
        left.push(T::span_styled(" › ", Some(T::CYAN), Some(bg), true));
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

    finish_match_row(buf, area, item, left, right, bg, hit_map);
}

fn draw_new_on_machine_row(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    is_sel: bool,
    hit_map: &mut HitMap,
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
    finish_match_row(buf, area, item, left, Vec::new(), bg, hit_map);
}

fn draw_search_row(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    is_sel: bool,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let query = search.input.value();
    match &item.target {
        SearchTarget::Create(spec) => draw_create_row(buf, area, item, spec, is_sel, view, hit_map),
        SearchTarget::NewOnMachine { .. } => {
            draw_new_on_machine_row(buf, area, item, is_sel, hit_map)
        }
        SearchTarget::Session { .. } => {
            draw_session_match_row(buf, area, item, is_sel, query, view, hit_map)
        }
        SearchTarget::Pane { .. } => {
            draw_pane_match_row(buf, area, item, is_sel, query, view, hit_map)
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

    let (pill, pill_w) =
        build_host_target_pill(target_key, false, ctrl.hover.search_host_pill, None);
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
    if pill_x < x + w {
        hit_map.search_host_pills.push(Hit {
            rect: Rect::new(pill_x, area.y, (pill_w as u16).min((x + w) - pill_x), 1),
            target: (),
        });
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
    hit_map.search_box = body;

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
    let footer_rows: u16 = if show_footer { 2 } else { 0 };
    let list_y = body.y + input_h;
    let list_h = body.height.saturating_sub(input_h + footer_rows) as usize;
    let card_h: usize = if list_h >= 6 { 3 } else { 1 };

    let line_height = |l: &VisualLine<'_>| match l {
        VisualLine::HostHeader { .. } => 1,
        VisualLine::Item { .. } => card_h,
    };
    let vp = layout_grouped_lines(
        &lines,
        list_h,
        search.scroll,
        search.reveal_selection,
        sel_line_idx,
        line_height,
        |l| matches!(l, VisualLine::HostHeader { .. }),
    );
    hit_map.search_max_scroll = vp.max_scroll;
    hit_map.search_page_step = vp.visible_items.max(1);

    // Top glass border: `ICON_SEARCH sessions` on left, clickable `👻 K` + scroll arrows on right.
    let left_hdr = vec![
        T::span_styled(T::ICON_SEARCH, Some(T::CYAN), None, true),
        T::span_styled(
            format!("{}sessions", T::icon_gap(T::ICON_SEARCH)),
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
    let scroll_hint = scroll_indicator_spans(vp.scroll > 0, vp.visible_end < lines.len(), true);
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
        ctrl.hover.search_clear,
        &mut hit_map.search_clear,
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
            let query = search.input.value();
            let mut y = list_y;
            for line in &lines[vp.scroll..vp.visible_end] {
                let h = line_height(line) as u16;
                let row_rect = Rect::new(body.x, y, body.width, h);
                match line {
                    VisualLine::HostHeader { machine_key, label } => {
                        draw_host_header(buf, row_rect, machine_key, label, query, view);
                    }
                    VisualLine::Item { abs_idx, item } => {
                        draw_search_row(
                            buf,
                            row_rect,
                            item,
                            *abs_idx == search.sel_idx,
                            search,
                            view,
                            hit_map,
                        );
                    }
                }
                y += h;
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
                vec![T::span_fg("─".repeat(div_w as usize), T::DIVIDER)],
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
