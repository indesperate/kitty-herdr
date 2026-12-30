use super::{
    FrameView,
    card::{CardSlice, draw_rounded_card_clipped},
    chrome::scroll_indicator_spans,
    format_elapsed,
    palette::{layout_palette_strip, render_compact_input_bar},
};
use crate::hub::activity::{ActivityGroupKind, ActivityItem, ActivityState};
use crate::hub::model::{Hit, HitMap, program_capsule_span, resolve_pane_program_icon};
use crate::hub::search::HighlightStyle;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

const ACTIVITY_PLACEHOLDER: &str = "filter activity…";

fn counts_from_items(items: &[ActivityItem]) -> T::StatusCounts {
    let mut counts = T::StatusCounts::default();
    for item in items {
        match item.entry.state.as_str() {
            "error" => counts.errors += 1,
            "blocked" => counts.blocked += 1,
            "working" => counts.working += 1,
            "done" => counts.done += 1,
            _ => {}
        }
    }
    counts
}

enum ActivityLine<'a> {
    SectionHeader(ActivityGroupKind),
    Item {
        abs_idx: usize,
        item: &'a ActivityItem,
    },
}

fn draw_section_header(buf: &mut Buffer, area: Rect, kind: ActivityGroupKind, frame: usize) {
    let icon = match kind {
        ActivityGroupKind::Error => T::ICON_ERR.to_owned(),
        ActivityGroupKind::Blocked => T::ICON_WARN.to_owned(),
        ActivityGroupKind::Working => T::spinner_glyph(frame),
        ActivityGroupKind::Done => T::activity_rex_icon(Some("done")).to_owned(),
    };
    let col = kind.color();
    let spans = vec![
        Span::raw("  "),
        T::span_styled(
            format!("{icon}{}", T::icon_gap(&icon)),
            Some(col),
            None,
            true,
        ),
        T::span_styled(kind.label(), Some(col), None, true),
    ];
    T::render_spans(buf, area.x, area.y, area.width, spans, None);
}

