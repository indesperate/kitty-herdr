use super::{BarHit, BarHover, HitKind, tab::TabPill};
use crate::protocol::BarState;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, text::Span};

pub fn is_animated(state: &BarState) -> bool {
    state.errors > 0
        || state.working > 0
        || state.blocked > 0
        || state.tabs.iter().any(|t| T::is_pulsing_state(&t.status))
}

fn build_notice_pill(notice: &str, max_w: usize) -> Vec<Span<'static>> {
    let cleaned = crate::protocol::collapse_ws(notice);
    if cleaned.is_empty() || max_w < 4 {
        return Vec::new();
    }
    let text = T::truncate(&cleaned, max_w.saturating_sub(2).max(1));
    if text.is_empty() {
        return Vec::new();
    }
    let bg = T::blend(T::BLUE, 0.22);
    vec![
        T::pill_left(bg),
        T::span_styled(text, Some(T::BLUE), Some(bg), true),
        T::pill_right(bg),
    ]
}

fn build_session_pill(state: &BarState, max_w: usize, hovered: bool) -> Vec<Span<'static>> {
    let (machine, short) = split_session_display(&state.session);
    let host = machine.filter(|_| max_w >= 11);
    let (icon, default_fg, cap, body) = if host.is_some() {
        (
            T::ICON_REMOTE,
            T::MAUVE,
            T::blend(T::MAUVE, 0.30),
            T::blend(T::MAUVE, 0.14),
        )
    } else {
        (T::ICON_HUB, T::SUB1, T::SURFACE0, T::TILE_BG)
    };
    let (fg, cap, body) = if hovered {
        (T::CYAN, T::blend(T::CYAN, 0.34), T::blend(T::CYAN, 0.16))
    } else if state.hub_open {
        (T::CYAN, T::blend(T::CYAN, 0.26), T::blend(T::CYAN, 0.12))
    } else {
        (default_fg, cap, body)
    };
    let mut spans = vec![
        T::pill_left(cap),
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(fg),
            Some(cap),
            true,
        ),
    ];
    if let Some(host) = host {
        let budget = max_w.saturating_sub(T::spans_width(&spans) + 5);
        spans.push(T::span_styled(
            format!("{} ", T::truncate(host, budget)),
            Some(fg),
            Some(cap),
            true,
        ));
    }
    let label = if state.session.is_empty() {
        "hub"
    } else {
        short
    };
    let budget = max_w.saturating_sub(T::spans_width(&spans) + 2);
    spans.push(T::span_styled(
        format!(" {}", T::truncate(label, budget)),
        Some(T::TEXT),
        Some(body),
        true,
    ));
    spans.push(T::pill_right(body));
    spans
}

fn build_alerts_pill(state: &BarState, hovered: bool, frame: usize) -> Vec<Span<'static>> {
    let counts = T::StatusCounts {
        errors: state.errors,
        blocked: state.blocked,
        working: state.working,
        done: state.done,
    };
    let Some((top_state, _)) = counts.nonzero().next() else {
        let bg = if hovered {
            T::blend(T::CYAN, 0.22)
        } else {
            T::TILE_BG
        };
        return vec![
            T::pill_left(bg),
            T::span_styled(
                T::ICON_INBOX,
                Some(if hovered { T::CYAN } else { T::OV0 }),
                Some(bg),
                hovered,
            ),
            T::pill_right(bg),
        ];
    };
    let accent = T::state_color(top_state);
    let (cap_bg, body_bg) = if hovered {
        (T::blend(T::CYAN, 0.32), T::blend(T::CYAN, 0.16))
    } else if let Some(w) = T::pulse_state(top_state, frame) {
        (
            T::blend(accent, 0.24 + 0.14 * w),
            T::blend(accent, 0.10 + 0.10 * w),
        )
    } else {
        (T::blend(accent, 0.28), T::blend(accent, 0.14))
    };
    let mut segs = vec![
        T::pill_left(cap_bg),
        T::span_styled(
            format!("{}{}", T::ICON_INBOX, T::icon_gap(T::ICON_INBOX)),
            Some(if hovered { T::CYAN } else { accent }),
            Some(cap_bg),
            true,
        ),
        T::span_styled(" ", None, Some(body_bg), false),
    ];
    segs.extend(counts.spans(frame, Some(body_bg), hovered));
    segs.push(T::pill_right(body_bg));
    segs
}

fn allocate_tab_widths(ideals: &[usize], usable: usize, active: usize) -> Vec<usize> {
    if ideals.iter().sum::<usize>() <= usable {
        return ideals.to_vec();
    }
    let base = usable / ideals.len();
    let mut widths: Vec<_> = ideals.iter().map(|&ideal| ideal.min(base)).collect();
    let mut extra = usable - widths.iter().sum::<usize>();
    let add = extra.min(ideals[active] - widths[active]);
    widths[active] += add;
    extra -= add;

    while extra > 0 {
        let need = ideals
            .iter()
            .zip(&widths)
            .filter(|(ideal, width)| ideal > width)
            .count();
        if need == 0 {
            break;
        }
        let share = (extra / need).max(1);
        for (&ideal, width) in ideals.iter().zip(&mut widths) {
            let add = extra.min(share).min(ideal - *width);
            *width += add;
            extra -= add;
        }
    }
    widths
}

#[derive(Default)]
struct BarLine {
    spans: Vec<Span<'static>>,
    hits: Vec<BarHit>,
    col: usize,
}

impl BarLine {
    fn pad_to(&mut self, x: usize) {
        if x > self.col {
            self.spans.push(Span::raw(" ".repeat(x - self.col)));
            self.col = x;
        }
    }

    fn push(&mut self, spans: Vec<Span<'static>>, kind: HitKind, tab_id: i64, close: bool) {
        let x0 = self.col;
        self.col += T::spans_width(&spans);
        self.spans.extend(spans);
        // Close includes the final shoulder, but not its leading separator.
        let x1 = self.col - if close { 2 } else { 0 };
        self.hits.push(BarHit {
            x0: x0 as u16,
            x1: x1 as u16,
            kind,
            tab_id,
        });
        if close {
            self.hits.push(BarHit {
                x0: x1 as u16,
                x1: self.col as u16,
                kind: HitKind::Close,
                tab_id,
            });
        }
    }

