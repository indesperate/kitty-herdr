use super::{
    FrameView,
    card::{card_surface_bg, push_session_attach_icon},
    overlays::render_text_input_field,
    scroll_indicator_spans,
};
use crate::hub::model::{
    CLOSE_SLOT, Hit, HitMap, MACHINE_LOCAL, SearchState, entry_machine, host_visual,
    resolve_pane_program_icon, session_highest_status, tucked_hidden_total,
};
use crate::hub::search::{CreateSpec, HighlightStyle, SearchItem, SearchTarget};
use crate::hub::tiles::format_pane_tile_label;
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
        is_current: bool,
    },
    Item {
        abs_idx: usize,
        item: &'a SearchItem,
    },
}

pub(super) fn render_compact_input_bar(
    buf: &mut Buffer,
    area: Rect,
    input: &tui_input::Input,
    placeholder: &str,
    clear_hovered: bool,
    clear_hit: &mut Option<Rect>,
) -> Option<(u16, u16)> {
    if area.width < 6 || area.height == 0 {
        return None;
    }
    let bg = T::SURFACE0;
    let prefix = vec![
        T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{}{}", T::ICON_SEARCH, T::icon_gap(T::ICON_SEARCH)),
            Some(T::CYAN),
            Some(bg),
            true,
        ),
        T::span_styled(" ", None, Some(bg), false),
    ];
    let prefix_w = T::spans_width(&prefix);
    let query = input.value();
    let has_clear = !query.is_empty() && (area.width as usize) >= prefix_w + 8;
    let right_w = if has_clear { 3 } else { 1 };

    T::render_spans(buf, area.x, area.y, area.width, prefix, Some(bg));

    if has_clear {
        let clear_x = area.right() - 3;
        let clear_fg = if clear_hovered { T::RED } else { T::OV1 };
        T::render_spans(
            buf,
            clear_x,
            area.y,
            3,
            vec![T::span_styled(
                CLOSE_SLOT,
                Some(clear_fg),
                Some(bg),
                clear_hovered,
            )],
            Some(bg),
        );
        *clear_hit = Some(Rect::new(clear_x, area.y, 3, 1));
    }

    let field_w = (area.width as usize)
        .saturating_sub(prefix_w + right_w)
        .max(1) as u16;
    let text_x = area.x + prefix_w as u16;
    let cursor = render_text_input_field(
        buf,
        Rect::new(text_x, area.y, field_w, 1),
        input,
        placeholder,
        bg,
    );
    let cx = text_x + cursor as u16;
    (cx < area.right() && area.y < buf.area.bottom()).then_some((cx, area.y))
}

fn build_host_target_pill(
    machine_key: &str,
    locked: bool,
    hovered: bool,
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
        T::pill_left(bg),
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
    spans.push(T::pill_right(bg));
    let w = T::spans_width(&spans);
    (spans, w)
}

