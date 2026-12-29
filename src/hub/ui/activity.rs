use super::{
    FrameView,
    card::draw_rounded_card_clipped,
    chrome::scroll_indicator_spans,
    format_elapsed,
    palette::{draw_section_rule_header, layout_palette_strip, render_compact_input_bar},
};
use crate::hub::activity::{ActivityGroupKind, ActivityItem, ActivityState};
use crate::hub::model::{Hit, HitMap, counts_from_primary, resolve_pane_program_icon};
use crate::hub::search::HighlightStyle;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::Color,
    text::Span,
};
use std::ops::Range;

const ACTIVITY_PLACEHOLDER: &str = "filter activity…";

enum ActivityLine<'a> {
    SectionHeader {
        kind: ActivityGroupKind,
        count: usize,
    },
    Item {
        abs_idx: usize,
        item: &'a ActivityItem,
    },
}

fn draw_section_header(
    buf: &mut Buffer,
    area: Rect,
    kind: ActivityGroupKind,
    count: usize,
    frame: usize,
) {
    let icon = match kind {
        ActivityGroupKind::Error => T::ICON_ERR.to_owned(),
        ActivityGroupKind::Blocked => T::ICON_WARN.to_owned(),
        ActivityGroupKind::Working => T::spinner_glyph(frame),
        ActivityGroupKind::Done => T::ICON_CHECK.to_owned(),
    };
    let col = kind.color();
    let spans = vec![
        T::span_styled(
            format!("{icon}{}", T::icon_gap(&icon)),
            Some(col),
            None,
            true,
        ),
        T::span_styled(kind.label(), Some(col), None, true),
    ];
    draw_section_rule_header(buf, area, spans, Some(count));
}