    fn append_centered(&mut self, mut center: Self, cols: usize, end: usize) {
        let start = ((cols - center.col) / 2).min(end - center.col);
        self.pad_to(start);
        for hit in &mut center.hits {
            hit.x0 += self.col as u16;
            hit.x1 += self.col as u16;
        }
        self.spans.extend(center.spans);
        self.hits.extend(center.hits);
        self.col += center.col;
    }
}

fn center_strip(
    state: &BarState,
    cols: usize,
    available: usize,
    hover: BarHover,
    dragging: Option<i64>,
    frame: usize,
) -> BarLine {
    let mut line = BarLine::default();
    let n = state.tabs.len();
    let gap = if available >= n * 10 + 3 { 2 } else { 1 };
    let plus_width = 3 + if n == 0 { 0 } else { gap };
    let show_plus = available >= plus_width + n * 3;
    let room = available - if show_plus { plus_width } else { 0 };

    if n > 0 && room > 0 {
        // Each tab must fit at least one cell and its gap. Keep the active
        // tab on screen even when there are more tabs than terminal columns.
        let min_width = n.to_string().len();
        let count = n.min(((room + gap) / (min_width + gap)).max(1));
        let active = state.tabs.iter().position(|t| t.active).unwrap_or(0);
        let first = active.saturating_sub(count / 2).min(n - count);
        let remote = split_session_display(&state.session).0.is_some();
        let max_title = (cols / 6).saturating_sub(9).clamp(6, 19);
        let pills: Vec<_> = state.tabs[first..first + count]
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                TabPill::new(
                    tab,
                    first + i + 1,
                    max_title,
                    remote,
                    hover,
                    dragging,
                    frame,
                )
            })
            .collect();
        let closable = n > 1;
        let ideals: Vec<_> = pills.iter().map(|p| p.ideal_width(closable)).collect();
        let widths = allocate_tab_widths(&ideals, room - (count - 1) * gap, active - first);
        for (pill, width) in pills.into_iter().zip(widths) {
            if line.col > 0 {
                line.pad_to(line.col + gap);
            }
            let id = pill.id;
            let (spans, close) = pill.fit(width, closable);
            line.push(spans, HitKind::Tab, id, close);
        }
    }
    if show_plus {
        if line.col > 0 {
            line.pad_to(line.col + gap);
        }
        let hovered = hover.kind == Some(HitKind::NewTab);
        let bg = if hovered {
            T::blend(T::GREEN, 0.22)
        } else {
            T::TILE_BG
        };
        let fg = if hovered { T::GREEN } else { T::OV1 };
        line.push(
            vec![
                T::pill_left(bg),
                T::span_styled("+", Some(fg), Some(bg), hovered),
                T::pill_right(bg),
            ],
            HitKind::NewTab,
            0,
            false,
        );
    }
    line
}

fn layout_bar(
    cols: usize,
    state: &BarState,
    hover: BarHover,
    dragging: Option<i64>,
    frame: usize,
) -> BarLine {
    let mut line = BarLine::default();
    if cols <= 2 {
        return line;
    }
    let hover = if dragging.is_some() {
        BarHover::default()
    } else {
        hover
    };
    let session = build_session_pill(
        state,
        (cols / 3).clamp(10, 34),
        hover.kind == Some(HitKind::Session),
    );
    let session_w = T::spans_width(&session);
    line.pad_to(1);
    if session_w + 2 <= cols {
        line.push(session, HitKind::Session, 0, false);
        line.pad_to((line.col + 2).min(cols - 1));
    }

    // Right-side controls yield to the session and a minimum tab strip.
    let right_budget = cols.saturating_sub(line.col + 1 + 10);
    let mut alerts = build_alerts_pill(state, hover.kind == Some(HitKind::Alerts), frame);
    let mut alerts_w = T::spans_width(&alerts);
    if alerts_w > right_budget {
        alerts.clear();
        alerts_w = 0;
    }
    let notice_budget = right_budget.saturating_sub(alerts_w + usize::from(alerts_w > 0));
    let notice = build_notice_pill(&state.status_notice, notice_budget.min(28));
    let notice_w = T::spans_width(&notice);
    let right_w = notice_w + alerts_w + usize::from(notice_w > 0 && alerts_w > 0);
    let right_start = cols - 1 - right_w;
    let end = right_start - if right_w > 0 { 2 } else { 0 };
    let center = center_strip(state, cols, end - line.col, hover, dragging, frame);
    line.append_centered(center, cols, end);

    if notice_w > 0 {
        line.pad_to(right_start);
        line.spans.extend(notice);
        line.col += notice_w;
    }
    if alerts_w > 0 {
        line.pad_to(cols - 1 - alerts_w);
        line.push(alerts, HitKind::Alerts, 0, false);
    }
    line
}

