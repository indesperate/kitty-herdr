use super::{
    BarHit, BarHover, HitKind,
    stack::{IconStackCache, StackKey, icon_str_cp},
    tab::{TabPill, TabRenderCtx, resolve_tab_icon_stack_key, resolve_tab_solo_icon_key},
};
use crate::protocol::{BarState, HUB_VIEW_ACTIVITY};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

fn resolve_session_capsule_key(state: &BarState) -> Option<StackKey> {
    let is_remote = split_session_display(&state.session).0.is_some();
    StackKey::from_cps(&[icon_str_cp(T::session_rex_icon(is_remote))], false)
}

fn activity_top_state(state: &BarState) -> (T::StatusCounts, Option<&'static str>) {
    let counts = T::StatusCounts {
        errors: state.errors,
        blocked: state.blocked,
        working: state.working,
        done: state.done,
    };
    let top_state = counts.nonzero().next().map(|(st, _)| st);
    (counts, top_state)
}

fn activity_has_unseen_dot(state: &BarState) -> bool {
    let activity_open = state.hub_open && state.hub_view == HUB_VIEW_ACTIVITY;
    !activity_open && (state.errors > 0 || state.blocked > 0 || state.done > 0)
}

fn resolve_activity_capsule_key(state: &BarState) -> Option<StackKey> {
    let (_, top_state) = activity_top_state(state);
    StackKey::from_cps(
        &[icon_str_cp(T::activity_rex_icon(top_state))],
        activity_has_unseen_dot(state),
    )
}

pub(super) fn prepare_bar_icon_stacks(state: &BarState, icon_stacks: &mut IconStackCache) {
    icon_stacks.begin_frame();
    for tab in &state.tabs {
        if let Some(solo) = resolve_tab_solo_icon_key(tab) {
            icon_stacks.resolve(solo);
        }
        if let Some(key) = resolve_tab_icon_stack_key(tab) {
            icon_stacks.resolve(key);
        }
    }
    if let Some(key) = resolve_session_capsule_key(state) {
        icon_stacks.resolve(key);
    }
    if let Some(key) = resolve_activity_capsule_key(state) {
        icon_stacks.resolve(key);
    }
}

pub(super) fn is_animated(state: &BarState) -> bool {
    state.errors > 0
        || state.working > 0
        || state.blocked > 0
        || state.tabs.iter().any(|t| T::is_pulsing_state(&t.status))
}

fn render_solo_rex_capsule(
    icon: &'static str,
    unseen: bool,
    with_gap: bool,
    bg: Option<Color>,
    icon_stacks: &IconStackCache,
) -> Span<'static> {
    if let Some(glyphs) =
        StackKey::from_cps(&[icon_str_cp(icon)], unseen).and_then(|key| icon_stacks.get(key))
    {
        return T::span_styled(glyphs.to_string_with_gap(with_gap), Some(T::OV0), bg, false);
    }
    let text = if with_gap {
        format!("{icon}{}", T::icon_gap(icon))
    } else {
        icon.to_owned()
    };
    T::span_styled(text, Some(T::TEXT), bg, false)
}

fn build_session_pill(
    state: &BarState,
    max_w: usize,
    hovered: bool,
    icon_stacks: &IconStackCache,
) -> Vec<Span<'static>> {
    let (machine, short) = split_session_display(&state.session);
    let is_remote = machine.is_some();
    let host = machine.filter(|_| max_w >= 11);
    let session_open = state.hub_open && state.hub_view != HUB_VIEW_ACTIVITY;
    // Chrome Seamless: transparent on Mantle `BAR_BG` at rest, lifting into a single-tone
    // attached tab on hover or when Sessions Hub / Session Switcher is open (CYAN top rail).
    let bg = if session_open {
        Some(if hovered {
            T::bar_active_hover_bg()
        } else {
            T::TERM_BG
        })
    } else if hovered {
        Some(T::bar_hover_bg())
    } else {
        None
    };
    let left_cap = match bg {
        Some(c) if session_open => T::pill_left_rail(c),
        Some(c) => T::pill_left(c),
        None => Span::raw(" "),
    };
    let right_cap = match bg {
        Some(c) => T::pill_right(c),
        None => Span::raw(" "),
    };
    let label_fg = if session_open || hovered {
        T::TEXT
    } else {
        T::SUB1
    };

    let mut spans = vec![
        left_cap,
        render_solo_rex_capsule(T::session_rex_icon(is_remote), false, true, bg, icon_stacks),
    ];
    if let Some(host) = host {
        let host_budget = max_w.saturating_sub(T::spans_width(&spans) + 5);
        spans.push(T::span_styled(
            T::truncate(host, host_budget),
            Some(T::MAUVE),
            bg,
            true,
        ));
        spans.push(T::span_styled("·", Some(T::OV0), bg, false));
    }
    let label = if state.session.is_empty() {
        "hub"
    } else {
        short
    };
    let budget = max_w.saturating_sub(T::spans_width(&spans) + 1);
    spans.push(T::span_styled(
        T::truncate(label, budget),
        Some(label_fg),
        bg,
        true,
    ));
    spans.push(right_cap);
    spans
}

