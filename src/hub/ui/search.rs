use super::{
    FrameView, format_elapsed, is_unseen_attention, overlays::prompt_window,
    scroll_indicator_spans, summary_icon_span,
};
use crate::hub::model::{CLOSE_SLOT, Hit, HitMap, SearchState, highest_status, host_visual};
use crate::hub::search::{HighlightStyle, SearchItem, SearchTarget};
use crate::hub::tiles::format_pane_tile_label;
use crate::protocol::StatusEntry;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::{Color, Style},
    text::Span,
};

const SEARCH_PLACEHOLDER: &str = "host, session, app, title, cwd…";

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

fn resolve_pane_program_icon(
    pane: &StatusEntry,
    osc: Option<&StatusEntry>,
) -> (&'static str, Color) {
    for e in [osc, Some(pane)].into_iter().flatten() {
        if !e.app.is_empty() {
            return T::program_icon(&e.app);
        }
    }
    if !pane.title.is_empty() && pane.title != pane.hc_id && !T::is_title_dir_path(&pane.title) {
        return T::program_icon(&pane.title);
    }
    (T::ICON_TERM, T::OV1)
}

fn render_input_bar(
    buf: &mut Buffer,
    area: Rect,
    search: &SearchState,
    clear_hovered: bool,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    if area.width < 4 || area.height == 0 {
        return None;
    }
    let card_x = area.x + 1;
    let card_w = area.width.saturating_sub(2);
    if card_w < 4 {
        return None;
    }
    let bg = T::SURFACE0;
    let use_caps = area.height >= 3;
    let input_y = if use_caps { area.y + 1 } else { area.y };
    if use_caps {
        T::render_spans(
            buf,
            card_x,
            area.y,
            card_w,
            vec![T::card_cap_top(card_w as usize, bg)],
            None,
        );
        T::render_spans(
            buf,
            card_x,
            area.y + 2,
            card_w,
            vec![T::card_cap_bot(card_w as usize, bg)],
            None,
        );
    }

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
    let query = search.input.value();
    let has_clear = !query.is_empty() && (card_w as usize) >= prefix_w + 8;
    let right_w = if has_clear { 3 } else { 1 };

    // Paint uniform input card surface + left prefix.
    T::render_spans(buf, card_x, input_y, card_w, prefix, Some(bg));

    if has_clear {
        let clear_x = card_x + card_w - 3;
        let clear_fg = if clear_hovered { T::RED } else { T::OV1 };
        T::render_spans(
            buf,
            clear_x,
            input_y,
            3,
            vec![T::span_styled(
                CLOSE_SLOT,
                Some(clear_fg),
                Some(bg),
                clear_hovered,
            )],
            Some(bg),
        );
        hit_map.search_clear = Some(Rect::new(clear_x, input_y, 3, 1));
    }

    let field_w = (card_w as usize).saturating_sub(prefix_w + right_w).max(1);
    let text_x = card_x + prefix_w as u16;
    let (visible, cursor) = prompt_window(&search.input, field_w);
    if buf.area.contains((text_x, input_y).into()) {
        let empty = query.is_empty();
        let placeholder = empty.then(|| T::truncate(SEARCH_PLACEHOLDER, field_w));
        let style = T::mk_style(
            Some(if empty { T::OV0 } else { T::TEXT }),
            Some(bg),
            !empty,
            None,
        );
        buf.set_stringn(
            text_x,
            input_y,
            placeholder.as_deref().unwrap_or(visible),
            field_w,
            style,
        );
    }

    let cx = text_x + cursor as u16;
    (cx < area.right().saturating_sub(1) && input_y < buf.area.bottom()).then_some((cx, input_y))
}

