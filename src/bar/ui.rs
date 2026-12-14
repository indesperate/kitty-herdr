use crate::protocol::{BarState, BarTab};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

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
        // `done` signals via zero-width green top cap + green shortcut digit (never inserts `✓ ` so tabs never slide).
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
                T::ICON_INBOX,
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
            format!("{}{}", T::ICON_INBOX, T::icon_gap(T::ICON_INBOX)),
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
    max_title_w: usize,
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
        let short = T::short_cwd(&raw_cwd, max_title_w, is_remote);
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

    (prog_icon, T::truncate(&title, max_title_w))
}

#[allow(clippy::too_many_arguments)]
fn build_tab_pill(
    tab: &BarTab,
    index: usize,
    budget: usize,
    max_title_w: usize,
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
    let done_accent = !focused_rail && tab.status == "done";
    let has_status_tint = T::status_accent(&tab.status).is_some();
    let body_bg = if dragging || (tab.active && tab_hovered && !has_status_tint) {
        T::blend(T::CYAN, 0.22)
    } else if tab.active && !has_status_tint {
        T::blend(T::CYAN, 0.14)
    } else {
        T::surface_bg(&tab.status, frame, tab.active, true, tab_hovered)
    };
    let digit_fg = if focused_rail {
        T::CYAN
    } else if done_accent {
        T::GREEN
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
    } else if done_accent {
        T::pill_left_done(body_bg)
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

    let (prog_icon, title) = resolve_tab_icon_and_title(tab, index, is_remote, max_title_w);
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

#[allow(clippy::too_many_arguments)]
fn allocate_tab_widths(
    tabs: &[BarTab],
    avail: usize,
    max_title_w: usize,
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
                max_title_w,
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
        // Target <= 1/6 of screen width for standard tabs (9 cols chrome + title, <= 28 cols on
        // ultrawide) so long titles chop cleanly without stripping icons/status/split badges.
        let max_title_w = (cols / 6).saturating_sub(9).clamp(6, 19);
        let tab_widths =
            allocate_tab_widths(tabs, tabs_avail, max_title_w, closable, gap_w, is_remote, frame);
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
                max_title_w,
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

/// Render the Top Bar into a Ratatui `Buffer`.
///
/// - In the default 2-row dock (`area.height >= 2`, `padding-v=0`): Row 0 paints attached rounded
///   top caps (`VG_TAB_TL`/`TOP`/`TR`, or `VG_TAB_TL_CYAN`/`TOP_CYAN`/`TR_CYAN` for the focused
///   or dragged tab) occupying the bottom 40% of Row 0 (leaving 60% open breathing room above);
///   Row 1 paints full `1.0x` native text & `2x1` icons with flat shoulder cells and a 1px bottom
///   hairline divider (`VG_TAB_RULE`) across open gaps.
/// - In a 1-row fallback (`area.height == 1`): paints compact 1-row rounded pills (`VG_BTN_L`/`VG_BTN_L_RAIL`/`VG_BTN_R`).
pub fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> Vec<BarHit> {
    if area.height == 0 || area.width == 0 {
        return Vec::new();
    }
    let cols = area.width as usize;
    let (line_segs, hits) = layout_bar(cols, state, hover, dragging_tab_id, frame);
    if area.height == 1 {
        T::render_spans(buf, area.x, area.y, area.width, line_segs, None);
        return hits;
    }
    T::render_attached_tab_bar(buf, area.x, area.y, area.width, line_segs, true);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;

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

        // Unified drag style: flush CYAN rail endcap + elevated 22% CYAN glass surface + CYAN digit & underline.
        let drag_bg = T::blend(T::CYAN, 0.22);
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
        assert_eq!(buf_empty[(alerts_empty.x0, 0)].symbol(), T::VG_BTN_L.to_string());
        assert_eq!(buf_empty[(alerts_empty.x0 + 1, 0)].bg, T::TILE_BG);
        assert_eq!(buf_empty[(alerts_empty.x1 - 1, 0)].symbol(), T::VG_BTN_R.to_string());
    }

    #[test]
    fn live_states_pulse_and_done_uses_zero_width_green_accent() {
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
            }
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
        assert_eq!(hits_done, hits_idle, "done indicator must never shift tab widths or hitboxes");
        let tab2 = hits_done
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        let tab2_txt: String = (tab2.x0..tab2.x1).map(|x| buf_done[(x, 0)].symbol()).collect();
        assert_eq!(buf_done[(tab2.x0, 0)].symbol(), T::VG_BTN_L_DONE.to_string());
        assert_eq!(buf_done[(tab2.x0 + 1, 0)].fg, T::GREEN);
        assert!(buf_done[(tab2.x0 + 1, 0)].modifier.contains(Modifier::BOLD));
        assert!(!tab2_txt.contains(T::ICON_CHECK.trim()), "done tab must not insert inline check: {tab2_txt:?}");
        assert!(!tab2_txt.contains('•'));

        // 2-row attached tabs: VG_TAB_TL_GREEN / TOP_GREEN / TR_GREEN on Row 0, green digit on Row 1, 0px slide.
        let area2 = Rect::new(0, 0, 100, 2);
        let mut buf_done2 = Buffer::empty(area2);
        let hits_done2 = render_bar(&mut buf_done2, area2, &done_st, BarHover::default(), None, 0);
        let mut buf_idle2 = Buffer::empty(area2);
        let hits_idle2 = render_bar(&mut buf_idle2, area2, &idle_st, BarHover::default(), None, 0);
        assert_eq!(hits_done2, hits_idle2, "2-row done indicator must never slide neighboring tabs");
        let close2 = hits_done2
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 2)
            .unwrap();
        assert_eq!(buf_done2[(tab2.x0, 0)].symbol(), T::VG_TAB_TL_GREEN.to_string());
        assert_eq!(buf_done2[(tab2.x0, 0)].fg, T::TILE_BG);
        assert_eq!(buf_done2[(tab2.x0 + 1, 0)].symbol(), T::VG_TAB_TOP_GREEN.to_string());
        assert_eq!(buf_done2[(tab2.x0 + 1, 0)].fg, T::TILE_BG);
        assert_eq!(buf_done2[(close2.x1 - 1, 0)].symbol(), T::VG_TAB_TR_GREEN.to_string());
        assert_eq!(buf_done2[(close2.x1 - 1, 0)].fg, T::TILE_BG);
        assert_eq!(buf_done2[(tab2.x0 + 1, 1)].fg, T::GREEN);
        assert_eq!(buf_done2[(tab2.x0 + 1, 1)].bg, T::TILE_BG);
        let tab2_row1: String = (tab2.x0..tab2.x1).map(|x| buf_done2[(x, 1)].symbol()).collect();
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
        assert_eq!(buf2[(tab1.x0 + 1, 0)].symbol(), T::VG_TAB_TOP_CYAN.to_string());
        assert_eq!(buf2[(tab1.x0 + 1, 0)].fg, drag_bg);
        assert_eq!(buf2[(close1.x1 - 1, 0)].symbol(), T::VG_TAB_TR_CYAN.to_string());
        assert_eq!(buf2[(close1.x1 - 1, 0)].fg, drag_bg);
        assert_eq!(buf2[(tab1.x0, 1)].symbol(), " ");
        assert_eq!(buf2[(tab1.x0, 1)].bg, drag_bg);
        assert_eq!(buf2[(tab1.x0 + 1, 1)].fg, T::CYAN);
        assert!(buf2[(tab1.x0 + 1, 1)].modifier.contains(Modifier::UNDERLINED));
        let row1_str: String = (0..cols).map(|x| buf2[(x, 1)].symbol()).collect();
        assert!(row1_str.contains("中 文 title"), "CJK title missing on Row 1: {row1_str:?}");
        assert!(row1_str.contains("↑ Sending file…"), "notice missing on Row 1: {row1_str:?}");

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
        assert_eq!(buf_hov[(plus.x0 + 1, 0)].symbol(), T::VG_TAB_TOP.to_string());
        assert_eq!(buf_hov[(plus.x0 + 2, 0)].symbol(), T::VG_TAB_TR.to_string());
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].symbol(), "+");
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].fg, T::GREEN);
        assert_eq!(buf_hov[(plus.x0 + 1, 1)].bg, plus_bg);
    }

    #[test]
    fn long_tab_titles_cap_each_tab_to_at_most_one_sixth_of_screen() {
        let long_ascii = "Investigating tab width budgeting across ultrawide displays and very long Claude Code OSC titles";
        let long_cjk = "超长中文标签标题测试用于验证单个标签永远不会超过终端屏幕宽度的六分之一并且优雅截断";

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
        let hits_cwd = render_bar(&mut buf_cwd, area_cwd, &cwd_state, BarHover::default(), None, 0);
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