fn build_alerts_pill(
    state: &BarState,
    max_w: usize,
    hovered: bool,
    frame: usize,
    icon_stacks: &IconStackCache,
) -> Vec<Span<'static>> {
    let (counts, top_state) = activity_top_state(state);
    let activity_open = state.hub_open && state.hub_view == HUB_VIEW_ACTIVITY;
    let urgent = top_state.is_some_and(|st| T::status_accent(st).is_some());
    let unseen = activity_has_unseen_dot(state);
    // Chrome Seamless: transparent on Mantle `BAR_BG` when quiet/working/done, lifting into
    // a single-tone breathing alert surface on urgent error/blocked or on hover/open (CYAN rail).
    let bg = if activity_open {
        Some(if hovered {
            T::bar_active_hover_bg()
        } else {
            T::TERM_BG
        })
    } else if hovered {
        Some(T::bar_hover_bg())
    } else {
        top_state
            .filter(|_| urgent)
            .map(|st| T::bar_surface_bg(st, frame, false, false, false))
    };
    let left_cap = match bg {
        Some(c) if activity_open => T::pill_left_rail(c),
        Some(c) => T::pill_left(c),
        None => Span::raw(" "),
    };
    let right_cap = match bg {
        Some(c) => T::pill_right(c),
        None => Span::raw(" "),
    };
    let icon = T::activity_rex_icon(top_state);

    if top_state.is_none() {
        // Quiet state: show `[Rex quiet capsule] quiet` (10c), degrading cleanly to `[capsule]` (4c) when tight.
        let full = vec![
            left_cap.clone(),
            render_solo_rex_capsule(icon, false, true, bg, icon_stacks),
            T::span_styled(
                "quiet",
                Some(if hovered || activity_open {
                    T::GREEN
                } else {
                    T::OV0
                }),
                bg,
                hovered || activity_open,
            ),
            right_cap.clone(),
        ];
        if T::spans_width(&full) <= max_w {
            return full;
        }
        let compact = vec![
            left_cap,
            render_solo_rex_capsule(icon, false, false, bg, icon_stacks),
            right_cap,
        ];
        return if T::spans_width(&compact) <= max_w {
            compact
        } else {
            Vec::new()
        };
    }

    let mut segs = vec![
        left_cap,
        render_solo_rex_capsule(icon, unseen, true, bg, icon_stacks),
    ];
    segs.extend(counts.spans(frame, bg));
    segs.push(right_cap);
    if T::spans_width(&segs) <= max_w {
        segs
    } else {
        Vec::new()
    }
}

/// Chrome-style fixed standard tab width (24 cols ≈ Chrome's 240px desktop tab at ~10px/cell).
/// When the strip is crowded, all tabs shrink uniformly together.
const CHROME_TAB_WIDTH: usize = 24;

fn allocate_chrome_tab_widths(count: usize, usable: usize, active: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    if count * CHROME_TAB_WIDTH <= usable {
        return vec![CHROME_TAB_WIDTH; count];
    }
    let base = usable / count;
    let rem = usable % count;
    let mut widths = vec![base; count];
    for offset in 0..rem {
        widths[(active + offset) % count] += 1;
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
    available: usize,
    hover: BarHover,
    dragging: Option<i64>,
    frame: usize,
    icon_stacks: &IconStackCache,
) -> BarLine {
    let mut line = BarLine::default();
    let n = state.tabs.len();
    // Chrome Seamless: 0-col gap between tabs and flush 3-col `+` button (adjacent idle tabs
    // and an idle `+` following an idle tab are separated by a 1px hairline divider).
    const PLUS_WIDTH: usize = 3;
    let show_plus = available >= PLUS_WIDTH + n * 3;
    let room = available - if show_plus { PLUS_WIDTH } else { 0 };
    let mut prev_elevated = true;

    if n > 0 && room > 0 {
        // Keep the active tab on screen even when there are more tabs than terminal columns.
        let min_width = n.to_string().len();
        let count = n.min((room / min_width).max(1));
        let active = state.tabs.iter().position(|t| t.active).unwrap_or(0);
        let first = active.saturating_sub(count / 2).min(n - count);
        let remote = split_session_display(&state.session).0.is_some();
        let closable = n > 1;
        let tab_ctx = TabRenderCtx {
            max_title_w: CHROME_TAB_WIDTH.saturating_sub(if closable { 9 } else { 7 }),
            is_remote: remote,
            hover,
            dragging_id: dragging,
            frame,
            icon_stacks,
        };
        let pills: Vec<_> = state.tabs[first..first + count]
            .iter()
            .enumerate()
            .map(|(i, tab)| TabPill::new(tab, first + i + 1, tab_ctx))
            .collect();
        let widths = allocate_chrome_tab_widths(count, room, active - first);
        for (i, (pill, width)) in pills.into_iter().zip(widths).enumerate() {
            let elevated = pill.is_elevated();
            let leading_divider = i > 0 && !elevated && !prev_elevated;
            prev_elevated = elevated;
            let id = pill.id;
            let (spans, close) = pill.fit(width, closable, leading_divider);
            line.push(spans, HitKind::Tab, id, close);
        }
    }
    if show_plus {
        let hovered = hover.kind == Some(HitKind::NewTab);
        let plus_spans = if hovered {
            T::badge_pill_spans(
                "+",
                T::GREEN,
                T::mix_rgb(T::BAR_BG, T::GREEN, 0.16),
                None,
                true,
            )
        } else if !prev_elevated {
            vec![
                T::span_full(
                    T::VG_TAB_DIV.to_string(),
                    Some(T::SURFACE1),
                    None,
                    false,
                    None,
                ),
                T::span_full("+ ", Some(T::OV1), None, false, None),
            ]
        } else {
            // Chrome Seamless: transparent flush `+` at idle (open air on Row 0), lifting on hover.
            vec![T::span_full(" + ", Some(T::OV1), None, false, None)]
        };
        line.push(plus_spans, HitKind::NewTab, 0, false);
    }
    line
}

fn layout_bar(
    cols: usize,
    state: &BarState,
    hover: BarHover,
    dragging: Option<i64>,
    frame: usize,
    icon_stacks: &IconStackCache,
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
        icon_stacks,
    );
    let session_w = T::spans_width(&session);
    line.pad_to(1);
    if session_w + 2 <= cols {
        line.push(session, HitKind::Session, 0, false);
        line.pad_to((line.col + 2).min(cols - 1));
    }

    // Right-side controls yield to the session and a minimum tab strip.
    let right_budget = cols.saturating_sub(line.col + 1 + 10);
    let alerts = build_alerts_pill(
        state,
        right_budget,
        hover.kind == Some(HitKind::Alerts),
        frame,
        icon_stacks,
    );
    let alerts_w = T::spans_width(&alerts);
    let right_start = cols - 1 - alerts_w;
    let end = right_start - if alerts_w > 0 { 2 } else { 0 };
    let center = center_strip(state, end - line.col, hover, dragging, frame, icon_stacks);
    line.append_centered(center, cols, end);

    if alerts_w > 0 {
        line.pad_to(right_start);
        line.push(alerts, HitKind::Alerts, 0, false);
    }
    line
}

