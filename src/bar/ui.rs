use crate::protocol::{BarState, BarTab};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    Session,
    Tab,
    Close,
    NewTab,
    Alerts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarHit {
    pub x0: u16,
    pub x1: u16,
    pub kind: HitKind,
    pub tab_id: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BarHover {
    pub kind: Option<HitKind>,
    pub tab_id: i64,
}

pub fn is_animated(state: &BarState) -> bool {
    state.errors > 0
        || state.working > 0
        || state.blocked > 0
        || state.tabs.iter().any(|t| T::is_pulsing_state(&t.status))
}

fn parse_status_text_progress(status_text: &str) -> (String, Option<i64>) {
    let mut rest: Vec<&str> = Vec::new();
    let mut pct: Option<i64> = None;
    for tok in status_text.split_whitespace() {
        if pct.is_none()
            && let Some(raw) = tok.strip_suffix('%')
            && let Ok(val) = raw.parse::<i64>()
        {
            pct = Some(val.clamp(0, 100));
            continue;
        }
        rest.push(tok);
    }
    (rest.join(" "), pct)
}

fn tab_status_span(
    tab: &BarTab,
    frame: usize,
    bg: Color,
    bold: bool,
    ul: Option<Color>,
) -> (Option<Span<'static>>, Option<i64>) {
    let st = tab.status.as_str();
    let (rest, pct) = parse_status_text_progress(&tab.status_text);
    let txt = match st {
        "working" => T::icon_text(&T::spinner_glyph(frame), &rest),
        "blocked" | "error" => T::icon_text(&T::sonar_glyph(st, frame), &rest),
        "done" if !tab.active => T::icon_text(T::ICON_CHECK, &rest),
        _ => return (None, None),
    };
    let donut_pct = matches!(st, "working" | "blocked").then_some(pct).flatten();
    (
        Some(T::span_full(
            txt,
            Some(T::pulse_color(st, frame)),
            Some(bg),
            bold,
            ul,
        )),
        donut_pct,
    )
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
    if max_w < 6 {
        return Vec::new();
    }
    let hub_fg = if hovered || state.hub_open {
        T::CYAN
    } else {
        T::SUB1
    };
    let hub_cap_w = 1 + T::display_width(T::ICON_HUB) + 1;

    if state.session.is_empty() {
        let cap_bg = if hovered {
            T::blend(T::CYAN, 0.34)
        } else if state.hub_open {
            T::blend(T::CYAN, 0.26)
        } else {
            T::SURFACE0
        };
        let body_bg = if hovered {
            T::blend(T::CYAN, 0.16)
        } else if state.hub_open {
            T::blend(T::CYAN, 0.12)
        } else {
            T::TILE_BG
        };
        return vec![
            T::pill_left(cap_bg),
            T::span_styled(
                format!("{}{}", T::ICON_HUB, T::icon_gap(T::ICON_HUB)),
                Some(hub_fg),
                Some(cap_bg),
                true,
            ),
            T::span_styled(" hub", Some(T::TEXT), Some(body_bg), true),
            T::pill_right(body_bg),
        ];
    }

    let (machine, short_raw) = split_session_display(&state.session);
    if let Some(host_raw) = machine {
        let cap_bg = if hovered {
            T::blend(T::CYAN, 0.34)
        } else if state.hub_open {
            T::blend(T::CYAN, 0.26)
        } else {
            T::blend(T::MAUVE, 0.30)
        };
        let cap_fg = if hovered || state.hub_open {
            T::CYAN
        } else {
            T::MAUVE
        };
        let body_bg = if hovered {
            T::blend(T::CYAN, 0.16)
        } else if state.hub_open {
            T::blend(T::CYAN, 0.12)
        } else {
            T::blend(T::MAUVE, 0.14)
        };

        let host_icon = format!("{}{}", T::ICON_REMOTE, T::icon_gap(T::ICON_REMOTE));
        let host_prefix_w = 1 + T::display_width(&host_icon);
        if max_w >= host_prefix_w + 7 {
            let mut host = host_raw.to_owned();
            let mut short = short_raw.to_owned();
            let cap_need = host_prefix_w + T::display_width(&host) + 1;
            let body_need = 1 + T::display_width(&short) + 1;
            if cap_need + body_need > max_w {
                let host_budget = T::display_width(&host)
                    .min(max_w.saturating_sub(host_prefix_w + 5))
                    .max(2);
                host = T::truncate(&host, host_budget);
                let cap_need = host_prefix_w + T::display_width(&host) + 1;
                let short_budget = max_w.saturating_sub(cap_need + 2).max(2);
                short = T::truncate(&short, short_budget);
            }
            return vec![
                T::pill_left(cap_bg),
                T::span_styled(host_icon, Some(cap_fg), Some(cap_bg), true),
                T::span_styled(format!("{host} "), Some(cap_fg), Some(cap_bg), true),
                T::span_styled(format!(" {short}"), Some(T::TEXT), Some(body_bg), true),
                T::pill_right(body_bg),
            ];
        }
    }

    let cap_bg = if hovered {
        T::blend(T::CYAN, 0.34)
    } else if state.hub_open {
        T::blend(T::CYAN, 0.26)
    } else {
        T::SURFACE0
    };
    let body_bg = if hovered {
        T::blend(T::CYAN, 0.16)
    } else if state.hub_open {
        T::blend(T::CYAN, 0.12)
    } else {
        T::TILE_BG
    };
    let short_budget = max_w.saturating_sub(hub_cap_w + 2).max(1);
    let short = T::truncate(short_raw, short_budget);

    vec![
        T::pill_left(cap_bg),
        T::span_styled(
            format!("{}{}", T::ICON_HUB, T::icon_gap(T::ICON_HUB)),
            Some(hub_fg),
            Some(cap_bg),
            true,
        ),
        T::span_styled(format!(" {short}"), Some(T::TEXT), Some(body_bg), true),
        T::pill_right(body_bg),
    ]
}

fn build_alerts_pill(state: &BarState, hovered: bool, frame: usize) -> Vec<Span<'static>> {
    let live_total = state.errors + state.blocked + state.working + state.done;
    if live_total == 0 {
        let bg = if hovered {
            T::blend(T::CYAN, 0.22)
        } else {
            T::TILE_BG
        };
        return vec![
            T::pill_left(bg),
            T::span_styled(
                T::ICON_PROGRAMS,
                Some(if hovered { T::CYAN } else { T::OV0 }),
                Some(bg),
                hovered,
            ),
            T::pill_right(bg),
        ];
    }

    let top_state = if state.errors > 0 {
        "error"
    } else if state.blocked > 0 {
        "blocked"
    } else if state.working > 0 {
        "working"
    } else {
        "done"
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
    let num_fg = if hovered { T::TEXT } else { T::SUB1 };

    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    for (st, count) in [
        ("error", state.errors),
        ("blocked", state.blocked),
        ("working", state.working),
        ("done", state.done),
    ] {
        if count > 0 {
            items.push(T::state_spans(
                st,
                frame,
                &count.to_string(),
                num_fg,
                Some(body_bg),
                hovered,
            ));
        }
    }

    let mut segs = vec![
        T::pill_left(cap_bg),
        T::span_styled(
            format!("{}{}", T::ICON_PROGRAMS, T::icon_gap(T::ICON_PROGRAMS)),
            Some(if hovered { T::CYAN } else { accent }),
            Some(cap_bg),
            true,
        ),
        T::span_styled(" ", None, Some(body_bg), false),
    ];
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            segs.push(T::span_styled("  ", None, Some(body_bg), false));
        }
        segs.extend(item);
    }
    segs.push(T::pill_right(body_bg));
    segs
}