fn draw_host_header(
    buf: &mut Buffer,
    area: Rect,
    machine_key: &str,
    label: &str,
    is_current: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let is_local = machine_key.is_empty();
    let (icon, col) = host_visual(is_local, false);
    let mut spans = vec![
        Span::raw(" "),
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
    if is_current {
        spans.push(T::span_fg(" · current", T::OV0));
    }
    T::render_spans(buf, area.x, area.y, area.width, spans, None);
}

fn build_state_right_spans(
    raw_st: &str,
    progress: Option<i64>,
    is_tucked: bool,
    is_current_session: bool,
    bg: Color,
    frame: usize,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if T::is_program_status(raw_st) {
        let (glyph, mut col) = T::state_glyph_with_progress(raw_st, progress, frame);
        if is_tucked && raw_st == "working" {
            col = T::SURFACE2;
        }
        let bold = matches!(raw_st, "error" | "blocked");
        spans.push(T::span_styled(
            format!(" {glyph}"),
            Some(col),
            Some(bg),
            bold,
        ));
        if raw_st == "working"
            && let Some(pct) = progress
        {
            spans.push(T::span_styled(
                format!("{pct}%"),
                Some(T::SUB0),
                Some(bg),
                false,
            ));
        }
    }
    if is_current_session {
        spans.push(T::span_styled(
            format!(" {}", T::ICON_CHECK),
            Some(T::GREEN),
            Some(bg),
            true,
        ));
    }
    if !spans.is_empty() {
        spans.push(T::span_styled(" ", None, Some(bg), false));
    }
    spans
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
    let ctrl = view.ctrl;
    let query = search.input.value();
    let tw = area.width as usize;

    if let SearchTarget::Create(spec) = &item.target {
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
            T::span_styled(" + ", Some(T::GREEN), Some(bg), true),
            T::span_styled("create ", Some(T::TEXT), Some(bg), is_sel),
        ];
        let (pill, pill_w) = build_host_target_pill(
            spec.machine_key(),
            spec.explicit_host,
            ctrl.hover.search_host_pill,
        );
        let name_budget = tw.saturating_sub(T::spans_width(&left) + pill_w + 4).max(2);
        left.push(T::span_styled(
            format!("\"{}\"", T::truncate(&spec.name, name_budget)),
            Some(T::GREEN),
            Some(bg),
            true,
        ));
        let gap = tw.saturating_sub(T::spans_width(&left) + pill_w + 1);
        if gap > 0 {
            left.push(T::span_styled(" ".repeat(gap), None, Some(bg), false));
        }
        let pill_x = area.x + T::spans_width(&left) as u16;
        left.extend(pill);
        left.push(T::span_styled(" ", None, Some(bg), false));
        T::render_spans(buf, area.x, area.y, area.width, left, Some(bg));
        if !spec.explicit_host && pill_x < area.right() {
            hit_map.search_host_pills.push(Hit {
                rect: Rect::new(
                    pill_x,
                    area.y,
                    (pill_w as u16).min(area.right() - pill_x),
                    1,
                ),
                target: (),
            });
        }
        hit_map.search_rows.push(Hit {
            rect: area,
            target: item.key.clone(),
        });
        return;
    }

    let sess = &item.session_entry;
    let is_open = sess.is_open();
    let is_tucked = sess.is_tucked_hidden();
    let is_current_session =
        !ctrl.snapshot.current_session.is_empty() && sess.session == ctrl.snapshot.current_session;

    let (raw_st, progress, urgent_msg) = match &item.target {
        SearchTarget::Session { .. } => {
            let st = session_highest_status(sess);
            let osc = item
                .preview_pane
                .as_ref()
                .and_then(|p| view.osc_by_hc.get(p.hc_id.as_str()).copied());
            let prog = osc
                .and_then(|o| o.progress)
                .or_else(|| item.preview_pane.as_ref().and_then(|p| p.progress));
            let msg = if matches!(st, "error" | "blocked") {
                osc.map(|o| {
                    if !o.msg.is_empty() {
                        o.msg.as_str()
                    } else {
                        o.title.as_str()
                    }
                })
                .filter(|s| !s.is_empty())
            } else {
                None
            };
            (st, prog, msg)
        }
        SearchTarget::Pane { pane, .. } => {
            let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
            let (st, prog) = match osc {
                Some(o) => (o.state.as_str(), o.progress.or(pane.progress)),
                None => (pane.state.as_str(), pane.progress),
            };
            (if T::is_program_status(st) { st } else { "" }, prog, None)
        }
        SearchTarget::Create(_) => unreachable!(),
    };

    let bg = card_surface_bg(raw_st, is_tucked, is_sel, true, false, ctrl.anim_frame);
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
    ];
    push_session_attach_icon(&mut left, is_open, sess.hidden, is_sel, bg);

    let right = build_state_right_spans(
        raw_st,
        progress,
        is_tucked,
        matches!(item.target, SearchTarget::Session { .. }) && is_current_session,
        bg,
        ctrl.anim_frame,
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
    match &item.target {
        SearchTarget::Session { .. } => {
            let sess_budget = tw
                .saturating_sub(T::spans_width(&left) + right_w + 1)
                .max(2);
            let truncated = T::truncate(short_sess, sess_budget);
            left.extend(engine.highlight_session_under_host(
                query,
                machine_opt.unwrap_or("local"),
                &truncated,
                hl(sess_fg, (is_open || is_sel) && !is_tucked),
            ));
            if let Some(msg) = urgent_msg {
                let rem = tw.saturating_sub(T::spans_width(&left) + right_w + 4);
                if rem >= 6 {
                    let msg_col = if raw_st == "error" { T::RED } else { T::YELLOW };
                    left.push(T::span_styled(" · ", Some(msg_col), Some(bg), false));
                    left.push(T::span_styled(
                        T::truncate(msg, rem),
                        Some(msg_col),
                        Some(bg),
                        false,
                    ));
                }
            }
        }
        SearchTarget::Pane { pane, .. } => {
            let sess_budget = tw
                .saturating_sub(T::spans_width(&left) + right_w + 1)
                .clamp(2, 18);
            let truncated = T::truncate(short_sess, sess_budget);
            left.extend(engine.highlight_spans(query, &truncated, false, hl(sess_fg, true)));
            let rem = tw.saturating_sub(T::spans_width(&left) + right_w + 1);
            if rem >= 8 {
                let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
                let (pi, pc) = resolve_pane_program_icon(Some(pane), osc);
                left.push(T::span_styled(" › ", Some(T::CYAN), Some(bg), true));
                left.push(T::span_styled(
                    format!("{pi}{}", T::icon_gap(pi)),
                    Some(pc),
                    Some(bg),
                    false,
                ));
                let label_budget = tw.saturating_sub(T::spans_width(&left) + right_w + 1);
                if label_budget >= 3 {
                    let raw_label =
                        format_pane_tile_label(pane, machine_opt.is_some(), label_budget);
                    let label = T::truncate(&raw_label, label_budget);
                    left.extend(engine.highlight_spans(
                        query,
                        &label,
                        false,
                        hl(if is_sel { T::SUB1 } else { T::SUB0 }, false),
                    ));
                }
            }
        }
        SearchTarget::Create(_) => unreachable!(),
    }
    drop(engine);

    let gap = tw.saturating_sub(T::spans_width(&left) + right_w);
    if gap > 0 {
        left.push(T::span_styled(" ".repeat(gap), None, Some(bg), false));
    }
    left.extend(right);
    T::render_spans(buf, area.x, area.y, area.width, left, Some(bg));
    hit_map.search_rows.push(Hit {
        rect: area,
        target: item.key.clone(),
    });
}