#[allow(clippy::too_many_arguments)]
fn draw_activity_row(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    sub_rows: Range<usize>,
    screen_y: u16,
    item: &ActivityItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
) {
    let ctrl = view.ctrl;
    let e = &item.entry;
    let st = e.state.as_str();
    let cw = width_outer.saturating_sub(2) as usize;
    let bg = T::surface_bg(st, ctrl.anim_frame, is_sel, true, false);

    // Right side ("right status"): status/progress glyph (+ `%`) + unseen eye + elapsed time.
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
    if e.is_unseen_attention() {
        right.push(T::span_styled(
            format!(" {}", T::ICON_UNSEEN),
            Some(T::pulse_color(st, ctrl.anim_frame)),
            Some(bg),
            true,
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

    // Left side: cyan focus rail + full-color Rex program capsule + clean body + `· session`.
    let (pi, pc) = resolve_pane_program_icon(None, Some(e));
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{pi}{}", T::icon_gap(pi)),
            Some(pc),
            Some(bg),
            false,
        ),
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
    let has_brand_capsule = pi != T::ICON_TERM;
    let query_targets_app = !q_trim.is_empty()
        && app_label
            .to_ascii_lowercase()
            .contains(&q_trim.to_ascii_lowercase())
        && !body_raw
            .to_ascii_lowercase()
            .contains(&q_trim.to_ascii_lowercase());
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
fn draw_activity_line(
    buf: &mut Buffer,
    x_outer: u16,
    width_outer: u16,
    card_h: usize,
    line: &ActivityLine<'_>,
    sub_rows: Range<usize>,
    screen_y: u16,
    activity: &ActivityState,
    view: &FrameView<'_>,
) {
    match line {
        ActivityLine::SectionHeader { kind, count } => {
            if sub_rows.contains(&0) {
                draw_section_header(
                    buf,
                    Rect::new(x_outer, screen_y, width_outer, 1),
                    *kind,
                    *count,
                    view.ctrl.anim_frame,
                );
            }
        }
        ActivityLine::Item { abs_idx, item } => {
            draw_activity_row(
                buf,
                x_outer,
                width_outer,
                card_h,
                sub_rows,
                screen_y,
                item,
                *abs_idx == activity.sel_idx,
                activity.input.value(),
                view,
            );
        }
    }
}

/// Render the compact single-column `Alt+.` Activity float using Hub's 3-row rounded cards.
pub(super) fn render_activity_pane(
    buf: &mut Buffer,
    area: Rect,
    activity: &ActivityState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Option<(u16, u16)>) {
    let ctrl = view.ctrl;
    let body = area.inner(Margin::new(1, 1));
    hit_map.palette_box = body;

    // Build visual lines grouped by Error -> Blocked -> Working -> Done with per-group counts.
    let mut lines: Vec<ActivityLine<'_>> = Vec::with_capacity(activity.items.len() + 4);
    let mut last_group: Option<ActivityGroupKind> = None;
    let mut sel_line_idx: Option<usize> = None;
    for (idx, item) in activity.items.iter().enumerate() {
        if last_group != Some(item.group) {
            let count = activity.items[idx..]
                .iter()
                .take_while(|other| other.group == item.group)
                .count();
            lines.push(ActivityLine::SectionHeader {
                kind: item.group,
                count,
            });
            last_group = Some(item.group);
        }
        if idx == activity.sel_idx {
            sel_line_idx = Some(lines.len());
        }
        lines.push(ActivityLine::Item { abs_idx: idx, item });
    }

    let input_h: u16 = if body.height >= 10 { 3 } else { 1 };
    let list_y = body.y + input_h;
    let list_h = body.height.saturating_sub(input_h) as usize;
    let card_h: usize = if list_h >= 6 { 3 } else { 1 };

    let line_height = |l: &ActivityLine<'_>| match l {
        ActivityLine::SectionHeader { .. } => 1,
        ActivityLine::Item { .. } => card_h,
    };
    let vp = layout_palette_strip(
        &lines,
        list_h,
        card_h,
        activity.scroll,
        activity.reveal_selection,
        sel_line_idx,
        line_height,
        |l| matches!(l, ActivityLine::SectionHeader { .. }),
    );
    hit_map.palette_max_scroll = vp.max_scroll;
    hit_map.palette_page_step = vp.page_step;

    // Top glass border: `ICON_INBOX activity` left; compact status counts or `✓ quiet` right.
    let left_hdr = vec![
        T::span_styled(T::ICON_INBOX, Some(T::CYAN), None, true),
        T::span_styled(
            format!("{}activity", T::icon_gap(T::ICON_INBOX)),
            Some(T::CYAN),
            None,
            true,
        ),
    ];
    let refs: Vec<&_> = activity.items.iter().map(|it| &it.entry).collect();
    let counts = counts_from_primary(&refs);
    let mut right_hdr = counts.spans(ctrl.anim_frame, None);
    if right_hdr.is_empty() {
        right_hdr.push(T::span_styled(
            format!("{}{}quiet", T::ICON_CHECK, T::icon_gap(T::ICON_CHECK)),
            Some(T::GREEN),
            None,
            false,
        ));
    }
    let scroll_hint = scroll_indicator_spans(vp.has_above, vp.has_below, true);
    if !scroll_hint.is_empty() {
        right_hdr.push(Span::raw(" "));
        right_hdr.extend(scroll_hint);
    }

    T::draw_glass_frame(buf, area, T::CYAN, left_hdr, right_hdr, None);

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
            let v_start = vp.scroll;
            let v_end = vp.scroll + list_h;

            for (line, span) in lines.iter().zip(vp.spans.iter()) {
                if span.row_end <= v_start || span.row_start >= v_end {
                    continue;
                }
                let vis_top = span.row_start.max(v_start);
                let vis_bot = span.row_end.min(v_end);
                let sub_rows = (vis_top - span.row_start)..(vis_bot - span.row_start);
                let screen_y = list_y + (vis_top - v_start) as u16;
                draw_activity_line(
                    buf, body.x, body.width, card_h, line, sub_rows, screen_y, activity, view,
                );
                if let ActivityLine::Item { item, .. } = line {
                    hit_map.palette_rows.push(Hit {
                        rect: Rect::new(body.x, screen_y, body.width, (vis_bot - vis_top) as u16),
                        target: item.key.clone(),
                    });
                }
            }
        }
    }

    (vp.scroll, cursor_xy)
}