type TabSuffix = (std::borrow::Cow<'static, str>, Color);

struct FittedTabBody {
    prog: Option<(&'static str, Color)>,
    status: Option<Span<'static>>,
    title: String,
    suffixes: Vec<TabSuffix>,
}

fn fit_tab_body(
    title: &str,
    prog_icon: Option<(&'static str, Color)>,
    status_span: Option<Span<'static>>,
    suffixes: &[TabSuffix],
    budget: usize,
) -> FittedTabBody {
    let min_title = usize::from(!title.is_empty());
    let mut remaining = budget;

    let mut kept_status = None;
    if let Some(st) = status_span {
        let need = T::display_width(st.content.as_ref()) + usize::from(!title.is_empty());
        if remaining >= need + min_title {
            kept_status = Some(st);
            remaining -= need;
        }
    }

    let mut kept_prog = None;
    if let Some((icon, col)) = prog_icon {
        let has_after = !title.is_empty() || kept_status.is_some();
        let sep = if has_after {
            T::display_width(T::icon_gap(icon))
        } else {
            0
        };
        let need = T::display_width(icon) + sep;
        if remaining >= need + min_title {
            kept_prog = Some((icon, col));
            remaining -= need;
        }
    }

    let mut kept_suffixes: Vec<TabSuffix> = Vec::new();
    for (icon, col) in suffixes {
        let need = T::display_width(icon.as_ref())
            + usize::from(
                !title.is_empty()
                    || kept_status.is_some()
                    || kept_prog.is_some()
                    || !kept_suffixes.is_empty(),
            );
        if remaining >= need + min_title {
            kept_suffixes.push((icon.clone(), *col));
            remaining -= need;
        }
    }

    FittedTabBody {
        prog: kept_prog,
        status: kept_status,
        title: T::truncate(title, remaining),
        suffixes: kept_suffixes,
    }
}

fn resolve_tab_icon_and_title(
    tab: &BarTab,
    index: usize,
    is_remote: bool,
) -> ((&'static str, Color), String) {
    let raw_title = crate::protocol::collapse_ws(&tab.title);
    let raw_app = crate::protocol::collapse_ws(&tab.app);
    let raw_osc_title = crate::protocol::collapse_ws(&tab.osc_title);
    let raw_cwd = crate::protocol::collapse_ws(&tab.cwd);

    // 0ms fast-path when daemon `app` is absent (unmanaged Kitty tab) or still reports a shell
    // (e.g. fish already updated OSC 2 to "btop ~" or "gitui ~" right before herdr-core's
    // 500ms watch_foreground emits "foreground").
    let fast_title_prog = (!tab.pinned_title
        && raw_osc_title.is_empty()
        && (raw_app.is_empty() || T::is_shell_program(&raw_app))
        && !T::is_shell_program(&raw_title))
        .then(|| T::program_icon_match_title(&raw_title))
        .flatten();

    // Rule 2A (Always Show): 41 full-color brand icons when matched, ICON_TERM fallback on every tab.
    let prog_icon = fast_title_prog
        .or_else(|| T::program_icon_match(&raw_app))
        .or_else(|| T::program_icon_match_title(&raw_title))
        .unwrap_or((T::ICON_TERM, T::OV1));

    // Rule 1A (Smart Unified Text):
    //   1. Manual tab rename (`pinned_title`)
    //   2. Live OSC 7501 title
    //   3. 0ms shell-to-program fast-path command token from live title
    //   4. Non-shell app / foreground command (`btop`, `gitui`, `nvim src/main.rs`, `claude`)
    //   5. Idle shell: short cwd (`~/kitty-herdr`) → fallback Kitty title → fallback app
    //   6. Fallback `"tab N"`
    let title = if tab.pinned_title && !raw_title.is_empty() {
        raw_title
    } else if !raw_osc_title.is_empty() {
        raw_osc_title
    } else if fast_title_prog.is_some() {
        T::first_command_token(&raw_title)
            .unwrap_or(raw_title.as_str())
            .to_owned()
    } else if !raw_app.is_empty() && !T::is_shell_program(&raw_app) {
        raw_app
    } else if !raw_cwd.is_empty() {
        let short = T::short_cwd(&raw_cwd, 28, is_remote);
        if !short.is_empty() {
            short
        } else if !raw_title.is_empty() {
            raw_title
        } else {
            raw_app
        }
    } else if !raw_title.is_empty() {
        raw_title
    } else if !raw_app.is_empty() {
        raw_app
    } else {
        format!("tab {index}")
    };

    (prog_icon, title)
}

#[allow(clippy::too_many_arguments)]
fn build_tab_pill(
    tab: &BarTab,
    index: usize,
    budget: usize,
    closable: bool,
    tab_hovered: bool,
    close_hovered: bool,
    dragging: bool,
    is_remote: bool,
    frame: usize,
) -> (Vec<Span<'static>>, usize, usize) {
    let idx_str = index.to_string();
    // Col 0: rounded left endcap (with flush glowing CYAN rail on focused/dragged tab),
    // Col 1..=idx_str.len(): unboxed shortcut digit + 1 separating space (matching Hub `card_gutter`).
    let prefix_w = idx_str.len() + 2;

    let ul = dragging.then_some(T::CYAN);
    let accent = match tab.status.as_str() {
        "error" | "blocked" | "working" => T::state_color(tab.status.as_str()),
        _ => T::CYAN,
    };
    let focused_rail = tab.active || dragging;
    let body_bg = if dragging
        || (tab.active && tab_hovered && T::status_accent(&tab.status).is_none())
    {
        T::blend(T::CYAN, 0.30)
    } else {
        T::surface_bg(&tab.status, frame, tab.active, true, tab_hovered)
    };
    let digit_fg = if focused_rail {
        T::CYAN
    } else if tab_hovered {
        T::MAUVE
    } else {
        T::blend(T::MAUVE, 0.72)
    };
    let (title_fg, title_bold) = if focused_rail {
        (T::TEXT, true)
    } else if tab_hovered {
        (T::TEXT, false)
    } else {
        (T::SUB0, false)
    };
    let left_cap = if focused_rail {
        T::pill_left_rail(body_bg)
    } else {
        T::pill_left(body_bg)
    };

    if budget < prefix_w + 2 {
        if budget >= prefix_w {
            return (
                vec![
                    left_cap,
                    T::span_full(idx_str, Some(digit_fg), Some(body_bg), true, ul),
                    T::pill_right(body_bg),
                ],
                prefix_w,
                0,
            );
        }
        let txt = T::truncate(&idx_str, budget.max(1));
        let w = T::display_width(&txt);
        return (
            vec![T::span_full(txt, Some(digit_fg), Some(body_bg), true, ul)],
            w,
            0,
        );
    }

    let (prog_icon, title) = resolve_tab_icon_and_title(tab, index, is_remote);
    let prog_icon = Some(prog_icon);
    let (status_span, donut_pct) = tab_status_span(tab, frame, body_bg, title_bold, ul);
    let mut suffixes: Vec<TabSuffix> = Vec::new();
    if let Some(pct) = donut_pct {
        suffixes.push((
            std::borrow::Cow::Owned(T::donut_glyph(pct)),
            T::pulse_color(&tab.status, frame),
        ));
    }
    if tab.is_zoomed() {
        suffixes.push((
            std::borrow::Cow::Borrowed(T::ICON_ZOOM),
            if tab.active { T::CYAN } else { T::OV1 },
        ));
    } else if let Some(split_g) = T::split_map_glyph(tab.split_kind()) {
        let split_col = if tab.active {
            accent
        } else if matches!(tab.status.as_str(), "error" | "blocked") {
            T::pulse_color(&tab.status, frame)
        } else {
            T::OV1
        };
        suffixes.push((std::borrow::Cow::Owned(split_g), split_col));
    }
    if tab.needs_attention && !tab.active && tab.status != "done" {
        suffixes.push((std::borrow::Cow::Borrowed("•"), T::YELLOW));
    }

    let has_close_slot = closable && budget >= prefix_w + 5;
    let tail_w = if has_close_slot { 3 } else { 1 };
    let body_budget = budget.saturating_sub(prefix_w + tail_w);
    let FittedTabBody {
        prog: kept_prog,
        status: kept_st,
        title: kept_title,
        suffixes: kept_sufs,
    } = fit_tab_body(&title, prog_icon, status_span, &suffixes, body_budget);

    let mut segs = vec![
        left_cap,
        T::span_full(format!("{idx_str} "), Some(digit_fg), Some(body_bg), true, ul),
    ];
    let mut need_sep = false;
    if let Some((pi, pc)) = kept_prog {
        let has_after = kept_st.is_some() || !kept_title.is_empty();
        let txt = if has_after {
            format!("{pi}{}", T::icon_gap(pi))
        } else {
            pi.to_owned()
        };
        segs.push(T::span_full(txt, Some(pc), Some(body_bg), false, ul));
        need_sep = !has_after;
    }
    if let Some(st) = kept_st {
        segs.push(st);
        need_sep = true;
    }
    if !kept_title.is_empty() {
        if need_sep {
            segs.push(T::span_full(" ", Some(title_fg), Some(body_bg), false, ul));
        }
        segs.push(T::span_full(
            kept_title,
            Some(title_fg),
            Some(body_bg),
            title_bold,
            ul,
        ));
        need_sep = true;
    }
    for (icon, col) in kept_sufs {
        if need_sep {
            segs.push(T::span_full(" ", Some(title_fg), Some(body_bg), false, ul));
        }
        segs.push(T::span_full(icon, Some(col), Some(body_bg), false, ul));
        need_sep = true;
    }

    let mut close_offset = 0usize;
    if has_close_slot {
        segs.push(T::span_full(" ", Some(title_fg), Some(body_bg), false, ul));
        close_offset = T::spans_width(&segs);
        if dragging {
            segs.push(T::span_full(" ", None, Some(body_bg), false, ul));
        } else if close_hovered {
            segs.push(T::span_full("\u{00d7}", Some(T::RED), Some(body_bg), true, ul));
        } else if tab_hovered {
            segs.push(T::span_full(
                "\u{00d7}",
                Some(T::SUB1),
                Some(body_bg),
                false,
                ul,
            ));
        } else {
            let idle_x = if tab.active {
                T::blend(accent, 0.48)
            } else {
                T::SURFACE1
            };
            segs.push(T::span_full(
                "\u{00d7}",
                Some(idle_x),
                Some(body_bg),
                false,
                ul,
            ));
        }
    }
    segs.push(T::pill_right(body_bg));

    let total_w = T::spans_width(&segs);
    (segs, total_w, close_offset)
}

fn allocate_tab_widths(
    tabs: &[BarTab],
    avail: usize,
    closable: bool,
    gap_w: usize,
    is_remote: bool,
    frame: usize,
) -> Vec<usize> {
    let n = tabs.len();
    if n == 0 || avail == 0 {
        return Vec::new();
    }
    let total_gaps = gap_w * n.saturating_sub(1);
    let usable = avail.saturating_sub(total_gaps).max(n);
    let unconstrained = usable.max(1);
    let ideals: Vec<usize> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            build_tab_pill(
                t,
                i + 1,
                unconstrained,
                closable,
                false,
                false,
                false,
                is_remote,
                frame,
            )
            .1
        })
        .collect();
    if ideals.iter().sum::<usize>() <= usable {
        return ideals;
    }

    let base = (usable / n).max(1);
    let mut widths: Vec<usize> = ideals.iter().map(|&ideal| ideal.min(base)).collect();
    let mut extra = usable.saturating_sub(widths.iter().sum::<usize>());
    let active_idx = tabs.iter().position(|t| t.active).unwrap_or(0);
    if extra > 0 && ideals[active_idx] > widths[active_idx] {
        let add = extra.min(ideals[active_idx] - widths[active_idx]);
        widths[active_idx] += add;
        extra -= add;
    }
    while extra > 0 {
        let needers: Vec<usize> = (0..n).filter(|&i| ideals[i] > widths[i]).collect();
        if needers.is_empty() {
            break;
        }
        let share = (extra / needers.len()).max(1);
        let mut progressed = false;
        for i in needers {
            if extra == 0 {
                break;
            }
            let add = extra.min(share).min(ideals[i] - widths[i]);
            if add > 0 {
                widths[i] += add;
                extra -= add;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    widths
}

/// Build the logical 1-row bar spans and interactive hit regions for `cols`.
/// All pill builders, width budgeting, truncation, centering, and column math live here
/// and are shared identically by both 1-row (`Buffer`) and 2-row (`OSC 66`) renderers.
fn layout_bar(
    cols: usize,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> (Vec<Span<'static>>, Vec<BarHit>) {
    if cols <= 2 {
        return (Vec::new(), Vec::new());
    }

    let is_dragging_any = dragging_tab_id.is_some();
    let is_remote = crate::session::split_session_display(&state.session).0.is_some();
    let mut hits: Vec<BarHit> = Vec::new();
    let max_left = (cols / 3).clamp(10, 34);
    let left_segs = build_session_pill(
        state,
        max_left,
        !is_dragging_any && hover.kind == Some(HitKind::Session),
    );
    let left_w = T::spans_width(&left_segs);

    let mut alerts_segs = build_alerts_pill(
        state,
        !is_dragging_any && hover.kind == Some(HitKind::Alerts),
        frame,
    );
    let mut alerts_w = T::spans_width(&alerts_segs);
    let show_alerts = !alerts_segs.is_empty() && cols >= 1 + left_w + 2 + alerts_w + 1 + 10;
    if !show_alerts {
        alerts_segs.clear();
        alerts_w = 0;
    }

    let notice_gap_budget = usize::from(show_alerts);
    let notice_max_w = cols
        .saturating_sub(1 + left_w + 2 + alerts_w + notice_gap_budget + 1 + 10)
        .min(28);
    let notice_segs = if notice_max_w >= 4 {
        build_notice_pill(&state.status_notice, notice_max_w)
    } else {
        Vec::new()
    };
    let notice_w = T::spans_width(&notice_segs);
    let right_gap = usize::from(notice_w > 0 && show_alerts);
    let right_w = notice_w + right_gap + alerts_w;
    let show_right = right_w > 0;

    let avail_start = if left_w > 0 { 1 + left_w + 2 } else { 1 };
    let avail_end = if show_right {
        cols.saturating_sub(1 + right_w + 2)
    } else {
        cols.saturating_sub(1)
    };
    let center_avail = avail_end.saturating_sub(avail_start);

    let plus_hovered = !is_dragging_any && hover.kind == Some(HitKind::NewTab);
    let plus_bg = if plus_hovered {
        T::blend(T::GREEN, 0.22)
    } else {
        T::TILE_BG
    };
    let plus_fg = if plus_hovered { T::GREEN } else { T::OV1 };
    let plus_segs = vec![
        T::pill_left(plus_bg),
        T::span_styled("+", Some(plus_fg), Some(plus_bg), plus_hovered),
        T::pill_right(plus_bg),
    ];
    let plus_w = 3usize;

    struct CenterItem {
        segs: Vec<Span<'static>>,
        width: usize,
        close_off: usize,
        kind: HitKind,
        tab_id: i64,
    }

    let mut center_items: Vec<CenterItem> = Vec::new();
    let tabs = &state.tabs;
    let closable = tabs.len() > 1;
    let gap_w = if center_avail >= tabs.len() * 10 + plus_w {
        2
    } else {
        1
    };
    let show_plus =
        center_avail >= plus_w + if tabs.is_empty() { 0 } else { gap_w } + (tabs.len() * 3);
    let tabs_avail = if show_plus {
        center_avail.saturating_sub(plus_w + if tabs.is_empty() { 0 } else { gap_w })
    } else {
        center_avail
    };

    if !tabs.is_empty() && tabs_avail >= tabs.len() {
        let tab_widths = allocate_tab_widths(tabs, tabs_avail, closable, gap_w, is_remote, frame);
        for (i, (tab, tw)) in tabs.iter().zip(tab_widths).enumerate() {
            let is_dragging = dragging_tab_id == Some(tab.tab_id);
            let close_hov = !is_dragging_any
                && hover.kind == Some(HitKind::Close)
                && hover.tab_id == tab.tab_id;
            let tab_hov = !is_dragging_any
                && (close_hov || (hover.kind == Some(HitKind::Tab) && hover.tab_id == tab.tab_id));
            let (t_segs, actual_w, close_off) = build_tab_pill(
                tab,
                i + 1,
                tw,
                closable,
                tab_hov,
                close_hov,
                is_dragging,
                is_remote,
                frame,
            );
            center_items.push(CenterItem {
                segs: t_segs,
                width: actual_w,
                close_off,
                kind: HitKind::Tab,
                tab_id: tab.tab_id,
            });
        }
    }

    if show_plus {
        center_items.push(CenterItem {
            segs: plus_segs,
            width: plus_w,
            close_off: 0,
            kind: HitKind::NewTab,
            tab_id: 0,
        });
    }

    let cluster_w: usize = center_items.iter().map(|i| i.width).sum::<usize>()
        + gap_w * center_items.len().saturating_sub(1);
    let center_start = if cluster_w > 0 {
        let ideal_start = cols.saturating_sub(cluster_w) / 2;
        ideal_start
            .min(avail_end.saturating_sub(cluster_w))
            .max(avail_start)
    } else {
        avail_start
    };

    let mut line_segs: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;

    let pad_to = |target: usize, col: &mut usize, line_segs: &mut Vec<Span<'static>>| {
        if target > *col {
            line_segs.push(Span::raw(" ".repeat(target - *col)));
            *col = target;
        }
    };

    if !left_segs.is_empty() {
        pad_to(1, &mut col, &mut line_segs);
        hits.push(BarHit {
            x0: col as u16,
            x1: (col + left_w) as u16,
            kind: HitKind::Session,
            tab_id: 0,
        });
        line_segs.extend(left_segs);
        col += left_w;
    }

    if !center_items.is_empty() {
        pad_to(center_start, &mut col, &mut line_segs);
        for (i, item) in center_items.into_iter().enumerate() {
            if i > 0 {
                line_segs.push(Span::raw(" ".repeat(gap_w)));
                col += gap_w;
            }
            let x0 = col;
            let x1 = col + item.width;
            if item.kind == HitKind::Tab && item.close_off > 0 && x0 + item.close_off < x1 {
                hits.push(BarHit {
                    x0: x0 as u16,
                    x1: (x0 + item.close_off) as u16,
                    kind: HitKind::Tab,
                    tab_id: item.tab_id,
                });
                hits.push(BarHit {
                    x0: (x0 + item.close_off) as u16,
                    x1: x1 as u16,
                    kind: HitKind::Close,
                    tab_id: item.tab_id,
                });
            } else {
                hits.push(BarHit {
                    x0: x0 as u16,
                    x1: x1 as u16,
                    kind: item.kind,
                    tab_id: item.tab_id,
                });
            }
            line_segs.extend(item.segs);
            col = x1;
        }
    }

    if show_right {
        let right_start = cols.saturating_sub(1 + right_w);
        if right_start > col {
            pad_to(right_start, &mut col, &mut line_segs);
            if !notice_segs.is_empty() {
                line_segs.extend(notice_segs);
                col += notice_w;
                if show_alerts {
                    line_segs.push(Span::raw(" "));
                    col += 1;
                }
            }
            if show_alerts {
                hits.push(BarHit {
                    x0: col as u16,
                    x1: (col + alerts_w) as u16,
                    kind: HitKind::Alerts,
                    tab_id: 0,
                });
                line_segs.extend(alerts_segs);
            }
        }
    }

    (line_segs, hits)
}

/// Render the 1-row dock bar into a Ratatui `Buffer` (used for 1-row fallback & buffer tests).
pub fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> Vec<BarHit> {
    if area.height == 0 {
        return Vec::new();
    }
    let (line_segs, hits) = layout_bar(area.width as usize, state, hover, dragging_tab_id, frame);
    T::render_spans(buf, area.x, area.y, area.width, line_segs, None, None);
    hits
}

/// Render the 2-row dock bar directly into `out` using Kitty's Text Sizing Protocol
/// (`OSC 66` `s=2:n=1:d=2:v=2`, effective `1.0x` scale vertically centered across 2 rows)
/// and seamless 2-row rounded pill endcaps (`VG_PILL2_TL/BL/TR/BR`).
pub fn render_bar_osc66(
    out: &mut String,
    cols: u16,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> Vec<BarHit> {
    let (line_segs, hits) = layout_bar(cols as usize, state, hover, dragging_tab_id, frame);
    encode_bar_spans_osc66(out, &line_segs, cols as usize);
    hits
}

fn write_sgr_style(out: &mut String, style: Style) {
    use std::fmt::Write as _;
    out.push_str("\x1b[0");
    if style.add_modifier.contains(Modifier::BOLD) {
        out.push_str(";1");
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        out.push_str(";4");
    }
    if let Some(Color::Rgb(r, g, b)) = style.fg {
        let _ = write!(out, ";38;2;{r};{g};{b}");
    }
    if let Some(Color::Rgb(r, g, b)) = style.bg {
        let _ = write!(out, ";48;2;{r};{g};{b}");
    }
    out.push('m');
    if let Some(Color::Rgb(r, g, b)) = style.underline_color {
        let _ = write!(out, "\x1b[58:2::{r}:{g}:{b}m");
    }
}

fn emit_osc66_text(out: &mut String, text: &str, cols_used: usize) {
    use std::fmt::Write as _;
    if text.is_empty() || cols_used == 0 {
        return;
    }
    let w = cols_used.div_ceil(2);
    if cols_used.is_multiple_of(2) {
        let _ = write!(out, "\x1b]66;s=2:w={w}:n=1:d=2:v=2;{text}\x1b\\");
    } else {
        let _ = write!(
            out,
            "\x1b]66;s=2:w={w}:c={cols_used}:n=1:d=2:v=2;{text}\x1b\\"
        );
    }
}

/// Encode logical 1-row styled spans as a 2-row Kitty `OSC 66` (`s=2:n=1:d=2:v=2`) frame.
/// Every 1-col character advances 1 col, every 2-col `fmt=vg`/PUA/wide glyph advances 2 cols,
/// and 1-col pill endcaps (`VG_BTN_L`/`VG_BTN_R`) emit seamless 2-row rounded endcaps
/// (`VG_PILL2_TL/BL`, `VG_PILL2_TR/BR`) matching the full 2-row pill background height.
pub fn encode_bar_spans_osc66(out: &mut String, spans: &[Span<'_>], cols: usize) {
    use std::fmt::Write as _;
    const MAX_ASCII_CHUNK: usize = 14; // s=2, max w=7 -> 14 grid cols

    out.clear();
    out.push_str("\x1b[0m\x1b[H\x1b[2J");
    if cols == 0 {
        return;
    }

    let mut col = 0usize;
    let mut cur_style = Style::default();
    let mut row1_caps: Vec<(usize, char, Style)> = Vec::new();
    let mut ascii_buf = String::with_capacity(MAX_ASCII_CHUNK);

    let ensure_style = |out: &mut String, cur: &mut Style, style: Style| {
        if style != *cur {
            write_sgr_style(out, style);
            *cur = style;
        }
    };

    let flush_ascii = |out: &mut String,
                       cur: &mut Style,
                       buf: &mut String,
                       style: Style,
                       col: &mut usize| {
        if buf.is_empty() {
            return;
        }
        let n = buf.len();
        let transparent_gap = style.bg.is_none()
            && !style.add_modifier.contains(Modifier::UNDERLINED)
            && buf.bytes().all(|b| b == b' ');
        if transparent_gap {
            if *col + n < cols {
                let _ = write!(out, "\x1b[{n}C");
            }
        } else {
            ensure_style(out, cur, style);
            emit_osc66_text(out, buf, n);
        }
        *col += n;
        buf.clear();
    };

    for span in spans {
        if col >= cols {
            break;
        }
        let style = span.style;
        let is_plain_bg =
            style.bg.is_none() && !style.add_modifier.contains(Modifier::UNDERLINED);
        let mut chars = span.content.chars().peekable();

        while let Some(ch) = chars.next() {
            if col + ascii_buf.len() >= cols {
                break;
            }
            if ch == T::VG_BTN_L || ch == T::VG_BTN_L_RAIL || ch == T::VG_BTN_R {
                flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
                if col >= cols {
                    break;
                }
                let (top_ch, bot_ch) = match ch {
                    T::VG_BTN_L_RAIL => (T::VG_PILL2_TL_RAIL, T::VG_PILL2_BL_RAIL),
                    T::VG_BTN_L => (T::VG_PILL2_TL, T::VG_PILL2_BL),
                    _ => (T::VG_PILL2_TR, T::VG_PILL2_BR),
                };
                ensure_style(out, &mut cur_style, style);
                out.push(top_ch);
                row1_caps.push((col, bot_ch, style));
                col += 1;
                continue;
            }
            if T::is_vg_wide_icon(ch) {
                flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
                if chars.peek() == Some(&' ') {
                    if col + 2 > cols {
                        break;
                    }
                    chars.next();
                    ensure_style(out, &mut cur_style, style);
                    let _ = write!(out, "\x1b]66;s=2:w=2:c=2:n=1:d=2:v=2;{ch}\x1b\\");
                    col += 2;
                } else {
                    if col >= cols {
                        break;
                    }
                    ensure_style(out, &mut cur_style, style);
                    let _ = write!(out, "\x1b]66;s=2:w=1:c=1:n=1:d=2:v=2;{ch}\x1b\\");
                    col += 1;
                }
                continue;
            }
            if T::is_pua(ch) {
                flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
                if chars.peek() == Some(&' ') {
                    if col + 2 > cols {
                        break;
                    }
                    chars.next();
                    ensure_style(out, &mut cur_style, style);
                    let _ = write!(out, "\x1b]66;s=2:w=1:n=1:d=2:v=2;{ch} \x1b\\");
                    col += 2;
                } else {
                    if col >= cols {
                        break;
                    }
                    ensure_style(out, &mut cur_style, style);
                    let _ = write!(out, "\x1b]66;s=2:w=1:c=1:n=1:d=2:v=2;{ch}\x1b\\");
                    col += 1;
                }
                continue;
            }
            if ch.is_control() {
                continue;
            }
            let has_combining = chars
                .peek()
                .is_some_and(|&next| !next.is_control() && T::char_width(next) == 0);
            if matches!(ch, ' '..='~') && !has_combining {
                if is_plain_bg && !ascii_buf.is_empty() {
                    let prev_sp = ascii_buf.as_bytes()[0] == b' ';
                    let cur_sp = ch == ' ';
                    if prev_sp != cur_sp {
                        flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
                    }
                }
                ascii_buf.push(ch);
                let limit = if is_plain_bg && ascii_buf.as_bytes()[0] == b' ' {
                    cols - col
                } else {
                    MAX_ASCII_CHUNK.min(cols - col)
                };
                if ascii_buf.len() >= limit {
                    flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
                }
                continue;
            }

            // Non-ASCII character (or ASCII with combining mark): emit isolated OSC 66 cell
            // so Kitty picks per-glyph box/fallback fonts without affecting neighboring ASCII.
            flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
            let cw = T::char_width(ch);
            if cw == 0 {
                continue;
            }
            if col + cw > cols {
                break;
            }
            let mut cluster = String::new();
            cluster.push(ch);
            while let Some(&next) = chars.peek() {
                if next.is_control() || T::char_width(next) != 0 {
                    break;
                }
                cluster.push(next);
                chars.next();
            }
            ensure_style(out, &mut cur_style, style);
            emit_osc66_text(out, &cluster, cw);
            col += cw;
        }
        flush_ascii(out, &mut cur_style, &mut ascii_buf, style, &mut col);
    }

    for (cap_col, bot_ch, style) in row1_caps {
        let _ = write!(out, "\x1b[2;{}H", cap_col + 1);
        ensure_style(out, &mut cur_style, style);
        out.push(bot_ch);
    }
    if cur_style != Style::default() {
        out.push_str("\x1b[0m");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bar_state() -> BarState {
        BarState {
            session: "vps:dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "nvim".into(),
                    active: true,
                    status: "working".into(),
                    status_text: "50%".into(),
                    zoomed: true,
                    needs_attention: false,
                    layout: "splits".into(),
                    window_ids: vec![1, 2, 3],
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

        // Unified Hub-card drag style: flush CYAN rail endcap + elevated cyan surface + CYAN digit & underline.
        let drag_bg = T::blend(T::CYAN, 0.30);
        assert_eq!(drag_buf[(tab1.x0, 0)].symbol(), T::VG_BTN_L_RAIL.to_string());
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
        assert!(line.contains(T::ICON_CHECK.trim()), "done check icon missing: {line:?}");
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
        // Active tab matches Hub selected card: flush CYAN rail endcap + blend(CYAN, 0.24) surface + CYAN digit.
        let active_bg = T::blend(T::CYAN, 0.24);
        assert_eq!(buf[(tab1.x0, 0)].symbol(), T::VG_BTN_L_RAIL.to_string());
        assert_eq!(buf[(tab1.x0, 0)].fg, active_bg);
        assert_eq!(buf[(tab1.x0 + 1, 0)].fg, T::CYAN);
        assert_eq!(buf[(tab1.x0 + 1, 0)].bg, active_bg);
        assert_eq!(buf[(tab1.x0 + 2, 0)].bg, active_bg);
        // Inactive tab matches Hub unselected card: clean endcap + unified TILE_BG + unboxed MAUVE digit.
        assert_eq!(buf[(tab2.x0, 0)].symbol(), T::VG_BTN_L.to_string());
        assert_eq!(buf[(tab2.x0, 0)].fg, T::TILE_BG);
        assert_eq!(buf[(tab2.x0 + 1, 0)].bg, T::TILE_BG);
        assert_eq!(buf[(tab2.x0 + 1, 0)].fg, T::blend(T::MAUVE, 0.72));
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
        assert_eq!(buf_empty[(alerts_empty.x0, 0)].symbol(), T::VG_BTN_L.to_string());
        assert_eq!(buf_empty[(alerts_empty.x0 + 1, 0)].bg, T::TILE_BG);
        assert_eq!(buf_empty[(alerts_empty.x1 - 1, 0)].symbol(), T::VG_BTN_R.to_string());
    }

    #[test]
    fn live_states_pulse_and_done_uses_static_check() {
        let mk = |status: &str, errors: usize, blocked: usize, working: usize, done: usize| {
            BarState {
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
                ],
                errors,
                blocked,
                working,
                done,
                hub_open: false,
                status_notice: String::new(),
            }
        };

        // Done and idle stay calm (0 FPS); inactive done tab shows ICON_CHECK (not bullet).
        let done_st = mk("done", 0, 0, 0, 1);
        assert!(!is_animated(&done_st));
        let area = Rect::new(0, 0, 100, 1);
        let mut buf_done = Buffer::empty(area);
        let hits_done = render_bar(&mut buf_done, area, &done_st, BarHover::default(), None, 0);
        let tab2 = hits_done
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        let tab2_txt: String = (tab2.x0..tab2.x1).map(|x| buf_done[(x, 0)].symbol()).collect();
        assert!(tab2_txt.contains(T::ICON_CHECK.trim()), "inactive done tab missing check: {tab2_txt:?}");
        assert!(!tab2_txt.contains('•'));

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
            assert_ne!(b0[(t2.x0 + 4, 0)].bg, b1[(t2.x0 + 4, 0)].bg, "{st} tab body should pulse");
            assert_ne!(b0[(al.x0, 0)].fg, b1[(al.x0, 0)].fg, "{st} alerts pill cap should pulse");
            assert_ne!(b0[(al.x0 + 1, 0)].bg, b1[(al.x0 + 1, 0)].bg, "{st} alerts pill should pulse");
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
                    status_text: "2 50%".into(),
                    layout: "splits".into(),
                    window_ids: vec![1, 2, 3],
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
                    window_ids: vec![4, 5],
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
                    zoomed: true,
                    layout: "stack".into(),
                    window_ids: vec![6, 7, 8, 9],
                    ..Default::default()
                },
                BarTab {
                    tab_id: 4,
                    title: "single".into(),
                    active: false,
                    layout: "splits".into(),
                    window_ids: vec![10],
                    ..Default::default()
                },
            ],
            errors: 1,
            blocked: 1,
            working: 1,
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

        // Tab 1: claude icon + orbital spinner + count "2", radial 50% donut, and 3l split map.
        let t1 = tab_text(1);
        assert!(t1.contains(crate::icons::ICON_PROG_CLAUDE.trim()), "t1 missing claude icon: {t1:?}");
        assert!(t1.contains(T::spinner_char(6)), "t1 missing orbital spinner: {t1:?}");
        assert!(t1.contains(" 2 "), "t1 lost count prefix: {t1:?}");
        assert!(!t1.contains("50%"), "t1 should replace 50% with donut: {t1:?}");
        assert!(t1.contains(T::donut_char(50)), "t1 missing 50% donut: {t1:?}");
        assert!(t1.contains(T::VG_SPLIT_3L), "t1 missing 3l split map: {t1:?}");

        // Tab 2: codex icon + blocked sonar beacon + 2h split map.
        let t2 = tab_text(2);
        assert!(t2.contains(crate::icons::ICON_PROG_CODEX.trim()), "t2 missing codex icon: {t2:?}");
        assert!(t2.contains(T::sonar_char("blocked", 6)), "t2 missing sonar: {t2:?}");
        assert!(t2.contains(T::VG_SPLIT_2H), "t2 missing 2h split map: {t2:?}");

        // Tab 3: error sonar beacon + zoom icon (zoom hides split map).
        let t3 = tab_text(3);
        assert!(t3.contains(T::sonar_char("error", 6)), "t3 missing error sonar: {t3:?}");
        assert!(t3.contains(T::ICON_ZOOM.trim()), "t3 missing zoom icon: {t3:?}");
        assert!(!t3.contains(T::VG_SPLIT_4G), "zoomed tab should not show split map: {t3:?}");

        // Tab 4: single pane has no split-map glyph.
        let t4 = tab_text(4);
        assert!(!t4.chars().any(|c| (T::VG_SPLIT_2H..=T::VG_SPLIT_MULTI).contains(&c)));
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
        assert!(t1.contains(crate::icons::ICON_PROG_CLAUDE.trim()), "t1: {t1:?}");
        assert!(t1.contains("Fix push"), "t1: {t1:?}");

        let t2 = tab_text(2);
        assert!(t2.contains(crate::icons::ICON_PROG_BTOP.trim()), "t2: {t2:?}");
        assert!(t2.contains("btop"), "t2: {t2:?}");
        assert!(!t2.contains("bash"), "t2 should replace stale bash title: {t2:?}");

        let t3 = tab_text(3);
        assert!(t3.contains(crate::icons::ICON_PROG_GIT.trim()), "t3: {t3:?}");
        assert!(t3.contains("gitui"), "t3: {t3:?}");

        let t4 = tab_text(4);
        assert!(t4.contains(crate::icons::ICON_PROG_CODEX.trim()), "t4: {t4:?}");
        assert!(t4.contains("ops"), "t4: {t4:?}");
        assert!(!t4.contains("Approve"), "pinned tab name must win: {t4:?}");

        let t5 = tab_text(5);
        assert!(t5.contains(crate::icons::ICON_PROG_FISH.trim()), "t5: {t5:?}");
        assert!(!t5.contains(crate::icons::ICON_PROG_GO.trim()), "t5 must not false-match Go: {t5:?}");
        assert!(t5.contains("/srv/go"), "idle shell should show cwd: {t5:?}");

        let t6 = tab_text(6);
        assert!(t6.contains(T::ICON_TERM.trim()), "t6 missing ICON_TERM fallback: {t6:?}");
        assert!(t6.contains("my-cli"), "t6: {t6:?}");

        let t7 = tab_text(7);
        assert!(t7.contains(crate::icons::ICON_PROG_BTOP.trim()), "t7: {t7:?}");
        assert!(t7.contains("btop"), "unmanaged running btop should show btop, not cwd: {t7:?}");

        let t8 = tab_text(8);
        assert!(t8.contains(crate::icons::ICON_PROG_FISH.trim()), "t8: {t8:?}");
        assert!(t8.contains("/srv/repo"), "unmanaged idle fish should show cwd: {t8:?}");
    }

    #[test]
    fn osc66_2row_preserves_exact_column_math_icons_endcaps_and_styles() {
        let mut st = sample_bar_state();
        st.status_notice = "↑ Sending file…".into();
        st.tabs[0].title = "中文title".into();
        let cols = 120u16;

        let mut buf = Buffer::empty(Rect::new(0, 0, cols, 1));
        let hits_buf = render_bar(&mut buf, Rect::new(0, 0, cols, 1), &st, BarHover::default(), Some(1), 6);

        let mut raw = String::new();
        let hits_osc = render_bar_osc66(&mut raw, cols, &st, BarHover::default(), Some(1), 6);

        // Hit regions and column math are 100% identical between 1-row and 2-row renderers.
        assert_eq!(hits_osc, hits_buf);
        assert!(raw.starts_with("\x1b[0m\x1b[H\x1b[2J"));

        // Walk the emitted wire stream and verify exact row-0 column accounting & row-1 endcap pairing.
        let mut row0_col = 0usize;
        let mut in_row1 = false;
        let mut row0_caps: Vec<(usize, char)> = Vec::new();
        let mut row1_caps: Vec<(usize, char)> = Vec::new();
        let mut cur_row1_col = 0usize;
        let mut osc66_seqs: Vec<(String, String)> = Vec::new();
        let mut saw_cyan_ul = false;

        let bytes = raw.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == 0x1b && i + 1 < bytes.len() {
                match bytes[i + 1] {
                    b']' => {
                        let start = i + 2;
                        let end = raw[start..].find("\x1b\\").expect("unterminated OSC") + start;
                        let body = &raw[start..end];
                        let rest = body.strip_prefix("66;").expect("expected OSC 66");
                        let (meta, text) = rest.split_once(';').expect("OSC 66 metadata;text");
                        osc66_seqs.push((meta.to_owned(), text.to_owned()));
                        assert!(!in_row1, "OSC 66 should only be emitted on row 0");
                        let mut w = 0usize;
                        let mut c = 0usize;
                        let mut s = 0usize;
                        let mut n = 0usize;
                        let mut d = 0usize;
                        let mut v = 0usize;
                        for kv in meta.split(':') {
                            let (k, val) = kv.split_once('=').unwrap();
                            let num: usize = val.parse().unwrap();
                            match k {
                                "s" => s = num,
                                "w" => w = num,
                                "c" => c = num,
                                "n" => n = num,
                                "d" => d = num,
                                "v" => v = num,
                                other => panic!("unexpected OSC 66 key {other}"),
                            }
                        }
                        assert_eq!((s, n, d, v), (2, 1, 2, 2), "must stay 1.0x centered: {meta}");
                        assert!((1..=7).contains(&w), "w out of 1..=7 range: {meta}");
                        let adv = if c > 0 { c } else { s * w };
                        assert!(adv <= s * w, "c exceeds s*w: {meta}");
                        row0_col += adv;
                        i = end + 2;
                        continue;
                    }
                    b'[' => {
                        let start = i + 2;
                        let rel_end = raw[start..]
                            .find(|ch: char| ch.is_ascii_alphabetic())
                            .expect("unterminated CSI");
                        let end = start + rel_end;
                        let cmd = bytes[end] as char;
                        let params = &raw[start..end];
                        match cmd {
                            'C' => {
                                let step: usize = params.parse().unwrap_or(1);
                                assert!(!in_row1);
                                row0_col += step;
                            }
                            'H' => {
                                if let Some((r, c)) = params.split_once(';') {
                                    let row_1: usize = r.parse().unwrap();
                                    let col_1: usize = c.parse().unwrap();
                                    assert_eq!(row_1, 2, "explicit CUP only used for row 1 endcaps");
                                    in_row1 = true;
                                    cur_row1_col = col_1 - 1;
                                }
                            }
                            'm' => {
                                if params == "58:2::148:226:213" {
                                    saw_cyan_ul = true;
                                }
                            }
                            'J' => {}
                            other => panic!("unexpected CSI {params}{other}"),
                        }
                        i = end + 1;
                        continue;
                    }
                    _ => panic!("unexpected ESC sequence at {i}"),
                }
            }
            let ch = raw[i..].chars().next().unwrap();
            if in_row1 {
                assert!(
                    ch == T::VG_PILL2_BL || ch == T::VG_PILL2_BL_RAIL || ch == T::VG_PILL2_BR,
                    "unexpected row-1 char: {ch:?}"
                );
                row1_caps.push((cur_row1_col, ch));
                cur_row1_col += 1;
            } else {
                assert!(
                    ch == T::VG_PILL2_TL || ch == T::VG_PILL2_TL_RAIL || ch == T::VG_PILL2_TR,
                    "unexpected raw row-0 char: {ch:?}"
                );
                row0_caps.push((row0_col, ch));
                row0_col += 1;
            }
            i += ch.len_utf8();
        }

        // Row 0 never exceeds cols, and every row-0 pill endcap has an exact matching row-1 bottom half.
        assert!(row0_col <= cols as usize, "row0_col {row0_col} exceeded {cols}");
        assert!(!row0_caps.is_empty());
        assert_eq!(row0_caps.len(), row1_caps.len());
        assert!(
            row0_caps.iter().any(|&(_, c)| c == T::VG_PILL2_TL_RAIL),
            "expected focused tab to emit VG_PILL2_TL_RAIL"
        );
        assert!(
            row0_caps.iter().any(|&(_, c)| c == T::VG_PILL2_TL),
            "expected non-focused pills to emit VG_PILL2_TL"
        );
        for (&(c0, top), &(c1, bot)) in row0_caps.iter().zip(&row1_caps) {
            assert_eq!(c0, c1, "endcap column mismatch");
            let want_bot = match top {
                T::VG_PILL2_TL_RAIL => T::VG_PILL2_BL_RAIL,
                T::VG_PILL2_TL => T::VG_PILL2_BL,
                _ => T::VG_PILL2_BR,
            };
            assert_eq!(bot, want_bot);
        }

        // Verify key OSC 66 emission invariants:
        // - Dragged tab emits CYAN underline color (SGR 58:2::148:226:213)
        assert!(saw_cyan_ul, "expected CYAN underline color for dragged tab");
        // - 2-cell VG icons use `w=2:c=2` (full 2-col width at 1.0x scale)
        assert!(
            osc66_seqs
                .iter()
                .any(|(m, t)| m == "s=2:w=2:c=2:n=1:d=2:v=2" && t == T::ICON_REMOTE.trim()),
            "expected w=2:c=2 for 2-cell VG icon: {osc66_seqs:?}"
        );
        // - Odd 1-col ASCII ("+") uses `w=1:c=1`
        assert!(
            osc66_seqs
                .iter()
                .any(|(m, t)| m == "s=2:w=1:c=1:n=1:d=2:v=2" && t == "+"),
            "expected w=1:c=1 for '+' button: {osc66_seqs:?}"
        );
        // - Non-ASCII symbols ("↑", "…") are isolated so they never drag ASCII into fallback fonts
        assert!(
            osc66_seqs
                .iter()
                .any(|(m, t)| m == "s=2:w=1:c=1:n=1:d=2:v=2" && t == "↑"),
            "expected isolated w=1:c=1 for '↑': {osc66_seqs:?}"
        );
        assert!(
            osc66_seqs.iter().any(|(_, t)| t.contains("Sending file")),
            "expected contiguous ASCII run for 'Sending file': {osc66_seqs:?}"
        );
        // - CJK wide char ("中") uses `w=1` (2 cols)
        assert!(
            osc66_seqs
                .iter()
                .any(|(m, t)| m == "s=2:w=1:n=1:d=2:v=2" && t == "中"),
            "expected w=1 for 2-col CJK char: {osc66_seqs:?}"
        );

        // Long ASCII run (>14 cols) splits cleanly into <=14-col chunks (max w=7).
        let mut long_raw = String::new();
        let long_span = vec![T::span_styled(
            "abcdefghijklmnop",
            Some(T::TEXT),
            Some(T::TILE_BG),
            false,
        )];
        encode_bar_spans_osc66(&mut long_raw, &long_span, 20);
        assert!(long_raw.contains("\x1b]66;s=2:w=7:n=1:d=2:v=2;abcdefghijklmn\x1b\\"));
        assert!(long_raw.contains("\x1b]66;s=2:w=1:n=1:d=2:v=2;op\x1b\\"));
    }
}
