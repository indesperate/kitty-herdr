use super::{FrameView, format_elapsed, scroll_indicator_spans, search::render_compact_input_bar};
use crate::hub::activity::{ActivityGroupKind, ActivityItem, ActivityState};
use crate::hub::model::{
    Hit, HitMap, MACHINE_LOCAL, counts_from_primary, resolve_pane_program_icon,
};
use crate::hub::search::HighlightStyle;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::Color,
    text::Span,
};

const ACTIVITY_PLACEHOLDER: &str = "filter activity…";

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
        ActivityGroupKind::Done => T::ICON_CHECK.to_owned(),
    };
    let col = kind.color();
    let spans = vec![
        Span::raw(" "),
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
    area: Rect,
    item: &ActivityItem,
    is_sel: bool,
    query: &str,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) {
    let ctrl = view.ctrl;
    let cur_machine = split_session_display(&ctrl.snapshot.current_session)
        .0
        .unwrap_or(MACHINE_LOCAL);
    let e = &item.entry;
    let st = e.state.as_str();
    let tw = area.width as usize;
    let bg = T::surface_bg(st, ctrl.anim_frame, is_sel, true, false);

    // Right side first: optional `current` pill + `%` + unseen `●` + elapsed time.
    let mut right: Vec<Span<'static>> = Vec::new();
    if item.is_current_session && tw >= 44 {
        let pill_bg = T::SURFACE0;
        right.push(T::span_styled(" ", None, Some(bg), false));
        right.push(T::span_styled(
            " current ",
            Some(T::SUB0),
            Some(pill_bg),
            false,
        ));
    }
    if st == "working"
        && let Some(pct) = e.progress
    {
        right.push(T::span_styled(
            format!(" {pct}%"),
            Some(T::SUB0),
            Some(bg),
            false,
        ));
    }
    if e.is_unseen_attention() {
        right.push(T::span_styled(
            " ●",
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

    // Left side: rail + animated state glyph + full-color program icon + app + msg/title + session.
    let (g, gc) = T::state_glyph_with_progress(st, e.progress, ctrl.anim_frame);
    let (pi, pc) = resolve_pane_program_icon(None, Some(e));
    let mut left = vec![
        if is_sel {
            T::span_styled(T::VG_GUTTER_BAR.to_string(), Some(T::CYAN), Some(bg), true)
        } else {
            T::span_styled(" ", None, Some(bg), false)
        },
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(
            format!("{g}{}", T::icon_gap(&g)),
            Some(gc),
            Some(bg),
            matches!(st, "error" | "blocked"),
        ),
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
    let app_trunc = T::truncate(app_label, 12);
    left.extend(engine.highlight_spans(query, &app_trunc, false, hl(T::PEACH, true)));

    // Session suffix (`session` on current host, `host:session` on other hosts).
    let (mach_opt, short_sess) = split_session_display(&e.session);
    let same_host = item.machine == cur_machine;
    let host_label = mach_opt.unwrap_or("local");
    let sess_spans = if !short_sess.is_empty() {
        let mut s = vec![T::span_styled(" ", None, Some(bg), false)];
        if same_host {
            let stxt = T::truncate(short_sess, 16);
            s.extend(engine.highlight_spans(query, &stxt, false, hl(T::OV1, false)));
        } else {
            let host_col = if mach_opt.is_none() {
                T::CYAN
            } else {
                T::MAUVE
            };
            s.extend(engine.highlight_host_and_session(
                query,
                Some((&T::truncate(host_label, 10), host_col, false)),
                T::SURFACE2,
                &T::truncate(short_sess, 14),
                hl(T::OV1, false),
            ));
        }
        s
    } else {
        Vec::new()
    };
    let sess_w = T::spans_width(&sess_spans);

    // Message / title body fills remaining space between app and session suffix.
    let body_raw = if !e.msg.is_empty() {
        e.msg.as_str()
    } else if !e.title.is_empty() && !e.title.eq_ignore_ascii_case(app_label) {
        e.title.as_str()
    } else {
        ""
    };
    let used = T::spans_width(&left);
    let msg_budget = tw.saturating_sub(used + sess_w + right_w + 2);
    if !body_raw.is_empty() && msg_budget >= 4 {
        let msg_fg = match st {
            "error" => T::RED,
            "blocked" => T::YELLOW,
            _ => T::TEXT,
        };
        left.push(T::span_styled(" ", None, Some(bg), false));
        let msg_trunc = T::truncate(body_raw, msg_budget);
        left.extend(engine.highlight_spans(query, &msg_trunc, false, hl(msg_fg, false)));
    }
    drop(engine);

    if tw.saturating_sub(T::spans_width(&left) + right_w) >= sess_w {
        left.extend(sess_spans);
    }

    let gap = tw.saturating_sub(T::spans_width(&left) + right_w);
    if gap > 0 {
        left.push(T::span_styled(" ".repeat(gap), None, Some(bg), false));
    }
    left.extend(right);
    T::render_spans(buf, area.x, area.y, area.width, left, Some(bg));
    hit_map.activity_rows.push(Hit {
        rect: area,
        target: item.key.clone(),
    });
}

/// Render the compact single-column `Alt+.` Activity float (identical geometry to `Alt+K` Session).
pub(super) fn render_activity_pane(
    buf: &mut Buffer,
    area: Rect,
    activity: &ActivityState,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Option<(u16, u16)>) {
    let ctrl = view.ctrl;
    let body = area.inner(Margin::new(1, 1));
    hit_map.activity_box = body;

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

    let input_rows: u16 = if body.height >= 2 { 2 } else { 1 };
    let list_y = body.y + input_rows;
    let list_h = body.height.saturating_sub(input_rows) as usize;

    let max_scroll = lines.len().saturating_sub(list_h);
    let mut scroll = activity.scroll.min(max_scroll);
    if activity.reveal_selection
        && let Some(sel_line) = sel_line_idx
        && list_h > 0
    {
        if sel_line < scroll {
            scroll = sel_line;
            if scroll > 0 && matches!(lines[scroll - 1], ActivityLine::SectionHeader(_)) {
                scroll -= 1;
            }
        } else if sel_line >= scroll + list_h {
            scroll = sel_line + 1 - list_h;
        }
    }
    scroll = scroll.min(max_scroll);
    hit_map.activity_max_scroll = max_scroll;
    hit_map.activity_page_step = list_h.saturating_sub(1).max(1);

    // Top glass border: `ICON_INBOX activity` left; compact status counts or `✓ quiet` right.
    let left_hdr = vec![
        T::span_styled(T::ICON_INBOX, Some(T::CYAN), None, true),
        T::span_styled("activity", Some(T::CYAN), None, true),
    ];
    let refs: Vec<&_> = activity.items.iter().map(|it| &it.entry).collect();
    let counts = counts_from_primary(&refs);
    let mut right_hdr = counts.spans(ctrl.anim_frame, None, false);
    if right_hdr.is_empty() {
        right_hdr.push(T::span_styled(
            format!("{}quiet", T::ICON_CHECK),
            Some(T::GREEN),
            None,
            false,
        ));
    }
    let scroll_hint = scroll_indicator_spans(scroll > 0, scroll < max_scroll, true);
    if !scroll_hint.is_empty() {
        right_hdr.push(Span::raw(" "));
        right_hdr.extend(scroll_hint);
    }

    T::draw_glass_frame(buf, area, T::CYAN, left_hdr, right_hdr, None);

    if body.is_empty() {
        return (scroll, None);
    }

    let cursor_xy = render_compact_input_bar(
        buf,
        Rect::new(body.x, body.y, body.width, 1),
        &activity.input,
        ACTIVITY_PLACEHOLDER,
        ctrl.hover.activity_clear,
        &mut hit_map.activity_clear,
    );

    if list_h > 0 {
        if lines.is_empty() {
            let cy = list_y + (list_h as u16) / 3;
            let title = vec![
                T::span_styled(T::ICON_CHECK, Some(T::GREEN), None, true),
                T::span_styled("All quiet", Some(T::GREEN), None, true),
            ];
            let pad1 = (body.width as usize).saturating_sub(T::spans_width(&title)) / 2;
            let mut l1 = vec![Span::raw(" ".repeat(pad1))];
            l1.extend(title);
            T::render_spans(buf, body.x, cy, body.width, l1, None);

            if cy + 1 < body.bottom() {
                let sub = if activity.input.value().trim().is_empty() {
                    "No active agents or alerts.".to_owned()
                } else {
                    format!("No activity matching \"{}\"", activity.input.value().trim())
                };
                let trunc = T::truncate(&sub, body.width as usize);
                let pad2 = (body.width as usize).saturating_sub(T::display_width(&trunc)) / 2;
                T::render_spans(
                    buf,
                    body.x,
                    cy + 1,
                    body.width,
                    vec![Span::raw(" ".repeat(pad2)), T::span_fg(trunc, T::OV1)],
                    None,
                );
            }
        } else {
            let query = activity.input.value();
            for (vi, line) in lines.iter().skip(scroll).take(list_h).enumerate() {
                let row_rect = Rect::new(body.x, list_y + vi as u16, body.width, 1);
                match line {
                    ActivityLine::SectionHeader(kind) => {
                        draw_section_header(buf, row_rect, *kind, ctrl.anim_frame);
                    }
                    ActivityLine::Item { abs_idx, item } => {
                        draw_activity_row(
                            buf,
                            row_rect,
                            item,
                            *abs_idx == activity.sel_idx,
                            query,
                            view,
                            hit_map,
                        );
                    }
                }
            }
        }
    }

    (scroll, cursor_xy)
}