fn draw_search_card(
    buf: &mut Buffer,
    area: Rect,
    item: &SearchItem,
    abs_idx: usize,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let digit = (abs_idx < 9).then_some(abs_idx + 1);
    let is_sel = abs_idx == search.sel_idx;
    let query = search.input.value();
    let ctrl = view.ctrl;
    let width = area.width.saturating_sub(2);
    let inner_w = usize::from(width).max(4);
    let sess = &item.session_entry;
    let is_open = sess.state == "open";
    let is_tucked = sess.hidden && !is_open;
    let is_hov = !is_sel && ctrl.hover.search_row == item.key;

    let (raw_st, unseen, elapsed) = match &item.target {
        SearchTarget::Session { .. } => {
            let st = highest_status(
                sess.status_counts
                    .iter()
                    .filter(|(_, cnt)| *cnt > 0)
                    .map(|(st, _)| st.as_str()),
            );
            let u = view.unseen_sessions.contains(sess.session.as_str());
            (st, u, None)
        }
        SearchTarget::Pane { pane, .. } => {
            let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
            let (st, u, since_ms) = match osc {
                Some(o) => (o.state.as_str(), is_unseen_attention(o), o.status_since_ms),
                None => (pane.state.as_str(), pane.unseen, pane.status_since_ms),
            };
            let norm_st = if T::is_program_status(st) { st } else { "" };
            let dur = (!norm_st.is_empty())
                .then(|| format_elapsed(since_ms, view.now_ms))
                .flatten();
            (norm_st, u, dur)
        }
    };

    let bg_st = if is_tucked && raw_st == "working" {
        ""
    } else {
        raw_st
    };
    let bg = T::surface_bg(bg_st, ctrl.anim_frame, is_sel, true, is_hov);

    let mut content =
        T::card_gutter_dim(digit, is_sel, is_hov, true, bg, T::VG_GUTTER_BAR, is_tucked);

    let (att_icon, mut att_col) = T::session_icon(is_open, sess.hidden);
    if is_tucked && is_sel {
        att_col = T::SUB1;
    }
    content.push(T::span_styled(
        format!("{att_icon}{}", T::icon_gap(att_icon)),
        Some(att_col),
        Some(bg),
        false,
    ));

    // Build right-aligned status badge first so we know exact remaining width.
    let mut badge: Vec<Span<'static>> = Vec::new();
    if let Some(mut st_seg) = summary_icon_span(raw_st, bg, ctrl.anim_frame) {
        if is_tucked && raw_st == "working" {
            st_seg.style = Style::default().fg(T::SURFACE2).bg(bg);
        }
        if unseen && inner_w >= 24 {
            badge.push(T::span_styled(
                " ●",
                Some(T::pulse_color(raw_st, ctrl.anim_frame)),
                Some(bg),
                true,
            ));
        }
        if let Some(ref dur) = elapsed
            && inner_w >= 38
        {
            badge.push(T::span_styled(
                format!(" {dur}"),
                Some(if unseen { T::SUB0 } else { T::OV1 }),
                Some(bg),
                false,
            ));
        }
        badge.push(st_seg);
        badge.push(T::span_styled(" ", None, Some(bg), false));
    }
    let badge_w = T::spans_width(&badge);

    let (machine_opt, short_sess) = split_session_display(&sess.session);
    let is_local = machine_opt.is_none();
    let host_label = machine_opt.unwrap_or("local");

    let mut engine = ctrl.search_engine.borrow_mut();

    // Host prefix (`💻 local:` or `󰒋 vps:`) + session name with combined CYAN match highlights.
    let show_host = inner_w >= 26 || !is_local;
    let host_part = if show_host {
        let (h_icon, h_col) = host_visual(is_local, false);
        if inner_w >= 26 {
            content.push(T::span_styled(
                format!("{h_icon}{}", T::icon_gap(h_icon)),
                Some(h_col),
                Some(bg),
                false,
            ));
        }
        let host_fg = if is_local {
            if is_sel { T::SUB1 } else { T::OV1 }
        } else {
            T::MAUVE
        };
        let host_max = if inner_w >= 44 { 14 } else { 8 };
        Some((
            T::truncate(host_label, host_max),
            host_fg,
            !is_local && is_sel,
        ))
    } else {
        None
    };

    let host_extra_w = host_part
        .as_ref()
        .map_or(0, |(h, _, _)| T::display_width(h) + 1);
    let used_before_sess = T::spans_width(&content) + host_extra_w;
    let sess_budget = inner_w
        .saturating_sub(used_before_sess + badge_w + 1)
        .clamp(2, 22);
    let sess_trunc = T::truncate(short_sess, sess_budget);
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
    content.extend(
        engine.highlight_host_and_session(
            query,
            host_part
                .as_ref()
                .map(|(h, fg, bold)| (h.as_str(), *fg, *bold)),
            T::SURFACE2,
            &sess_trunc,
            hl(sess_fg, is_open || is_sel),
        ),
    );

    // Detail tail: deep-pane ` › <icon> <pane label>  <cwd>` or session ` · <icon> <default pane>`.
    let rem = inner_w.saturating_sub(T::spans_width(&content) + badge_w + 1);
    match &item.target {
        SearchTarget::Pane { pane, .. } if rem >= 8 => {
            let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
            let (pi, pc) = resolve_pane_program_icon(pane, osc);
            content.push(T::span_styled(" › ", Some(T::CYAN), Some(bg), true));
            content.push(T::span_styled(
                format!("{pi}{}", T::icon_gap(pi)),
                Some(pc),
                Some(bg),
                false,
            ));
            let after_icon_rem = inner_w.saturating_sub(T::spans_width(&content) + badge_w + 1);
            if after_icon_rem >= 3 {
                let raw_label = format_pane_tile_label(pane, !is_local, after_icon_rem);
                // Reserve space for short_cwd when query or width benefits and label doesn't already include it.
                let cwd_src = osc
                    .map(|o| o.cwd.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(pane.cwd.as_str());
                let want_cwd = !cwd_src.is_empty() && after_icon_rem >= 24;
                let short_cwd = if want_cwd {
                    T::short_cwd(cwd_src, (after_icon_rem / 3).clamp(8, 20), !is_local)
                } else {
                    String::new()
                };
                let show_cwd = !short_cwd.is_empty() && !raw_label.contains(&short_cwd);
                let cwd_reserve = if show_cwd {
                    2 + T::display_width(&short_cwd)
                } else {
                    0
                };
                let lbl_budget = after_icon_rem.saturating_sub(cwd_reserve).max(3);
                let lbl_trunc = T::truncate(&raw_label, lbl_budget);
                let pane_fg = if is_sel { T::TEXT } else { T::SUB1 };
                content.extend(engine.highlight_spans(
                    query,
                    &lbl_trunc,
                    false,
                    hl(pane_fg, is_sel),
                ));
                if show_cwd {
                    let left_for_cwd =
                        inner_w.saturating_sub(T::spans_width(&content) + badge_w + 1);
                    if left_for_cwd >= 6 {
                        content.push(T::span_styled("  ", None, Some(bg), false));
                        let cwd_fit = T::truncate(&short_cwd, left_for_cwd - 2);
                        content.extend(engine.highlight_spans(
                            query,
                            &cwd_fit,
                            true,
                            hl(T::OV1, false),
                        ));
                    }
                }
            }
        }
        SearchTarget::Session { .. } if rem >= 10 => {
            if let Some(ref pane) = item.preview_pane {
                let osc = view.osc_by_hc.get(pane.hc_id.as_str()).copied();
                let (pi, pc) = resolve_pane_program_icon(pane, osc);
                content.push(T::span_styled(" · ", Some(T::SURFACE2), Some(bg), false));
                content.push(T::span_styled(
                    format!("{pi}{}", T::icon_gap(pi)),
                    Some(pc),
                    Some(bg),
                    false,
                ));
                let after_icon_rem = inner_w.saturating_sub(T::spans_width(&content) + badge_w + 1);
                if after_icon_rem >= 3 {
                    let raw_label = format_pane_tile_label(pane, !is_local, after_icon_rem);
                    let lbl_trunc = T::truncate(&raw_label, after_icon_rem);
                    let sub_fg = if is_sel { T::SUB0 } else { T::OV1 };
                    content.extend(engine.highlight_spans(
                        query,
                        &lbl_trunc,
                        false,
                        hl(sub_fg, false),
                    ));
                }
            } else if !sess.cwd.is_empty() {
                content.push(T::span_styled(" · ", Some(T::SURFACE2), Some(bg), false));
                let cwd_rem = inner_w.saturating_sub(T::spans_width(&content) + badge_w + 1);
                if cwd_rem >= 4 {
                    let short = T::short_cwd(&sess.cwd, cwd_rem, !is_local);
                    content.extend(engine.highlight_spans(query, &short, true, hl(T::OV1, false)));
                }
            }
        }
        _ => {}
    }
    drop(engine);

    if !badge.is_empty() {
        let padding = inner_w.saturating_sub(T::spans_width(&content) + badge_w);
        if padding > 0 {
            content.push(T::span_styled(" ".repeat(padding), None, Some(bg), false));
        }
        content.extend(badge);
    }

    let y = area.y + area.height / 2;
    if width == 0 {
        T::render_spans(buf, area.x, y, area.width, content, Some(bg));
    } else {
        let x = area.x + 1;
        if area.height == 3 {
            T::render_spans(
                buf,
                x,
                area.y,
                width,
                vec![T::card_cap_top(width as usize, bg)],
                None,
            );
            T::render_spans(
                buf,
                x,
                y + 1,
                width,
                vec![T::card_cap_bot(width as usize, bg)],
                None,
            );
        }
        T::render_spans(buf, x, y, width, content, Some(bg));
    }

    hit_map.search_rows.push(Hit {
        rect: area,
        target: item.key.clone(),
    });
}

pub(super) fn render_search_pane(
    buf: &mut Buffer,
    search_box: Rect,
    search: &SearchState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Option<(u16, u16)>) {
    let inner = search_box.inner(Margin::new(1, 1));
    hit_map.search_box = inner;

    let input_h: u16 = if inner.height >= 7 {
        3
    } else {
        1.min(inner.height)
    };
    let list_y = inner.y + input_h;
    let list_h = inner.bottom().saturating_sub(list_y) as usize;
    let use_caps = list_h >= 3 && inner.width >= 8;
    let (card_h, visible) = if use_caps {
        (3usize, list_h / 3)
    } else {
        (1usize, list_h.max(1))
    };

    let total = search.results.len();
    let reveal = (search.reveal_selection && total > 0).then_some(search.sel_idx.min(total - 1));
    let scroll = clamp_scroll(reveal, search.scroll, total, visible);
    hit_map.search_max_scroll = total.saturating_sub(visible);
    hit_map.search_page_step = visible.max(1);

    let left_spans = vec![T::span_styled(T::ICON_SEARCH, Some(T::CYAN), None, true)];
    let mut right_spans = Vec::new();
    if total > 0 {
        right_spans.push(T::span_fg(
            format!("{}/{total}", search.sel_idx.min(total - 1) + 1),
            T::SUB0,
        ));
    } else if !search.input.value().is_empty() {
        right_spans.push(T::span_fg("0", T::OV0));
    }
    let scroll_hint = scroll_indicator_spans(scroll > 0, scroll + visible < total, true);
    if !scroll_hint.is_empty() {
        if !right_spans.is_empty() {
            right_spans.push(Span::raw(" "));
        }
        right_spans.extend(scroll_hint);
    }

    T::draw_glass_frame(buf, search_box, T::CYAN, left_spans, right_spans, None);

    let input_rect = Rect::new(inner.x, inner.y, inner.width, input_h);
    let cursor_xy = render_input_bar(
        buf,
        input_rect,
        search,
        view.ctrl.hover.search_clear,
        hit_map,
    );

    if list_h == 0 {
        return (scroll, cursor_xy);
    }

    let query = search.input.value();
    if search.results.is_empty() {
        let hint_y = list_y + u16::from(use_caps);
        let hint = if !query.is_empty() {
            let max_q = (inner.width as usize).saturating_sub(22).max(4);
            vec![
                Span::raw("  "),
                T::span_fg("No matches for ", T::OV1),
                T::span_styled(T::truncate(query, max_q), Some(T::TEXT), None, true),
            ]
        } else {
            vec![Span::raw("  "), T::span_fg("No active sessions", T::OV1)]
        };
        T::render_spans(buf, inner.x, hint_y, inner.width, hint, None);
        return (0, cursor_xy);
    }

    let ch = card_h as u16;
    for (i, item) in search.results.iter().enumerate().skip(scroll).take(visible) {
        let vis_slot = i - scroll;
        let y = list_y + vis_slot as u16 * ch;
        if y + ch > inner.bottom() {
            break;
        }
        let card_rect = Rect::new(inner.x, y, inner.width, ch);
        draw_search_card(buf, card_rect, item, i, search, view, hit_map);
    }

    (scroll, cursor_xy)
}