fn draw_activity_row(
    buf: &mut Buffer,
    slice: CardSlice,
    item: &ActivityItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let ctrl = view.ctrl;
    let e = &item.entry;
    let st = e.state.as_str();
    let cw = slice.width_outer.saturating_sub(2) as usize;
    let bg = T::surface_bg(st, ctrl.anim_frame, is_sel, true, false);

    // Right side ("right status"): status/progress glyph (+ `%`) + elapsed time.
    // Unseen attention renders as the Rex Signature Blue corner cutout dot on the left capsule.
    let (g, gc) = T::state_glyph_with_progress(st, e.progress, ctrl.anim_frame);
    let mut right: Vec<Span<'static>> = vec![T::span_styled(
        format!(" {g}{}", T::icon_gap(&g)),
        Some(gc),
        Some(bg),
        matches!(st, "error" | "blocked"),
    )];
    if st == "working"
        && let Some(pct) = e.progress
    {
        right.push(T::span_styled(
            format!("{pct}%"),
            Some(T::SUB0),
            Some(bg),
            false,
        ));
    }
    if let Some(dur) = format_elapsed(e.status_since_ms, view.now_ms) {
        right.push(T::span_styled(
            format!(" {dur}"),
            Some(T::OV1),
            Some(bg),
            false,
        ));
    }
    right.push(T::span_styled(" ", None, Some(bg), false));
    let right_w = T::spans_width(&right);

    // Left side: cyan focus rail + full-color Rex program capsule (with corner dot if unseen)
    // + clean body + `· session`.
    let (pi, pc) = resolve_pane_program_icon(None, Some(e));
    let capsule_span = program_capsule_span(pi, pc, bg, e.is_unseen_attention());
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
        capsule_span,
    ];

    let hl = |normal_fg: Color, base_bold: bool| HighlightStyle {
        normal_fg,
        match_fg: T::CYAN,
        bg: Some(bg),
        base_bold,
    };

    let mut engine = ctrl.search_engine.borrow_mut();

    let app_label = if !e.app.is_empty() {
        e.app.as_str()
    } else if !e.title.is_empty() {
        e.title.as_str()
    } else {
        e.hc_id.as_str()
    };

    let body_raw = if !e.msg.is_empty() {
        e.msg.as_str()
    } else if !e.title.is_empty() && !e.title.eq_ignore_ascii_case(app_label) {
        e.title.as_str()
    } else {
        ""
    };

    // Session suffix (`· session` cleanly separates target session from message text).
    let (mach_opt, short_sess) = split_session_display(&e.session);
    let host_label = mach_opt.unwrap_or("local");
    let sess_spans = if !short_sess.is_empty() {
        let mut s = vec![T::span_styled(" · ", Some(T::OV0), Some(bg), false)];
        let stxt = T::truncate(short_sess, 16);
        s.extend(engine.highlight_session_under_host(query, host_label, &stxt, hl(T::OV1, false)));
        s
    } else {
        Vec::new()
    };
    let sess_w = T::spans_width(&sess_spans);

    // Omit redundant app name when a recognizable Rex capsule + message body are both shown,
    // unless the user's filter query specifically targets the app name.
    let q_trim = query.trim();
    let has_brand_capsule = pi != T::ICON_PROG_TERM;
    let query_targets_app = !q_trim.is_empty() && {
        let q_lower = q_trim.to_ascii_lowercase();
        app_label.to_ascii_lowercase().contains(&q_lower)
            && !body_raw.to_ascii_lowercase().contains(&q_lower)
    };
    let show_app_prefix = body_raw.is_empty() || !has_brand_capsule || query_targets_app;

    if show_app_prefix {
        let app_fg = if body_raw.is_empty() {
            T::TEXT
        } else {
            T::PEACH
        };
        let app_trunc = T::truncate(app_label, 12);
        left.extend(engine.highlight_spans(query, &app_trunc, false, hl(app_fg, true)));
    }

    let used = T::spans_width(&left);
    let sep_w = usize::from(show_app_prefix);
    let msg_budget = cw.saturating_sub(used + sess_w + right_w + sep_w + 1);
    if !body_raw.is_empty() && msg_budget >= 4 {
        let msg_fg = match st {
            "error" => T::RED,
            "blocked" => T::YELLOW,
            _ => T::TEXT,
        };
        if show_app_prefix {
            left.push(T::span_styled(" ", None, Some(bg), false));
        }
        let msg_trunc = T::truncate(body_raw, msg_budget);
        left.extend(engine.highlight_spans(query, &msg_trunc, false, hl(msg_fg, false)));
    }
    drop(engine);

    if cw.saturating_sub(T::spans_width(&left) + right_w) >= sess_w {
        left.extend(sess_spans);
    }

    draw_rounded_card_clipped(buf, slice, left, right, bg);
}

fn draw_activity_line(
    buf: &mut Buffer,
    slice: CardSlice,
    line: &ActivityLine<'_>,
    activity: &ActivityState,
    view: &FrameView<'_>,
) {
    match line {
        ActivityLine::SectionHeader(kind) => {
            if slice.contains_sub_row(0) {
                draw_section_header(
                    buf,
                    Rect::new(slice.x_outer, slice.screen_y, slice.width_outer, 1),
                    *kind,
                    view.ctrl.anim_frame,
                );
            }
        }
        ActivityLine::Item { abs_idx, item } => {
            draw_activity_row(
                buf,
                slice,
                item,
                *abs_idx == activity.sel_idx,
                activity.input.value(),
                view,
            );
        }
    }
}