pub(super) fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
    icon_stacks: &IconStackCache,
) -> Vec<BarHit> {
    if area.is_empty() {
        return Vec::new();
    }
    let line = layout_bar(
        area.width as usize,
        state,
        hover,
        dragging_tab_id,
        frame,
        icon_stacks,
    );
    T::render_attached_tab_bar(buf, area, line.spans);
    line.hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::BarTab;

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
            hub_view: String::new(),
        }
    }

    #[test]
    fn crowded_strip_keeps_active_tab_and_hits_within_bounds() {
        let mut state = sample_bar_state();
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
        let stacks = IconStackCache::default();
        for cols in 0..=220 {
            let layout = layout_bar(cols, &state, BarHover::default(), None, 0, &stacks);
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
            hub_view: String::new(),
        };
        assert!(is_animated(&state));
        let area = Rect::new(0, 0, 140, 1);
        let mut buf = Buffer::empty(area);
        let stacks = IconStackCache::default();
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 6, &stacks);

        let tab_text = |id: i64| -> String {
            let h = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| buf[(x, 0)].symbol()).collect()
        };

        let t1 = tab_text(1);
        assert!(t1.contains(T::program_icon("claude").0.trim()));
        assert!(!t1.contains(T::spinner_glyph(6).trim()));
        assert!(t1.contains(" 2 "));
        assert!(t1.contains(T::state_glyph_with_progress("working", Some(50), 6).0.trim()));
        assert!(t1.contains(crate::vg_atlas::split_map_vg_char(
            crate::protocol::SplitKind::L3,
            Some(0),
        )));

        let t2 = tab_text(2);
        assert!(t2.contains(T::program_icon("codex").0.trim()));
        assert!(t2.contains(T::sonar_glyph("blocked", 6).trim()));
        assert!(t2.contains(crate::vg_atlas::split_map_vg_char(
            crate::protocol::SplitKind::H2,
            Some(0),
        )));

        let t3 = tab_text(3);
        assert!(t3.contains(T::sonar_glyph("error", 6).trim()));
        assert!(t3.contains(T::ICON_ZOOM.trim()));
        assert!(!t3.contains(crate::vg_atlas::split_map_vg_char(
            crate::protocol::SplitKind::G4,
            Some(0),
        )));

        let t4 = tab_text(4);
        assert!(!t4.chars().any(crate::vg_atlas::is_split_map_char));

        let t5 = tab_text(5);
        assert!(t5.contains(T::spinner_glyph(6).trim()));

        // Switching active_group_id updates the split icon to highlight the focused pane,
        // and extended topologies like 3h / 4l render their own focus-aware glyphs.
        let mut focus_state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "three-cols".into(),
                    active: true,
                    layout: "splits".into(),
                    group_ids: vec![1, 2, 3],
                    active_group_id: Some(1),
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(1))),
                        two: Some(Box::new(BarSplitNode::Branch {
                            h: true,
                            one: Some(Box::new(BarSplitNode::Leaf(2))),
                            two: Some(Box::new(BarSplitNode::Leaf(3))),
                        })),
                    }),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "tall-four".into(),
                    active: false,
                    layout: "splits".into(),
                    group_ids: vec![10, 20, 30, 40],
                    active_group_id: Some(30),
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(10))),
                        two: Some(Box::new(BarSplitNode::Branch {
                            h: false,
                            one: Some(Box::new(BarSplitNode::Leaf(20))),
                            two: Some(Box::new(BarSplitNode::Branch {
                                h: false,
                                one: Some(Box::new(BarSplitNode::Leaf(30))),
                                two: Some(Box::new(BarSplitNode::Leaf(40))),
                            })),
                        })),
                    }),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let render_tab_text = |st: &BarState, id: i64| -> String {
            let mut b = Buffer::empty(area);
            let hs = render_bar(&mut b, area, st, BarHover::default(), None, 0, &stacks);
            let h = hs
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| b[(x, 0)].symbol()).collect()
        };
        let h3_s0 = render_tab_text(&focus_state, 1);
        let l4_s2 = render_tab_text(&focus_state, 2);
        assert!(h3_s0.contains(crate::vg_atlas::split_map_vg_char(crate::protocol::SplitKind::H3, Some(0))));
        assert!(l4_s2.contains(crate::vg_atlas::split_map_vg_char(crate::protocol::SplitKind::L4, Some(2))));
        focus_state.tabs[0].active_group_id = Some(3);
        let h3_s2 = render_tab_text(&focus_state, 1);
        assert!(h3_s2.contains(crate::vg_atlas::split_map_vg_char(crate::protocol::SplitKind::H3, Some(2))));
        assert_ne!(h3_s0, h3_s2);
    }

    #[test]
    fn renders_foreground_program_icons_and_unified_1a_2a_titles() {
        let state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "✳ Claude Code".into(),
                    app: "claude".into(),
                    osc_title: "Fix push".into(),
                    cwd: "/srv/app".into(),
                    active: true,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "bash".into(),
                    app: "btop".into(),
                    cwd: "/srv/app".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 3,
                    title: "gitui".into(),
                    app: "bash".into(),
                    cwd: "/srv/repo".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 4,
                    title: "ops".into(),
                    pinned_title: true,
                    app: "codex".into(),
                    osc_title: "Approve push".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 5,
                    title: "~/go".into(),
                    app: "fish".into(),
                    cwd: "/srv/go".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 6,
                    title: "~/go".into(),
                    app: "my-cli".into(),
                    cwd: "/srv/go".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 7,
                    title: "btop ~/repo".into(),
                    app: String::new(),
                    cwd: "/srv/repo".into(),
                    ..Default::default()
                },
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
        let stacks = IconStackCache::default();
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);
        let tab_text = |id: i64| -> String {
            let h = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| buf[(x, 0)].symbol()).collect()
        };

        let t1 = tab_text(1);
        assert!(t1.contains(T::program_icon("claude").0.trim()) && t1.contains("Fix push"));

        let t2 = tab_text(2);
        assert!(
            t2.contains(T::program_icon("btop").0.trim())
                && t2.contains("btop")
                && !t2.contains("bash")
        );

        let t3 = tab_text(3);
        assert!(
            t3.contains(T::program_icon("bash").0.trim())
                && !t3.contains(T::program_icon("git").0.trim())
                && t3.contains("/srv/repo")
                && !t3.contains("gitui")
        );

        let t4 = tab_text(4);
        assert!(
            t4.contains(T::program_icon("codex").0.trim())
                && t4.contains("ops")
                && !t4.contains("Approve")
        );

        let t5 = tab_text(5);
        assert!(
            t5.contains(T::program_icon("fish").0.trim())
                && !t5.contains(T::program_icon("go").0.trim())
                && t5.contains("/srv/go")
        );

        let t6 = tab_text(6);
        assert!(t6.contains(T::ICON_PROG_TERM.trim()) && t6.contains("my-cli"));

        let t7 = tab_text(7);
        assert!(t7.contains(T::program_icon("btop").0.trim()) && t7.contains("btop"));

        let t8 = tab_text(8);
        assert!(t8.contains(T::program_icon("fish").0.trim()) && t8.contains("/srv/repo"));
    }

    #[test]
    fn two_row_attached_tabs_render_caps_cyan_accent_and_invariant_hits() {
        let mut st = sample_bar_state();
        st.tabs[0].title = "中文title".into();
        let cols = 120u16;

        let area1 = Rect::new(0, 0, cols, 1);
        let mut buf1 = Buffer::empty(area1);
        let stacks = IconStackCache::default();
        let hits1 = render_bar(&mut buf1, area1, &st, BarHover::default(), Some(1), 6, &stacks);

        let area2 = Rect::new(0, 0, cols, 2);
        let mut buf2 = Buffer::empty(area2);
        let hits2 = render_bar(&mut buf2, area2, &st, BarHover::default(), Some(1), 6, &stacks);
        assert_eq!(hits2, hits1);
        assert_eq!(buf2[(0, 1)].symbol(), " ");
        assert_eq!(buf2[(0, 1)].bg, ratatui::style::Color::Reset);

        let tab1 = hits2
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        assert_eq!(
            buf2[(tab1.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL_CYAN.to_string()
        );
        let row1_str: String = (0..cols).map(|x| buf2[(x, 1)].symbol()).collect();
        assert!(row1_str.contains("中 文 title"));

        // Hovering '+' or Close never shifts tab hitboxes.
        let mut buf_hov = Buffer::empty(area2);
        let hits_hov = render_bar(
            &mut buf_hov,
            area2,
            &st,
            BarHover {
                kind: Some(HitKind::Close),
                tab_id: 1,
            },
            None,
            6,
            &stacks,
        );
        assert_eq!(hits_hov, hits2);

        // Inactive `done` tab stays at 0 FPS and renders zero-width GREEN top accent without shifting hitboxes.
        let mut done_st = BarState {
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
                    status: "done".into(),
                    ..Default::default()
                },
            ],
            done: 1,
            ..Default::default()
        };
        assert!(!is_animated(&done_st));
        let mut buf_done = Buffer::empty(area2);
        let hits_done = render_bar(
            &mut buf_done,
            area2,
            &done_st,
            BarHover::default(),
            None,
            0,
            &stacks,
        );
        let t2 = hits_done
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        assert_eq!(
            buf_done[(t2.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL_GREEN.to_string()
        );
        done_st.tabs[1].status.clear();
        let hits_idle = render_bar(
            &mut Buffer::empty(area2),
            area2,
            &done_st,
            BarHover::default(),
            None,
            0,
            &stacks,
        );
        assert_eq!(hits_done, hits_idle);
    }

    #[test]
    fn chrome_seamless_fixed_width_tabs_eliminate_gaps_and_shrink_uniformly() {
        let long_ascii = "Investigating tab width budgeting across ultrawide displays and very long Claude Code OSC titles";
        let long_cjk =
            "超长中文标签标题测试用于验证单个标签永远不会超过固定宽度并且优雅截断";

        // 1. Single tab with an extremely long ASCII or CJK title stays at exact CHROME_TAB_WIDTH (24c).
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
                let stacks = IconStackCache::default();
                let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);
                let tab1 = hits
                    .iter()
                    .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
                    .unwrap();
                let tab_w = (tab1.x1 - tab1.x0) as usize;
                assert_eq!(
                    tab_w, CHROME_TAB_WIDTH,
                    "single uncrowded tab must use fixed Chrome width {CHROME_TAB_WIDTH} at cols={cols}"
                );
                let txt: String = (tab1.x0..tab1.x1).map(|x| buf[(x, 1)].symbol()).collect();
                assert!(
                    txt.contains('…'),
                    "truncated single tab should end with ellipsis: {txt:?}"
                );
            }
        }

        // 2. Multi-tab bar: all tabs share exact fixed width CHROME_TAB_WIDTH with 0-col gaps,
        //    right-pinned close buttons, transparent idle tabs, and hairline divider ONLY between
        //    adjacent idle tabs (hidden next to active/hovered/alert tabs).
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
        let stacks = IconStackCache::default();
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);
        let span_range = |id: i64| -> (u16, u16) {
            let t = hits
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            let c = hits
                .iter()
                .find(|h| h.kind == HitKind::Close && h.tab_id == id)
                .unwrap();
            (t.x0, c.x1)
        };
        let (x1_0, x1_1) = span_range(1);
        let (x2_0, x2_1) = span_range(2);
        let (x3_0, x3_1) = span_range(3);
        assert_eq!((x1_1 - x1_0) as usize, CHROME_TAB_WIDTH);
        assert_eq!((x2_1 - x2_0) as usize, CHROME_TAB_WIDTH);
        assert_eq!((x3_1 - x3_0) as usize, CHROME_TAB_WIDTH);
        // Zero-column gap between tabs: tabs sit flush.
        assert_eq!(x1_1, x2_0, "tab 1 and tab 2 must sit flush (0-col gap)");
        assert_eq!(x2_1, x3_0, "tab 2 and tab 3 must sit flush (0-col gap)");
        // Active tab 1 is elevated (Row 0 cyan top cap); idle tabs 2 & 3 have open air on Row 0.
        assert_eq!(
            buf[(x1_0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL_CYAN.to_string()
        );
        assert_eq!(buf[(x2_0, 0)].symbol(), " ");
        assert_eq!(buf[(x3_0, 0)].symbol(), " ");
        // Hairline divider appears on tab 3 (idle after idle tab 2), NOT on tab 2 (idle after active tab 1).
        assert_eq!(buf[(x2_0, 1)].symbol(), " ");
        assert_eq!(buf[(x3_0, 1)].symbol(), T::VG_TAB_DIV.to_string());
        assert_eq!(buf[(x3_0, 1)].fg, T::SURFACE1);
        // Row 1 idle padding and bar margins stay clean transparent spaces (no retired U+1000A3 bottom rule).
        let row1_txt: String = (0..cols).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(
            !row1_txt.contains('\u{1000A3}'),
            "bar row 1 must stay clean without retired bottom rule U+1000A3: {row1_txt:?}"
        );
        assert_eq!(buf[(0, 1)].symbol(), " ");
        assert_eq!(buf[(x3_0, 1)].bg, ratatui::style::Color::Reset);
        // Hovering tab 2 lifts it into an elevated rounded tab and hides tab 3's leading divider.
        let mut buf_hov = Buffer::empty(area);
        let _ = render_bar(
            &mut buf_hov,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::Tab),
                tab_id: 2,
            },
            None,
            0,
            &stacks,
        );
        assert_eq!(
            buf_hov[(x2_0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL.to_string()
        );
        assert_eq!(buf_hov[(x3_0, 1)].symbol(), " ");

        // Chrome Seamless `+` button: sits flush at 0-col gap after the last tab (with a 1px hairline
        // after an idle tab, hidden on hover) and lifts cleanly on hover with invariant 3c width.
        let plus_hit = hits.iter().find(|h| h.kind == HitKind::NewTab).unwrap();
        assert_eq!(plus_hit.x0, x3_1, "+ button must sit flush after last tab (0-col gap)");
        assert_eq!(plus_hit.x1 - plus_hit.x0, 3);
        assert_eq!(buf[(plus_hit.x0, 0)].symbol(), " ");
        assert_eq!(buf[(plus_hit.x0, 1)].symbol(), T::VG_TAB_DIV.to_string());
        assert_eq!(buf[(plus_hit.x0 + 1, 1)].symbol(), "+");
        let mut buf_plus_hov = Buffer::empty(area);
        let hits_plus_hov = render_bar(
            &mut buf_plus_hov,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::NewTab),
                tab_id: 0,
            },
            None,
            0,
            &stacks,
        );
        let plus_hit_hov = hits_plus_hov
            .iter()
            .find(|h| h.kind == HitKind::NewTab)
            .unwrap();
        assert_eq!(plus_hit_hov, plus_hit);
        assert_eq!(
            buf_plus_hov[(plus_hit.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL.to_string()
        );
        // Hovering the last tab hides the hairline before `+` while keeping its hitbox invariant.
        let mut buf_t3_hov = Buffer::empty(area);
        let hits_t3_hov = render_bar(
            &mut buf_t3_hov,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::Tab),
                tab_id: 3,
            },
            None,
            0,
            &stacks,
        );
        assert_eq!(hits_t3_hov, hits);
        assert_eq!(buf_t3_hov[(plus_hit.x0, 1)].symbol(), " ");

        for id in [1i64, 2] {
            let (x0, x1) = span_range(id);
            let txt: String = (x0..x1).map(|x| buf[(x, 1)].symbol()).collect();
            assert!(
                txt.contains('…'),
                "tab {id} should truncate with ellipsis: {txt:?}"
            );
            assert!(
                txt.contains('×'),
                "tab {id} should preserve right-pinned close button: {txt:?}"
            );
        }

        // 3. Crowded bar (6 tabs at 120 cols) shrinks all tabs uniformly together.
        let crowded = BarState {
            session: "dev".into(),
            tabs: (1..=6)
                .map(|id| BarTab {
                    tab_id: id,
                    title: if id == 1 { "claude".into() } else { "fish".into() },
                    app: if id == 1 { "claude".into() } else { "fish".into() },
                    active: id == 1,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut buf_crowd = Buffer::empty(area);
        let hits_crowd = render_bar(&mut buf_crowd, area, &crowded, BarHover::default(), None, 0, &stacks);
        let widths: Vec<usize> = (1..=6)
            .map(|id| {
                let t = hits_crowd.iter().find(|h| h.kind == HitKind::Tab && h.tab_id == id).unwrap();
                let c = hits_crowd.iter().find(|h| h.kind == HitKind::Close && h.tab_id == id).unwrap();
                (c.x1 - t.x0) as usize
            })
            .collect();
        let min_w = *widths.iter().min().unwrap();
        let max_w = *widths.iter().max().unwrap();
        assert!(max_w < CHROME_TAB_WIDTH && max_w - min_w <= 1, "crowded tabs must shrink uniformly: {widths:?}");

        // 4. Long idle-shell CWD fish-shortens ancestors to keep the leaf directory visible within 24c.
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
            &stacks,
        );
        let t1 = hits_cwd
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let c1 = hits_cwd
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .unwrap();
        assert_eq!((c1.x1 - t1.x0) as usize, CHROME_TAB_WIDTH);
        let cwd_txt: String = (t1.x0..c1.x1).map(|x| buf_cwd[(x, 1)].symbol()).collect();
        assert!(
            cwd_txt.contains("kitty-herdr"),
            "shortened CWD should preserve leaf directory name: {cwd_txt:?}"
        );
    }

    #[test]
    fn renders_rex_horizontal_overlapping_pane_icons_alongside_split_map() {
        use crate::bar::stack::{VG_STACK_1P_BASE, VG_STACK_2P_BASE, VG_STACK_3P_BASE};
        use crate::protocol::{BarPane, BarSplitNode};

        let mut state = BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "Fix push".into(),
                    app: "claude".into(),
                    active: true,
                    layout: "splits".into(),
                    group_ids: vec![1, 2, 3],
                    active_group_id: Some(1),
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(1))),
                        two: Some(Box::new(BarSplitNode::Branch {
                            h: false,
                            one: Some(Box::new(BarSplitNode::Leaf(2))),
                            two: Some(Box::new(BarSplitNode::Leaf(3))),
                        })),
                    }),
                    panes: vec![
                        BarPane {
                            app: "claude".into(),
                            title: "Claude".into(),
                        },
                        BarPane {
                            app: "nvim".into(),
                            title: "tab.rs".into(),
                        },
                        BarPane {
                            app: "fish".into(),
                            title: "~/repo".into(),
                        },
                    ],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "~/work".into(),
                    app: "fish".into(),
                    active: false,
                    layout: "splits".into(),
                    group_ids: vec![4, 5],
                    active_group_id: Some(4),
                    splits: Some(BarSplitNode::Branch {
                        h: true,
                        one: Some(Box::new(BarSplitNode::Leaf(4))),
                        two: Some(Box::new(BarSplitNode::Leaf(5))),
                    }),
                    // Duplicate fish panes must stay stacked (no dedupe).
                    panes: vec![
                        BarPane {
                            app: "fish".into(),
                            title: "~/a".into(),
                        },
                        BarPane {
                            app: "fish".into(),
                            title: "~/b".into(),
                        },
                    ],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 3,
                    title: "~/single".into(),
                    app: "fish".into(),
                    active: false,
                    layout: "splits".into(),
                    group_ids: vec![6],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let mut stacks = IconStackCache::new(0.50);
        prepare_bar_icon_stacks(&state, &mut stacks);
        let apc = stacks.take_pending_apc();
        // Solo capsules in 1p bucket, 2-pane stack in 2p bucket, 3-pane stack in 3p bucket.
        assert!(apc.contains(&format!("cp={VG_STACK_1P_BASE:x};fmt=vg;")));
        assert!(apc.contains(&format!("cp={VG_STACK_2P_BASE:x};fmt=vg;")));
        assert!(apc.contains(&format!("cp={VG_STACK_3P_BASE:x};fmt=vg;")));

        let area = Rect::new(0, 0, 140, 2);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);

        let tab_text = |b: &Buffer, hs: &[BarHit], id: i64| -> String {
            let h = hs
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| b[(x, 1)].symbol()).collect()
        };

        let t1 = tab_text(&buf, &hits, 1);
        let s1: String = (0u32..5)
            .map(|o| char::from_u32(VG_STACK_3P_BASE + o).unwrap())
            .collect();
        assert!(t1.contains(&s1), "tab 1 missing 5-cell 3-pane Rex stack: {t1:?}");
        assert!(
            t1.contains(crate::vg_atlas::split_map_vg_char(
                crate::protocol::SplitKind::L3,
                Some(0),
            )),
            "tab 1 must keep right-side split-layout map: {t1:?}"
        );

        // Active tab stack fuses seamlessly into Mocha Base (`TERM_BG`) with true alpha=0 cutouts.
        let h1 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let stack_x = (h1.x0..h1.x1)
            .find(|&x| {
                buf[(x, 1)].symbol() == char::from_u32(VG_STACK_3P_BASE).unwrap().to_string()
            })
            .unwrap();
        assert_eq!(buf[(stack_x, 1)].bg, T::TERM_BG);

        // Duplicate fish panes still get their own 4-cell stack + 2h split map.
        let t2 = tab_text(&buf, &hits, 2);
        let s2: String = (0u32..4)
            .map(|o| char::from_u32(VG_STACK_2P_BASE + o).unwrap())
            .collect();
        assert!(t2.contains(&s2), "tab 2 duplicate fish panes should stack: {t2:?}");
        assert!(t2.contains(crate::vg_atlas::split_map_vg_char(
            crate::protocol::SplitKind::H2,
            Some(0),
        )));

        // Single-pane tab gets a 2-cell solo Rex capsule (slot 1 in 1p bucket, after claude slot 0).
        let t3 = tab_text(&buf, &hits, 3);
        let solo_fish: String = (2u32..4)
            .map(|o| char::from_u32(VG_STACK_1P_BASE + o).unwrap())
            .collect();
        assert!(t3.contains(&solo_fish), "tab 3 should render solo Rex capsule: {t3:?}");

        // Cycling active pane brings nvim to front and registers a distinct 5-cell stack slot.
        state.tabs[0].panes.rotate_left(1);
        state.tabs[0].active_group_id = Some(2);
        prepare_bar_icon_stacks(&state, &mut stacks);
        assert!(
            stacks
                .take_pending_apc()
                .contains(&format!("cp={:x};fmt=vg;", VG_STACK_3P_BASE + 5))
        );
        let mut buf2 = Buffer::empty(area);
        let hits2 = render_bar(&mut buf2, area, &state, BarHover::default(), None, 0, &stacks);
        let t1_after = tab_text(&buf2, &hits2, 1);
        assert!(!t1_after.contains(&s1));
        assert!(t1_after.contains(char::from_u32(VG_STACK_3P_BASE + 5).unwrap()));

        // Tight single-tab width degrades gracefully from 5-cell 3-pane stack to 2-cell solo capsule.
        let tight_pill = TabPill::new(
            &state.tabs[0],
            1,
            TabRenderCtx {
                max_title_w: 10,
                is_remote: true,
                hover: BarHover::default(),
                dragging_id: None,
                frame: 0,
                icon_stacks: &stacks,
            },
        );
        // prefix(3) + solo_capsule(3) + min_title(1) + close(3) = 10 -> 5-cell stack(6) cannot fit, solo capsule(3) fits.
        let (tight_spans, _) = tight_pill.fit(10, true, false);
        let tight_txt: String = tight_spans.iter().map(|s| s.content.as_ref()).collect();
        let solo_claude: String = (0u32..2)
            .map(|o| char::from_u32(VG_STACK_1P_BASE + o).unwrap())
            .collect();
        assert!(
            tight_txt.contains(&solo_claude),
            "tight tab should fall back to 2-cell solo Rex capsule: {tight_txt:?}"
        );
    }

    #[test]
    fn top_bar_unseen_dot_badges_inactive_attention_and_done_without_shifting() {
        let mut state = BarState {
            session: "dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    app: "claude".into(),
                    title: "claude".into(),
                    active: true,
                    needs_attention: true,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    app: "codex".into(),
                    title: "Allow pnpm".into(),
                    active: false,
                    status: "blocked".into(),
                    needs_attention: true,
                    ..Default::default()
                },
                BarTab {
                    tab_id: 3,
                    app: "cargo".into(),
                    title: "cargo".into(),
                    active: false,
                    status: "done".into(),
                    needs_attention: false,
                    ..Default::default()
                },
            ],
            blocked: 1,
            done: 1,
            ..Default::default()
        };
        let mut stacks = IconStackCache::new(0.50);
        prepare_bar_icon_stacks(&state, &mut stacks);
        let apc = stacks.take_pending_apc();
        assert!(apc.contains("#74c0ff") && apc.contains("#2578e6"));

        let area = Rect::new(0, 0, 120, 2);
        let mut buf = Buffer::empty(area);
        let hits_unseen = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);
        let line: String = (0..area.width).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(
            !line.contains(T::ICON_UNSEEN.trim()),
            "Top Bar must never emit trailing standalone unseen dot: {line:?}"
        );
        let tab_text = |b: &Buffer, hs: &[BarHit], id: i64| -> String {
            let h = hs
                .iter()
                .find(|h| h.kind == HitKind::Tab && h.tab_id == id)
                .unwrap();
            (h.x0..h.x1).map(|x| b[(x, 1)].symbol()).collect()
        };

        let key_t1 = resolve_tab_solo_icon_key(&state.tabs[0]).unwrap();
        let key_t2 = resolve_tab_solo_icon_key(&state.tabs[1]).unwrap();
        let key_t3 = resolve_tab_solo_icon_key(&state.tabs[2]).unwrap();
        let g1 = stacks.get(key_t1).unwrap().to_padded_string();
        let g2 = stacks.get(key_t2).unwrap().to_padded_string();
        let g3 = stacks.get(key_t3).unwrap().to_padded_string();
        assert!(tab_text(&buf, &hits_unseen, 1).contains(&g1));
        assert!(tab_text(&buf, &hits_unseen, 2).contains(&g2));
        assert!(tab_text(&buf, &hits_unseen, 3).contains(&g3));

        // Clearing attention on tab 2 and done on tab 3 switches to unbadged capsules with zero shift.
        state.tabs[1].needs_attention = false;
        state.tabs[2].status.clear();
        prepare_bar_icon_stacks(&state, &mut stacks);
        let mut buf_clear = Buffer::empty(area);
        let hits_clear = render_bar(
            &mut buf_clear,
            area,
            &state,
            BarHover::default(),
            None,
            0,
            &stacks,
        );
        assert_eq!(hits_unseen, hits_clear);
        let g2_clear = stacks
            .get(resolve_tab_solo_icon_key(&state.tabs[1]).unwrap())
            .unwrap()
            .to_padded_string();
        let g3_clear = stacks
            .get(resolve_tab_solo_icon_key(&state.tabs[2]).unwrap())
            .unwrap()
            .to_padded_string();
        assert_ne!(g2, g2_clear);
        assert_ne!(g3, g3_clear);
        assert!(tab_text(&buf_clear, &hits_clear, 2).contains(&g2_clear));
        assert!(tab_text(&buf_clear, &hits_clear, 3).contains(&g3_clear));
    }

    #[test]
    fn chrome_seamless_session_and_activity_use_rex_capsules_and_unified_chrome() {
        let mut state = BarState {
            session: "vps:dev".into(),
            tabs: vec![BarTab {
                tab_id: 1,
                app: "claude".into(),
                title: "Fix push".into(),
                active: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut stacks = IconStackCache::new(0.50);
        prepare_bar_icon_stacks(&state, &mut stacks);
        let area = Rect::new(0, 0, 120, 2);

        // 1. Idle remote session & quiet activity sit transparently on BAR_BG (open air on Row 0)
        //    and render their Rex 5:4 capsules + `vps·dev` / `quiet`.
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0, &stacks);
        let sh = hits.iter().find(|h| h.kind == HitKind::Session).unwrap();
        let ah = hits.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
        assert_eq!(buf[(sh.x0, 0)].symbol(), " ");
        assert_eq!(buf[(ah.x0, 0)].symbol(), " ");
        let s_txt: String = (sh.x0..sh.x1).map(|x| buf[(x, 1)].symbol()).collect();
        let a_txt: String = (ah.x0..ah.x1).map(|x| buf[(x, 1)].symbol()).collect();
        let sess_g = stacks
            .get(resolve_session_capsule_key(&state).unwrap())
            .unwrap()
            .to_padded_string();
        let quiet_g = stacks
            .get(resolve_activity_capsule_key(&state).unwrap())
            .unwrap()
            .to_padded_string();
        assert!(s_txt.contains(&sess_g) && s_txt.contains("vps·dev"), "{s_txt:?}");
        assert!(a_txt.contains(&quiet_g) && a_txt.contains("quiet"), "{a_txt:?}");
        assert!(!s_txt.contains(T::ICON_HUB.trim()) && !a_txt.contains(T::ICON_INBOX.trim()));

        // 2. Hovering Session lifts into a single-tone Chrome Seamless tab with invariant width (no 2-tone split).
        let mut buf_shov = Buffer::empty(area);
        let hits_shov = render_bar(
            &mut buf_shov,
            area,
            &state,
            BarHover {
                kind: Some(HitKind::Session),
                tab_id: 0,
            },
            None,
            0,
            &stacks,
        );
        assert_eq!(hits_shov, hits);
        assert_eq!(
            buf_shov[(sh.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL.to_string()
        );
        for x in sh.x0..sh.x1 {
            assert_eq!(buf_shov[(x, 1)].bg, T::bar_hover_bg());
        }

        // 3. Opening Sessions/Search highlights Left Session with CYAN top rail + TERM_BG;
        //    opening Activity highlights Right Activity with CYAN top rail + TERM_BG (and leaves Session flat).
        state.hub_open = true;
        state.hub_view = "search".into();
        let mut buf_sopen = Buffer::empty(area);
        let _ = render_bar(&mut buf_sopen, area, &state, BarHover::default(), None, 0, &stacks);
        assert_eq!(
            buf_sopen[(sh.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL_CYAN.to_string()
        );
        assert_eq!(buf_sopen[(sh.x0 + 1, 1)].bg, T::TERM_BG);
        assert_eq!(buf_sopen[(ah.x0, 0)].symbol(), " ");

        state.hub_view = HUB_VIEW_ACTIVITY.into();
        state.blocked = 1;
        prepare_bar_icon_stacks(&state, &mut stacks);
        let mut buf_aopen = Buffer::empty(area);
        let hits_aopen =
            render_bar(&mut buf_aopen, area, &state, BarHover::default(), None, 0, &stacks);
        let ah_open = hits_aopen.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
        assert_eq!(buf_aopen[(sh.x0, 0)].symbol(), " ");
        assert_eq!(
            buf_aopen[(ah_open.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL_CYAN.to_string()
        );
        for x in ah_open.x0..ah_open.x1 {
            assert_eq!(buf_aopen[(x, 1)].bg, T::TERM_BG);
        }

        // 4. Urgent blocked alert when closed lifts Right Activity with a single uniform breathing surface.
        state.hub_open = false;
        state.hub_view.clear();
        prepare_bar_icon_stacks(&state, &mut stacks);
        let mut buf_urg = Buffer::empty(area);
        let hits_urg = render_bar(&mut buf_urg, area, &state, BarHover::default(), None, 6, &stacks);
        let ah_urg = hits_urg.iter().find(|h| h.kind == HitKind::Alerts).unwrap();
        assert_eq!(
            buf_urg[(ah_urg.x0, 0)].symbol(),
            crate::vg_atlas::VG_TAB_TL.to_string()
        );
        let expected_bg = T::bar_surface_bg("blocked", 6, false, false, false);
        for x in ah_urg.x0..ah_urg.x1 {
            assert_eq!(buf_urg[(x, 1)].bg, expected_bg);
        }
    }
}