fn draw_footer(
    buf: &mut Buffer,
    area: Rect,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let ctrl = view.ctrl;
    let tw = area.width as usize;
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

    let (pill, pill_w) = build_host_target_pill(target_key, false, ctrl.hover.search_host_pill);
    let label_fg = if ctrl.hover.search_footer_create {
        T::GREEN
    } else {
        T::TEXT
    };
    let mut spans = vec![
        T::span_styled(" + ", Some(T::GREEN), None, true),
        T::span_styled(
            T::truncate(&label_txt, tw.saturating_sub(pill_w + 5).max(4)),
            Some(label_fg),
            None,
            ctrl.hover.search_footer_create,
        ),
    ];
    let left_w = T::spans_width(&spans);
    hit_map.search_footer_create = Some(Rect::new(
        area.x,
        area.y,
        (left_w as u16).min(area.width),
        1,
    ));

    let gap = tw.saturating_sub(left_w + pill_w + 1);
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
    }
    let pill_x = area.x + T::spans_width(&spans) as u16;
    spans.extend(pill);
    T::render_spans(buf, area.x, area.y, area.width, spans, None);
    if pill_x < area.right() {
        hit_map.search_host_pills.push(Hit {
            rect: Rect::new(
                pill_x,
                area.y,
                (pill_w as u16).min(area.right() - pill_x),
                1,
            ),
            target: (),
        });
    }
}