/// Render the compact single-column `Alt+.` Activity float inside Kitty's native 1pt rounded Crust shell.
pub(super) fn render_activity_pane(
    buf: &mut Buffer,
    area: Rect,
    activity: &ActivityState,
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

    // Build visual lines grouped by Error -> Blocked -> Working -> Done.
    let mut lines: Vec<ActivityLine<'_>> = Vec::with_capacity(activity.items.len() + 4);
    let mut last_group: Option<ActivityGroupKind> = None;
    let mut sel_line_idx: Option<usize> = None;
    for (idx, item) in activity.items.iter().enumerate() {
        if last_group != Some(item.group) {
            lines.push(ActivityLine::SectionHeader(item.group));
            last_group = Some(item.group);
        }
        if idx == activity.sel_idx {
            sel_line_idx = Some(lines.len());
        }
        lines.push(ActivityLine::Item { abs_idx: idx, item });
    }

    let input_h: u16 = if body.height >= 10 { 3 } else { 1 };
    let bar_gap: u16 = u16::from(body.height >= input_h + 4);
    let list_y = body.y + input_h;
    let list_h = body.height.saturating_sub(input_h + bar_gap) as usize;
    let card_h: usize = if list_h >= 6 { 3 } else { 1 };

    let vp = layout_palette_strip(
        &lines,
        list_h,
        card_h,
        activity.scroll,
        activity.reveal_selection,
        sel_line_idx,
        |l| matches!(l, ActivityLine::SectionHeader(_)),
    );
    hit_map.palette_max_scroll = vp.max_scroll;
    hit_map.palette_page_step = vp.page_step;

    // Clean unboxed top header: adaptive Rex Activity capsule + `activity` left; global counts or `✓ quiet` right.
    let counts = counts_from_items(&activity.items);
    let top_state = counts.nonzero().next().map(|(st, _)| st);
    let act_icon = T::activity_rex_icon(top_state);
    let left_hdr = vec![
        T::span_styled(act_icon, Some(T::TEXT), None, false),
        T::span_styled(
            format!("{}activity", T::icon_gap(act_icon)),
            Some(T::TEXT),
            None,
            true,
        ),
    ];
    let mut right_hdr = counts.spans(ctrl.anim_frame, None);
    if right_hdr.is_empty() {
        right_hdr.push(T::span_styled(
            format!("{}{}quiet", T::ICON_CHECK, T::icon_gap(T::ICON_CHECK)),
            Some(T::GREEN),
            None,
            false,
        ));
    }
    let scroll_hint = scroll_indicator_spans(vp.has_above, vp.has_below, true, None);
    if !scroll_hint.is_empty() {
        right_hdr.push(Span::raw(" "));
        right_hdr.extend(scroll_hint);
    }

    T::draw_header_row(buf, header_rect, 1, left_hdr, right_hdr, None);

    if body.is_empty() {
        return (vp.scroll, None);
    }

    let cursor_xy = render_compact_input_bar(
        buf,
        Rect::new(body.x, body.y, body.width, input_h),
        &activity.input,
        ACTIVITY_PLACEHOLDER,
        ctrl.hover.palette_clear,
        &mut hit_map.palette_clear,
    );

    if list_h > 0 {
        if lines.is_empty() {
            let cy = list_y + (list_h as u16) / 3;
            let trimmed = activity.input.value().trim();
            if trimmed.is_empty() {
                let title = vec![
                    T::span_styled(
                        format!("{}{}", T::ICON_CHECK, T::icon_gap(T::ICON_CHECK)),
                        Some(T::GREEN),
                        None,
                        true,
                    ),
                    T::span_styled("All quiet", Some(T::GREEN), None, true),
                ];
                let pad1 = (body.width as usize).saturating_sub(T::spans_width(&title)) / 2;
                let mut l1 = vec![Span::raw(" ".repeat(pad1))];
                l1.extend(title);
                T::render_spans(buf, body.x, cy, body.width, l1, None);

                let sub_y = cy + 1;
                if sub_y < body.bottom() {
                    let sub = "No active agents or alerts.";
                    let trunc = T::truncate(sub, body.width as usize);
                    let pad2 = (body.width as usize).saturating_sub(T::display_width(&trunc)) / 2;
                    T::render_spans(
                        buf,
                        body.x,
                        sub_y,
                        body.width,
                        vec![Span::raw(" ".repeat(pad2)), T::span_fg(trunc, T::OV1)],
                        None,
                    );
                }
            } else {
                let sub = format!("No activity matching \"{trimmed}\"");
                let trunc = T::truncate(&sub, body.width as usize);
                let pad = (body.width as usize).saturating_sub(T::display_width(&trunc)) / 2;
                T::render_spans(
                    buf,
                    body.x,
                    cy,
                    body.width,
                    vec![Span::raw(" ".repeat(pad)), T::span_fg(trunc, T::OV1)],
                    None,
                );
            }
        } else {
            let list_area = Rect::new(body.x, list_y, body.width, list_h as u16);
            for (line, slice) in vp.visible_slices(&lines, list_area, card_h) {
                draw_activity_line(buf, slice, line, activity, view);
                if let ActivityLine::Item { item, .. } = line {
                    hit_map.palette_rows.push(Hit {
                        rect: slice.hit_rect(),
                        target: item.key.clone(),
                    });
                }
            }
        }
    }

    (vp.scroll, cursor_xy)
}