pub fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> Vec<BarHit> {
    if area.is_empty() {
        return Vec::new();
    }
    let line = layout_bar(area.width as usize, state, hover, dragging_tab_id, frame);
    T::render_attached_tab_bar(buf, area, line.spans);
    line.hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::BarTab;
    use ratatui::style::{Color, Modifier};

    fn sample_bar_state() -> BarState {
        BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "nvim".into(),
                    active: true,
                    status: "working".into(),
                    progress: Some(50),
                    needs_attention: false,
                    layout: "stack".into(),
                    group_ids: vec![1, 2, 3],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "shell".into(),
                    active: false,
                    needs_attention: true,
                    ..Default::default()
                },
            ],
            errors: 0,
            blocked: 1,
            working: 1,
            done: 2,
            hub_open: false,
            status_notice: String::new(),
        }
    }

    fn row_text(buf: &Buffer, area: Rect) -> String {
        (0..area.width)
            .map(|x| buf[(x, 0)].symbol())
            .collect::<String>()
    }

    #[test]
    fn crowded_strip_keeps_active_tab_and_hits_within_bounds() {
        let mut state = sample_bar_state();
        state.status_notice = "Uploading 進行中".into();
        for id in 3..=36 {
            state.tabs.push(BarTab {
                tab_id: id,
                title: "中文 logs".into(),
                status: "blocked".into(),
                progress: Some(0),
                ..Default::default()
            });
        }
        state.tabs[0].active = false;
        state.tabs[31].active = true;
        for cols in 0..=220 {
            let layout = layout_bar(cols, &state, BarHover::default(), None, 0);
            assert!(T::spans_width(&layout.spans) <= cols, "overflow at {cols}");
            let mut end = 0;
            for hit in &layout.hits {
                assert!(end <= hit.x0 && hit.x0 < hit.x1 && usize::from(hit.x1) <= cols);
                end = hit.x1;
            }
            if cols >= 24 {
                assert!(
                    layout
                        .hits
                        .iter()
                        .any(|h| h.tab_id == 32 && h.kind == HitKind::Tab),
                    "missing active tab at {cols}"
                );
            }
        }
    }

    #[test]
    fn renders_tabs_and_invariant_hover_widths() {
        let state = sample_bar_state();
        let area = Rect::new(0, 0, 120, 1);
        let mut buf1 = Buffer::empty(area);
        let hits1 = render_bar(&mut buf1, area, &state, BarHover::default(), None, 0);
        assert!(hits1.iter().any(|h| h.kind == HitKind::Session));
        assert!(
            hits1
                .iter()
                .any(|h| h.kind == HitKind::Tab && h.tab_id == 1)
        );
        assert!(
            hits1
                .iter()
                .any(|h| h.kind == HitKind::Close && h.tab_id == 1)
        );
        assert!(hits1.iter().any(|h| h.kind == HitKind::NewTab));
        assert!(hits1.iter().any(|h| h.kind == HitKind::Alerts));

        let mut buf2 = Buffer::empty(area);
        let hits2 = render_bar(
            &mut buf2,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::Close),
                tab_id: 1,
            },
            None,
            0,
        );
        // Hovering a tab or close button must not shift any hit coordinates.
        assert_eq!(hits1, hits2);
    }

    #[test]
    fn renders_dragged_tab_style_without_shifting_hits_or_showing_close() {
        let state = sample_bar_state();
        let area = Rect::new(0, 0, 120, 1);
        let mut normal_buf = Buffer::empty(area);
        let normal_hits = render_bar(&mut normal_buf, area, &state, BarHover::default(), None, 0);

        let mut drag_buf = Buffer::empty(area);
        let drag_hits = render_bar(
            &mut drag_buf,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::Close),
                tab_id: 1,
            },
            Some(1),
            0,
        );
        assert_eq!(normal_hits, drag_hits);

        let tab1 = drag_hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let close1 = drag_hits
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .unwrap();

        // Unified drag style: flush CYAN rail endcap + elevated 22% CYAN glass surface + CYAN digit & underline.
        let drag_bg = T::blend(T::CYAN, 0.22);
        assert_eq!(
            drag_buf[(tab1.x0, 0)].symbol(),
            T::VG_BTN_L_RAIL.to_string()
        );
        assert_eq!(drag_buf[(tab1.x0, 0)].fg, drag_bg);
        let cap_cell = &drag_buf[(tab1.x0 + 1, 0)];
        assert_eq!(cap_cell.bg, drag_bg);
        assert_eq!(cap_cell.fg, T::CYAN);
        assert!(cap_cell.modifier.contains(Modifier::UNDERLINED));

        let body_cell = &drag_buf[(tab1.x0 + 3, 0)];
        assert_eq!(body_cell.bg, drag_bg);
        assert!(body_cell.modifier.contains(Modifier::UNDERLINED));

        // Close glyph is hidden while dragging even if hover still points at Close.
        let close_text: String = (close1.x0..close1.x1)
            .map(|x| drag_buf[(x, 0)].symbol())
            .collect();
        assert_eq!(close_text, format!(" {}", T::VG_BTN_R));
        assert!(!close_text.contains('×'));
    }

    #[test]
    fn renders_status_notice_pill_next_to_alerts() {
        let mut state = sample_bar_state();
        state.status_notice = "↑ Sending file…".into();
        let area = Rect::new(0, 0, 120, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);

        let line = row_text(&buf, area);
        assert!(line.contains("↑ Sending file…"), "bar line was: {line:?}");

        let alerts_hit = hits.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
        let notice_col = (0..area.width)
            .find(|&x| buf[(x, 0)].symbol() == "↑")
            .expect("notice arrow rendered");
        // Notice pill sits immediately to the left of the Alerts hit box, not inside it.
        assert!(notice_col < alerts_hit.x0);
        let notice_cell = &buf[(notice_col, 0)];
        assert_eq!(notice_cell.fg, T::BLUE);
        assert_eq!(notice_cell.bg, T::blend(T::BLUE, 0.22));
        assert!(notice_cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn refined_pills_show_unseen_done_and_collapse_when_all_zero() {
        let mut state = BarState {
            session: "dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "nvim".into(),
                    active: true,
                    status: "done".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "fish".into(),
                    active: false,
                    status: "done".into(),
                    ..Default::default()
                },
            ],
            errors: 0,
            blocked: 0,
            working: 0,
            done: 4,
            hub_open: false,
            status_notice: String::new(),
        };
        let area = Rect::new(0, 0, 100, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
        let line = row_text(&buf, area);

        // Local session shows only session name; unseen done renders green check pill.
        assert!(!line.contains("local"), "bar line was: {line:?}");
        assert!(!line.contains('●'), "bar line was: {line:?}");
        assert!(line.contains("dev"), "session name missing: {line:?}");
        assert!(
            line.contains(T::ICON_CHECK.trim()),
            "done check icon missing: {line:?}"
        );
        assert!(line.contains('4'), "unseen done count missing: {line:?}");

        let sess = hits.iter().find(|h| h.kind == HitKind::Session).unwrap();
        assert_eq!(buf[(sess.x0, 0)].symbol(), T::VG_BTN_L.to_string());
        assert_eq!(buf[(sess.x0, 0)].fg, T::SURFACE0);
        assert_eq!(buf[(sess.x0 + 1, 0)].bg, T::SURFACE0);

        let tab1 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let tab2 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        // Active tab uses refined 14% CYAN glass tint + bold CYAN shortcut digit (even if status is done).
        let active_bg = T::blend(T::CYAN, 0.14);
        assert_eq!(buf[(tab1.x0, 0)].symbol(), T::VG_BTN_L_RAIL.to_string());
        assert_eq!(buf[(tab1.x0, 0)].fg, active_bg);
        assert_eq!(buf[(tab1.x0 + 1, 0)].fg, T::CYAN);
        assert_eq!(buf[(tab1.x0 + 1, 0)].bg, active_bg);
        assert_eq!(buf[(tab1.x0 + 2, 0)].bg, active_bg);
        // Inactive done tab uses zero-width green accent cap + unified TILE_BG + bold GREEN shortcut digit.
        assert_eq!(buf[(tab2.x0, 0)].symbol(), T::VG_BTN_L_DONE.to_string());
        assert_eq!(buf[(tab2.x0, 0)].fg, T::TILE_BG);
        assert_eq!(buf[(tab2.x0 + 1, 0)].bg, T::TILE_BG);
        assert_eq!(buf[(tab2.x0 + 1, 0)].fg, T::GREEN);
        assert_eq!(buf[(tab2.x0 + 2, 0)].bg, T::TILE_BG);
        assert_eq!(buf[(tab2.x0 + 3, 0)].bg, T::TILE_BG);

        // Subtle close glyph is visible at idle with SURFACE1 on inactive tab.
        let close2 = hits
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 2)
            .unwrap();
        assert_eq!(buf[(close2.x0, 0)].symbol(), "×");
        assert_eq!(buf[(close2.x0, 0)].fg, T::SURFACE1);
        assert_eq!(buf[(close2.x1 - 1, 0)].symbol(), T::VG_BTN_R.to_string());

        // Done-only alerts pill uses GREEN cap accent.
        let alerts = hits.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
        assert_eq!(buf[(alerts.x0, 0)].symbol(), T::VG_BTN_L.to_string());
        assert_eq!(buf[(alerts.x0 + 1, 0)].fg, T::GREEN);

        // When all counts (including unseen done) are 0, alerts pill collapses to compact 4-cell chip.
        state.done = 0;
        let mut buf_empty = Buffer::empty(area);
        let hits_empty = render_bar(&mut buf_empty, area, &state, BarHover::default(), None, 0);
        let alerts_empty = hits_empty
            .iter()
            .find(|h| h.kind == HitKind::Alerts)
            .unwrap();
        assert_eq!(alerts_empty.x1 - alerts_empty.x0, 4);
        assert_eq!(
            buf_empty[(alerts_empty.x0, 0)].symbol(),
            T::VG_BTN_L.to_string()
        );
        assert_eq!(buf_empty[(alerts_empty.x0 + 1, 0)].bg, T::TILE_BG);
        assert_eq!(
            buf_empty[(alerts_empty.x1 - 1, 0)].symbol(),
            T::VG_BTN_R.to_string()
        );
    }

    #[test]
    fn live_states_pulse_and_done_uses_zero_width_green_accent() {
        let mk =
            |status: &str, errors: usize, blocked: usize, working: usize, done: usize| BarState {
                session: "dev".into(),
                tabs: vec![
                    BarTab {
                        tab_id: 1,
                        title: "nvim".into(),
                        active: true,
                        ..Default::default()
                    },
                    BarTab {
                        tab_id: 2,
                        title: "claude".into(),
                        active: false,
                        status: status.into(),
                        ..Default::default()
                    },
                    BarTab {
                        tab_id: 3,
                        title: "fish".into(),
                        active: false,
                        ..Default::default()
                    },
                ],
                errors,
                blocked,
                working,
                done,
                hub_open: false,
                status_notice: String::new(),
            };

        // Done and idle stay calm (0 FPS); inactive done tab uses zero-width green top bar + green digit
        // without inserting ICON_CHECK into the body, keeping tab width & hitboxes 100% invariant (0px slide).
        let done_st = mk("done", 0, 0, 0, 1);
        let idle_st = mk("", 0, 0, 0, 1);
        assert!(!is_animated(&done_st));

        // 1-row fallback: VG_BTN_L_DONE + bold GREEN digit, zero width change vs idle.
        let area = Rect::new(0, 0, 100, 1);
        let mut buf_done = Buffer::empty(area);
        let hits_done = render_bar(&mut buf_done, area, &done_st, BarHover::default(), None, 0);
        let mut buf_idle = Buffer::empty(area);
        let hits_idle = render_bar(&mut buf_idle, area, &idle_st, BarHover::default(), None, 0);
        assert_eq!(
            hits_done, hits_idle,
            "done indicator must never shift tab widths or hitboxes"
        );
        let tab2 = hits_done
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        let tab2_txt: String = (tab2.x0..tab2.x1)
            .map(|x| buf_done[(x, 0)].symbol())
            .collect();
        assert_eq!(
            buf_done[(tab2.x0, 0)].symbol(),
            T::VG_BTN_L_DONE.to_string()
        );
        assert_eq!(buf_done[(tab2.x0 + 1, 0)].fg, T::GREEN);
        assert!(buf_done[(tab2.x0 + 1, 0)].modifier.contains(Modifier::BOLD));
        assert!(
            !tab2_txt.contains(T::ICON_CHECK.trim()),
            "done tab must not insert inline check: {tab2_txt:?}"
        );
        assert!(!tab2_txt.contains('•'));

        // 2-row attached tabs: VG_TAB_TL_GREEN / TOP_GREEN / TR_GREEN on Row 0, green digit on Row 1, 0px slide.
        let area2 = Rect::new(0, 0, 100, 2);
        let mut buf_done2 = Buffer::empty(area2);
        let hits_done2 = render_bar(
            &mut buf_done2,
            area2,
            &done_st,
            BarHover::default(),
            None,
            0,
        );
        let mut buf_idle2 = Buffer::empty(area2);
        let hits_idle2 = render_bar(
            &mut buf_idle2,
            area2,
            &idle_st,
            BarHover::default(),
            None,
            0,
        );
        assert_eq!(
            hits_done2, hits_idle2,
            "2-row done indicator must never slide neighboring tabs"
        );
        let close2 = hits_done2
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 2)
            .unwrap();
        assert_eq!(
            buf_done2[(tab2.x0, 0)].symbol(),
            T::VG_TAB_TL_GREEN.to_string()
        );
        assert_eq!(buf_done2[(tab2.x0, 0)].fg, T::TILE_BG);
        assert_eq!(
            buf_done2[(tab2.x0 + 1, 0)].symbol(),
            T::VG_TAB_TOP_GREEN.to_string()
        );
        assert_eq!(buf_done2[(tab2.x0 + 1, 0)].fg, T::TILE_BG);
        assert_eq!(
            buf_done2[(close2.x1 - 1, 0)].symbol(),
            T::VG_TAB_TR_GREEN.to_string()
        );
        assert_eq!(buf_done2[(close2.x1 - 1, 0)].fg, T::TILE_BG);
        assert_eq!(buf_done2[(tab2.x0 + 1, 1)].fg, T::GREEN);
        assert_eq!(buf_done2[(tab2.x0 + 1, 1)].bg, T::TILE_BG);
        let tab2_row1: String = (tab2.x0..tab2.x1)
            .map(|x| buf_done2[(x, 1)].symbol())
            .collect();
        assert!(!tab2_row1.contains(T::ICON_CHECK.trim()));
        // Idle neighbor tab 3 stays neutral (VG_TAB_TL + MAUVE digit).
        let tab3 = hits_done2
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 3)
            .unwrap();
        assert_eq!(buf_done2[(tab3.x0, 0)].symbol(), T::VG_TAB_TL.to_string());
        assert_eq!(buf_done2[(tab3.x0 + 1, 1)].fg, T::blend(T::MAUVE, 0.72));

        // Error, blocked, and working all animate and pulse tab body + alerts pill across frames.
        for (st, peak, e, b, w) in [
            ("error", 15usize, 1, 0, 0),
            ("working", 18, 0, 0, 1),
            ("blocked", 21, 0, 1, 0),
        ] {
            let state = mk(st, e, b, w, 0);
            assert!(is_animated(&state), "{st} must enable Bar animation");
            let mut b0 = Buffer::empty(area);
            let h0 = render_bar(&mut b0, area, &state, BarHover::default(), None, 0);
            let mut b1 = Buffer::empty(area);
            let _ = render_bar(&mut b1, area, &state, BarHover::default(), None, peak);
            let t2 = h0
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
                .unwrap();
            let al = h0.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
            assert_ne!(
                b0[(t2.x0 + 4, 0)].bg,
                b1[(t2.x0 + 4, 0)].bg,
                "{st} tab body should pulse"
            );
            assert_ne!(
                b0[(al.x0, 0)].fg,
                b1[(al.x0, 0)].fg,
                "{st} alerts pill cap should pulse"
            );
            assert_ne!(
                b0[(al.x0 + 1, 0)].bg,
                b1[(al.x0 + 1, 0)].bg,
                "{st} alerts pill should pulse"
            );
        }
    }

    #[test]
    fn renders_vg_spinner_sonar_donut_and_split_maps() {
        use crate::protocol::BarSplitNode;

        let state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "claude".into(),
                    active: true,
                    status: "working".into(),
                    status_count: 2,
                    progress: Some(50),
                    layout: "splits".into(),
                    group_ids: vec![1, 2, 3],
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(1))),
                        two: Some(Box::new(BarSplitNode::Branch {
                            h: false,
                            one: Some(Box::new(BarSplitNode::Leaf(2))),
                            two: Some(Box::new(BarSplitNode::Leaf(3))),
                        })),
                    }),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "codex".into(),
                    active: false,
                    status: "blocked".into(),
                    layout: "splits".into(),
                    group_ids: vec![4, 5],
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(4))),
                        two: Some(Box::new(BarSplitNode::Leaf(5))),
                    }),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 3,
                    title: "zoomed".into(),
                    active: false,
                    status: "error".into(),
                    layout: "stack".into(),
                    group_ids: vec![6, 7, 8, 9],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 4,
                    title: "single".into(),
                    active: false,
                    layout: "splits".into(),
                    group_ids: vec![10],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 5,
                    title: "build".into(),
                    active: false,
                    status: "working".into(),
                    progress: None,
                    layout: "splits".into(),
                    group_ids: vec![11],
                    ..Default::default()
                },
            ],
            errors: 1,
            blocked: 1,
            working: 2,
            done: 0,
            hub_open: false,
            status_notice: String::new(),
        };
        let area = Rect::new(0, 0, 140, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 6);

        let tab_text = |id: i64| -> String {
            let h = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| buf[(x, 0)].symbol()).collect()
        };

        // Tab 1: claude icon + unified 50% radial donut (replaces running wave in-place) + count "2" + 3l split map.
        let t1 = tab_text(1);
        assert!(
            t1.contains(crate::icons::ICON_PROG_CLAUDE.trim()),
            "t1 missing claude icon: {t1:?}"
        );
        assert!(
            !t1.contains(T::spinner_char(6)),
            "t1 should not duplicate running spinner alongside 50% donut: {t1:?}"
        );
        assert!(t1.contains(" 2 "), "t1 lost count prefix: {t1:?}");
        assert!(
            !t1.contains("50%"),
            "t1 should replace 50% with donut: {t1:?}"
        );
        assert!(
            t1.contains(T::donut_char(50)),
            "t1 missing 50% donut: {t1:?}"
        );
        assert!(
            t1.contains(T::VG_SPLIT_3L),
            "t1 missing 3l split map: {t1:?}"
        );

        // Tab 2: codex icon + blocked sonar beacon + 2h split map.
        let t2 = tab_text(2);
        assert!(
            t2.contains(crate::icons::ICON_PROG_CODEX.trim()),
            "t2 missing codex icon: {t2:?}"
        );
        assert!(
            t2.contains(T::sonar_char("blocked", 6)),
            "t2 missing sonar: {t2:?}"
        );
        assert!(
            t2.contains(T::VG_SPLIT_2H),
            "t2 missing 2h split map: {t2:?}"
        );

        // Tab 3: error sonar beacon + zoom icon (zoom hides split map).
        let t3 = tab_text(3);
        assert!(
            t3.contains(T::sonar_char("error", 6)),
            "t3 missing error sonar: {t3:?}"
        );
        assert!(
            t3.contains(T::ICON_ZOOM.trim()),
            "t3 missing zoom icon: {t3:?}"
        );
        assert!(
            !t3.contains(T::VG_SPLIT_4G),
            "zoomed tab should not show split map: {t3:?}"
        );

        // Tab 4: single pane has no split-map glyph.
        let t4 = tab_text(4);
        assert!(
            !t4.chars()
                .any(|c| (T::VG_SPLIT_2H..=T::VG_SPLIT_MULTI).contains(&c))
        );

        // Tab 5: indeterminate working tab (no %) shows the 3-dot running wave and no donut.
        let t5 = tab_text(5);
        assert!(
            t5.contains(T::spinner_char(6)),
            "t5 missing 3-dot running wave: {t5:?}"
        );
        assert!(
            !t5.chars()
                .any(|c| (T::VG_DONUT_BASE..=T::VG_DONUT_BASE + T::VG_DONUT_STEPS as u32)
                    .contains(&(c as u32))),
            "t5 without progress should not show donut: {t5:?}"
        );
    }

    #[test]
    fn renders_foreground_program_icons_and_unified_1a_2a_titles() {
        let state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                // 1. OSC 7501 agent with title -> Rule 1A shows osc_title + Claude icon.
                BarTab {
                    tab_id: 1,
                    title: "✳ Claude Code".into(),
                    app: "claude".into(),
                    osc_title: "Fix push".into(),
                    cwd: "/srv/app".into(),
                    active: true,
                    ..Default::default()
                },
                // 2. Non-shell fg cmd (`btop`) under bash/nu (stale title "bash") -> shows btop icon & "btop".
                BarTab {
                    tab_id: 2,
                    title: "bash".into(),
                    app: "btop".into(),
                    cwd: "/srv/app".into(),
                    ..Default::default()
                },
                // 3. 0ms fast-path: daemon app still "fish" while fish already updated OSC 2 to "gitui ~".
                BarTab {
                    tab_id: 3,
                    title: "gitui ~/repo".into(),
                    app: "fish".into(),
                    cwd: "/srv/repo".into(),
                    ..Default::default()
                },
                // 4. Manually renamed tab (`pinned_title: true`) keeps "ops" with Codex icon.
                BarTab {
                    tab_id: 4,
                    title: "ops".into(),
                    pinned_title: true,
                    app: "codex".into(),
                    osc_title: "Approve push".into(),
                    ..Default::default()
                },
                // 5. Idle shell in `/srv/go` -> shows Fish icon + short cwd, NEVER falsely Go!
                BarTab {
                    tab_id: 5,
                    title: "~/go".into(),
                    app: "fish".into(),
                    cwd: "/srv/go".into(),
                    ..Default::default()
                },
                // 6. Unknown CLI tool -> Rule 2A always shows ICON_TERM + live cmd text.
                BarTab {
                    tab_id: 6,
                    title: "~/go".into(),
                    app: "my-cli".into(),
                    cwd: "/srv/go".into(),
                    ..Default::default()
                },
                // 7. Unmanaged Kitty tab (`app: ""`) running `btop` with live cwd -> shows btop icon & "btop".
                BarTab {
                    tab_id: 7,
                    title: "btop ~/repo".into(),
                    app: String::new(),
                    cwd: "/srv/repo".into(),
                    ..Default::default()
                },
                // 8. Unmanaged Kitty tab (`app: ""`) idle at fish shell -> shows Fish icon & short cwd.
                BarTab {
                    tab_id: 8,
                    title: "fish /srv/repo".into(),
                    app: String::new(),
                    cwd: "/srv/repo".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let area = Rect::new(0, 0, 260, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
        let tab_text = |id: i64| -> String {
            let h = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| buf[(x, 0)].symbol()).collect()
        };

        let t1 = tab_text(1);
        assert!(
            t1.contains(crate::icons::ICON_PROG_CLAUDE.trim()),
            "t1: {t1:?}"
        );
        assert!(t1.contains("Fix push"), "t1: {t1:?}");

        let t2 = tab_text(2);
        assert!(
            t2.contains(crate::icons::ICON_PROG_BTOP.trim()),
            "t2: {t2:?}"
        );
        assert!(t2.contains("btop"), "t2: {t2:?}");
        assert!(
            !t2.contains("bash"),
            "t2 should replace stale bash title: {t2:?}"
        );

        let t3 = tab_text(3);
        assert!(
            t3.contains(crate::icons::ICON_PROG_GIT.trim()),
            "t3: {t3:?}"
        );
        assert!(t3.contains("gitui"), "t3: {t3:?}");

        let t4 = tab_text(4);
        assert!(
            t4.contains(crate::icons::ICON_PROG_CODEX.trim()),
            "t4: {t4:?}"
        );
        assert!(t4.contains("ops"), "t4: {t4:?}");
        assert!(!t4.contains("Approve"), "pinned tab name must win: {t4:?}");

        let t5 = tab_text(5);
        assert!(
            t5.contains(crate::icons::ICON_PROG_FISH.trim()),
            "t5: {t5:?}"
        );
        assert!(
            !t5.contains(crate::icons::ICON_PROG_GO.trim()),
            "t5 must not false-match Go: {t5:?}"
        );
        assert!(t5.contains("/srv/go"), "idle shell should show cwd: {t5:?}");

        let t6 = tab_text(6);
        assert!(
            t6.contains(T::ICON_TERM.trim()),
            "t6 missing ICON_TERM fallback: {t6:?}"
        );
        assert!(t6.contains("my-cli"), "t6: {t6:?}");

        let t7 = tab_text(7);
        assert!(
            t7.contains(crate::icons::ICON_PROG_BTOP.trim()),
            "t7: {t7:?}"
        );
        assert!(
            t7.contains("btop"),
            "unmanaged running btop should show btop, not cwd: {t7:?}"
        );

        let t8 = tab_text(8);
        assert!(
            t8.contains(crate::icons::ICON_PROG_FISH.trim()),
            "t8: {t8:?}"
        );
        assert!(
            t8.contains("/srv/repo"),
            "unmanaged idle fish should show cwd: {t8:?}"
        );
    }

    #[test]
    fn two_row_attached_tabs_render_caps_cyan_accent_rule_and_invariant_hits() {
        let mut st = sample_bar_state();
        st.status_notice = "↑ Sending file…".into();
        st.tabs[0].title = "中文title".into();
        let cols = 120u16;

        let area1 = Rect::new(0, 0, cols, 1);
        let mut buf1 = Buffer::empty(area1);
        let hits1 = render_bar(&mut buf1, area1, &st, BarHover::default(), Some(1), 6);

        let area2 = Rect::new(0, 0, cols, 2);
        let mut buf2 = Buffer::empty(area2);
        let hits2 = render_bar(&mut buf2, area2, &st, BarHover::default(), Some(1), 6);

        // Hit regions and column math are 100% identical between 1-row and 2-row attached renderers.
        assert_eq!(hits2, hits1);

        // Leading gap col 0: Row 0 is open air, Row 1 carries the 1px SURFACE0 bottom hairline rule.
        assert_eq!(buf2[(0, 0)].symbol(), " ");
        assert_eq!(buf2[(0, 0)].bg, Color::Reset);
        assert_eq!(buf2[(0, 1)].symbol(), T::VG_TAB_RULE.to_string());
        assert_eq!(buf2[(0, 1)].fg, T::SURFACE0);
        assert_eq!(buf2[(0, 1)].bg, Color::Reset);

        // Two-tone remote session pill (`vps` cap_bg + `dev` body_bg) splits cleanly across Row 0 and Row 1.
        let sess = hits2.iter().find(|h| h.kind == HitKind::Session).unwrap();
        let cap_bg = T::blend(T::MAUVE, 0.30);
        let body_bg = T::blend(T::MAUVE, 0.14);
        assert_eq!(buf2[(sess.x0, 0)].symbol(), T::VG_TAB_TL.to_string());
        assert_eq!(buf2[(sess.x0, 0)].fg, cap_bg);
        assert_eq!(buf2[(sess.x0, 1)].symbol(), " ");
        assert_eq!(buf2[(sess.x0, 1)].bg, cap_bg);
        assert_eq!(buf2[(sess.x0 + 1, 0)].symbol(), T::VG_TAB_TOP.to_string());
        assert_eq!(buf2[(sess.x0 + 1, 0)].fg, cap_bg);
        assert_eq!(buf2[(sess.x1 - 1, 0)].symbol(), T::VG_TAB_TR.to_string());
        assert_eq!(buf2[(sess.x1 - 1, 0)].fg, body_bg);
        assert_eq!(buf2[(sess.x1 - 1, 1)].symbol(), " ");
        assert_eq!(buf2[(sess.x1 - 1, 1)].bg, body_bg);

        // Focused/dragged tab 1 gets CYAN top accent caps across Row 0 and full 1.0x text + underline on Row 1.
        let tab1 = hits2
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let close1 = hits2
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .unwrap();
        let drag_bg = T::blend(T::CYAN, 0.22);
        assert_eq!(buf2[(tab1.x0, 0)].symbol(), T::VG_TAB_TL_CYAN.to_string());
        assert_eq!(buf2[(tab1.x0, 0)].fg, drag_bg);
        assert_eq!(
            buf2[(tab1.x0 + 1, 0)].symbol(),
            T::VG_TAB_TOP_CYAN.to_string()
        );
        assert_eq!(buf2[(tab1.x0 + 1, 0)].fg, drag_bg);
        assert_eq!(
            buf2[(close1.x1 - 1, 0)].symbol(),
            T::VG_TAB_TR_CYAN.to_string()
        );
        assert_eq!(buf2[(close1.x1 - 1, 0)].fg, drag_bg);
        assert_eq!(buf2[(tab1.x0, 1)].symbol(), " ");
        assert_eq!(buf2[(tab1.x0, 1)].bg, drag_bg);
        assert_eq!(buf2[(tab1.x0 + 1, 1)].fg, T::CYAN);
        assert!(
            buf2[(tab1.x0 + 1, 1)]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
        let row1_str: String = (0..cols).map(|x| buf2[(x, 1)].symbol()).collect();
        assert!(
            row1_str.contains("中 文 title"),
            "CJK title missing on Row 1: {row1_str:?}"
        );
        assert!(
            row1_str.contains("↑ Sending file…"),
            "notice missing on Row 1: {row1_str:?}"
        );

        // Inactive tab 2 uses standard glass-rim caps (no CYAN top rail) and unified TILE_BG.
        let tab2 = hits2
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        let close2 = hits2
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 2)
            .unwrap();
        assert_eq!(buf2[(tab2.x0, 0)].symbol(), T::VG_TAB_TL.to_string());
        assert_eq!(buf2[(tab2.x0, 0)].fg, T::TILE_BG);
        assert_eq!(buf2[(tab2.x0 + 1, 0)].symbol(), T::VG_TAB_TOP.to_string());
        assert_eq!(buf2[(close2.x1 - 1, 0)].symbol(), T::VG_TAB_TR.to_string());
        assert_eq!(buf2[(tab2.x0, 1)].bg, T::TILE_BG);

        // '+' renders as a 3-cell attached TILE_BG button at idle (with no broken hairline gap),
        // and shifts to green glass on hover without changing any hitboxes.
        let plus = hits2.iter().find(|h| h.kind == HitKind::NewTab).unwrap();
        assert_eq!(plus.x1 - plus.x0, 3);
        assert_eq!(buf2[(plus.x0, 0)].symbol(), T::VG_TAB_TL.to_string());
        assert_eq!(buf2[(plus.x0, 0)].fg, T::TILE_BG);
        assert_eq!(buf2[(plus.x0 + 1, 0)].symbol(), T::VG_TAB_TOP.to_string());
        assert_eq!(buf2[(plus.x0 + 2, 0)].symbol(), T::VG_TAB_TR.to_string());
        assert_eq!(buf2[(plus.x0, 1)].bg, T::TILE_BG);
        assert_eq!(buf2[(plus.x0 + 1, 1)].symbol(), "+");
        assert_eq!(buf2[(plus.x0 + 1, 1)].fg, T::OV1);
        assert_eq!(buf2[(plus.x0 + 1, 1)].bg, T::TILE_BG);
        assert_eq!(buf2[(plus.x0 + 2, 1)].bg, T::TILE_BG);

        let mut buf_hov = Buffer::empty(area2);
        let hits_hov = render_bar(
            &mut buf_hov,
            area2,
            &st,
            BarHover {
                kind: Some(HitKind::NewTab),
                tab_id: 0,
            },
            None,
            6,
        );
        assert_eq!(hits_hov, hits2);
        let plus_bg = T::blend(T::GREEN, 0.22);
        assert_eq!(buf_hov[(plus.x0, 0)].symbol(), T::VG_TAB_TL.to_string());
        assert_eq!(buf_hov[(plus.x0, 0)].fg, plus_bg);
        assert_eq!(
            buf_hov[(plus.x0 + 1, 0)].symbol(),
            T::VG_TAB_TOP.to_string()
        );
        assert_eq!(buf_hov[(plus.x0 + 2, 0)].symbol(), T::VG_TAB_TR.to_string());
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].symbol(), "+");
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].fg, T::GREEN);
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].bg, plus_bg);
    }

    #[test]
    fn long_tab_titles_cap_each_tab_to_at_most_one_sixth_of_screen() {
        let long_ascii = "Investigating tab width budgeting across ultrawide displays and very long Claude Code OSC titles";
        let long_cjk =
            "超长中文标签标题测试用于验证单个标签永远不会超过终端屏幕宽度的六分之一并且优雅截断";

        // 1. Single tab with an extremely long ASCII or CJK title never exceeds cols/6 (or 28 cols).
        for title in [long_ascii, long_cjk] {
            for cols in [80u16, 120, 168, 240] {
                let state = BarState {
                    session: "dev".into(),
                    tabs: vec![BarTab {
                        tab_id: 1,
                        title: title.into(),
                        osc_title: title.into(),
                        app: "claude".into(),
                        active: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                let area = Rect::new(0, 0, cols, 2);
                let mut buf = Buffer::empty(area);
                let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
                let tab1 = hits
                    .iter()
                    .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
                    .unwrap();
                let tab_w = (tab1.x1 - tab1.x0) as usize;
                let max_expected = ((cols as usize) / 6).min(28);
                assert!(
                    tab_w <= max_expected,
                    "single tab width {tab_w} exceeded cap {max_expected} at cols={cols}"
                );
                let txt: String = (tab1.x0..tab1.x1).map(|x| buf[(x, 1)].symbol()).collect();
                assert!(
                    txt.contains('…'),
                    "truncated single tab should end with ellipsis: {txt:?}"
                );
            }
        }

        // 2. Multi-tab bar: active long tab caps at cols/6 and shares remaining space with other tabs.
        let cols = 120u16;
        let state = BarState {
            session: "dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: long_ascii.into(),
                    osc_title: long_ascii.into(),
                    app: "claude".into(),
                    active: true,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: long_cjk.into(),
                    osc_title: long_cjk.into(),
                    app: "codex".into(),
                    active: false,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 3,
                    title: "fish".into(),
                    app: "fish".into(),
                    active: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let area = Rect::new(0, 0, cols, 2);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
        let span_w = |id: i64| -> usize {
            let t = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            let c = hits
                .iter()
                .find(|h| h.kind == HitKind::Close && h.tab_id == id)
                .unwrap();
            (c.x1 - t.x0) as usize
        };
        let w1 = span_w(1);
        let w2 = span_w(2);
        let w3 = span_w(3);
        let sixth = (cols as usize) / 6;
        assert!(
            w1 <= sixth,
            "active tab width {w1} must not exceed 1/6 screen ({sixth})"
        );
        assert!(
            w2 <= sixth,
            "inactive long tab width {w2} must not exceed 1/6 screen ({sixth})"
        );
        assert!(
            w2 > w3,
            "inactive long tab ({w2}) should still receive useful width vs short tab ({w3})"
        );
        for id in [1i64, 2] {
            let t = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            let c = hits
                .iter()
                .find(|h| h.kind == HitKind::Close && h.tab_id == id)
                .unwrap();
            let txt: String = (t.x0..c.x1).map(|x| buf[(x, 1)].symbol()).collect();
            assert!(
                txt.contains('…'),
                "tab {id} should truncate with ellipsis: {txt:?}"
            );
            assert!(
                txt.contains('×'),
                "tab {id} should preserve close button: {txt:?}"
            );
        }

        // 3. Long idle-shell CWD fish-shortens ancestors to keep the leaf directory visible within 1/6.
        let cwd_state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "fish".into(),
                    app: "fish".into(),
                    cwd: "/home/alice/workspace/indesperate/kitty-herdr".into(),
                    active: true,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "logs".into(),
                    active: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let area_cwd = Rect::new(0, 0, 168, 2);
        let mut buf_cwd = Buffer::empty(area_cwd);
        let hits_cwd = render_bar(
            &mut buf_cwd,
            area_cwd,
            &cwd_state,
            BarHover::default(),
            None,
            0,
        );
        let t1 = hits_cwd
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let c1 = hits_cwd
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .unwrap();
        assert!((c1.x1 - t1.x0) as usize <= 168 / 6);
        let cwd_txt: String = (t1.x0..c1.x1).map(|x| buf_cwd[(x, 1)].symbol()).collect();
        assert!(
            cwd_txt.contains("kitty-herdr"),
            "shortened CWD should preserve leaf directory name: {cwd_txt:?}"
        );
    }
}