/// Render the compact single-column `Alt+K` Session Switcher float (no side Peek pane).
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

    let cur_machine = if ctrl.snapshot.current_session.is_empty() {
        MACHINE_LOCAL
    } else {
        split_session_display(&ctrl.snapshot.current_session)
            .0
            .unwrap_or(MACHINE_LOCAL)
    };

    // Build visual lines: machine headers + 1-row session/pane items + optional inline create row.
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
        let m_key = entry_machine(&item.session_entry);
        if last_host != Some(m_key) {
            let label = if m_key.is_empty() { "local" } else { m_key };
            lines.push(VisualLine::HostHeader {
                machine_key: m_key,
                label,
                is_current: m_key == cur_machine,
            });
            last_host = Some(m_key);
        }
        if idx == search.sel_idx {
            sel_line_idx = Some(lines.len());
        }
        lines.push(VisualLine::Item { abs_idx: idx, item });
    }

    let show_footer = body.height >= 6;
    let footer_rows: u16 = if show_footer { 2 } else { 0 };
    let input_rows: u16 = if body.height >= 2 { 2 } else { 1 };
    let list_y = body.y + input_rows;
    let list_h = body.height.saturating_sub(input_rows + footer_rows) as usize;

    let max_scroll = lines.len().saturating_sub(list_h);
    let mut scroll = search.scroll.min(max_scroll);
    if search.reveal_selection
        && let Some(sel_line) = sel_line_idx
        && list_h > 0
    {
        if sel_line < scroll {
            scroll = sel_line;
            if scroll > 0 && matches!(lines[scroll - 1], VisualLine::HostHeader { .. }) {
                scroll -= 1;
            }
        } else if sel_line >= scroll + list_h {
            scroll = sel_line + 1 - list_h;
        }
    }
    scroll = scroll.min(max_scroll);
    hit_map.search_max_scroll = max_scroll;
    hit_map.search_page_step = list_h.saturating_sub(1).max(1);

    // Top glass border: `ICON_SEARCH sessions` on left, `N/M` + clickable `👻 K` + scroll arrows on right.
    let left_hdr = vec![
        T::span_styled(T::ICON_SEARCH, Some(T::CYAN), None, true),
        T::span_styled("sessions", Some(T::CYAN), None, true),
    ];
    let mut right_hdr = Vec::new();
    let count_txt = if search.results.is_empty() {
        "0".to_owned()
    } else {
        format!("{}/{}", search.sel_idx + 1, search.results.len())
    };
    right_hdr.push(T::span_fg(
        count_txt,
        if search.results.is_empty() {
            T::OV0
        } else {
            T::SUB0
        },
    ));

    let tucked = tucked_hidden_total(&ctrl.snapshot);
    let show_hidden = ctrl.snapshot.show_hidden;
    let mut ghost_offset_from_right_start = 0usize;
    let mut ghost_w = 0usize;
    if tucked > 0 || show_hidden {
        right_hdr.push(Span::raw(" "));
        ghost_offset_from_right_start = T::spans_width(&right_hdr);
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
    let scroll_hint = scroll_indicator_spans(scroll > 0, scroll < max_scroll, true);
    if !scroll_hint.is_empty() {
        right_hdr.push(Span::raw(" "));
        right_hdr.extend(scroll_hint);
    }
    if ghost_w > 0 && area.width >= 4 {
        let inner = (area.width - 2) as usize;
        let lw = T::spans_width(&left_hdr);
        let rw = T::spans_width(&right_hdr);
        if inner >= 2 + lw + 1 + rw + 3 {
            let rx = area.right() - 3 - rw as u16 + ghost_offset_from_right_start as u16;
            hit_map.hidden_toggle = Some(Rect::new(rx, area.y, ghost_w as u16, 1));
        }
    }

    T::draw_glass_frame(buf, area, T::CYAN, left_hdr, right_hdr, None);

    if body.is_empty() {
        return (scroll, None);
    }

    let cursor_xy = render_compact_input_bar(
        buf,
        Rect::new(body.x, body.y, body.width, 1),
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
            for (vi, line) in lines.iter().skip(scroll).take(list_h).enumerate() {
                let row_rect = Rect::new(body.x, list_y + vi as u16, body.width, 1);
                match line {
                    VisualLine::HostHeader {
                        machine_key,
                        label,
                        is_current,
                    } => {
                        draw_host_header(
                            buf,
                            row_rect,
                            machine_key,
                            label,
                            *is_current,
                            query,
                            view,
                        );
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
            }
        }
    }

    if show_footer {
        let div_y = body.bottom() - 2;
        T::render_spans(
            buf,
            body.x,
            div_y,
            body.width,
            vec![T::span_fg("─".repeat(body.width as usize), T::DIVIDER)],
            None,
        );
        draw_footer(
            buf,
            Rect::new(body.x, body.bottom() - 1, body.width, 1),
            search,
            view,
            hit_map,
        );
    }

    (scroll, cursor_xy)
}
