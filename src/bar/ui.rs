use crate::protocol::{BarState, BarTab, split_session_display};
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
    text::Span,
};
use std::path::Path;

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

#[derive(Debug, Clone, Copy)]
enum TabUnderline {
    None,
    Solid(Color),
    Curly(Color),
    Progress {
        pct: u8,
        active: bool,
        frame: usize,
    },
    Shimmer {
        frame: usize,
    },
}

const CLOSE_GLYPH_SLOT: &str = "\u{00d7} ";
const CLOSE_BLANK_SLOT: &str = "  ";
const SHELL_NAMES: &[&str] = &["fish", "bash", "zsh", "sh", "dash", "ash"];
const EDITOR_NAMES: &[&str] = &["nvim", "vim", "vi"];

pub fn is_animated(state: &BarState) -> bool {
    state.working > 0
        || state.blocked > 0
        || state
            .tabs
            .iter()
            .any(|t| matches!(t.status.as_str(), "working" | "blocked"))
}

/// Extract numeric progress (`0..=100`) from `tab.progress` or legacy `"NN%"` tokens in
/// `tab.status_text`, returning `(progress, remaining_non_percent_status_text)`.
fn extract_progress_and_text(tab: &BarTab) -> (Option<u8>, String) {
    let mut pct = tab.progress.map(|p| p.min(100));
    let mut kept_tokens: Vec<&str> = Vec::new();
    for tok in tab.status_text.split_whitespace() {
        if let Some(num_str) = tok.strip_suffix('%')
            && let Ok(parsed) = num_str.parse::<u16>()
        {
            if pct.is_none() {
                pct = Some(parsed.min(100) as u8);
            }
            continue;
        }
        kept_tokens.push(tok);
    }
    (pct, kept_tokens.join(" "))
}

fn strip_user_host_prefix(raw: &str) -> &str {
    if let Some((lhs, rhs)) = raw.split_once(':')
        && lhs.contains('@')
        && !lhs.contains('/')
        && !lhs.contains(' ')
    {
        let trimmed = rhs.trim();
        if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with('/') {
            return trimmed;
        }
    }
    raw
}

/// Distill noisy raw terminal window titles (`user@host: ~/a/b/c`, `claude --resume x`,
/// `nvim src/bar/ui.rs`, or bare shell names when `cwd` is known) into compact labels.
pub fn distill_tab_title(tab: &BarTab, index: usize, is_remote: bool) -> String {
    let collapsed: String = tab.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        if !tab.cwd.is_empty() {
            return T::short_cwd(&tab.cwd, 20, is_remote);
        }
        let app_clean: String = tab.app.split_whitespace().collect::<Vec<_>>().join(" ");
        if !app_clean.is_empty() {
            return app_clean;
        }
        return format!("tab {index}");
    }

    let stripped = strip_user_host_prefix(&collapsed);
    if stripped == "~" || stripped.starts_with("~/") || stripped.starts_with('/') {
        return T::short_cwd(stripped, 22, is_remote);
    }

    let lower_bare = stripped.trim_start_matches('-').to_lowercase();
    if SHELL_NAMES.contains(&lower_bare.as_str()) && !tab.cwd.is_empty() {
        return T::short_cwd(&tab.cwd, 20, is_remote);
    }

    if let Some((first, rest)) = stripped.split_once(' ') {
        let rest = rest.trim();
        let prog_base = Path::new(first)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(first)
            .trim_start_matches('-');
        let prog_lower = prog_base.to_lowercase();

        if T::notable_program_icon(prog_base).is_some() {
            if rest.starts_with('-') {
                return prog_base.to_owned();
            }
            if EDITOR_NAMES.contains(&prog_lower.as_str())
                && let Some(arg) = rest.split_whitespace().find(|t| !t.starts_with('-'))
            {
                if let Some(fname) = Path::new(arg).file_name().and_then(|s| s.to_str())
                    && !fname.is_empty()
                {
                    return fname.to_owned();
                }
                if arg.starts_with('~') || arg.starts_with('/') {
                    return T::short_cwd(arg, 18, is_remote);
                }
            }
        }
    }

    stripped.to_owned()
}

fn tab_status_span(
    tab: &BarTab,
    extra_text: &str,
    frame: usize,
    bg: Option<Color>,
    bold: bool,
) -> Option<Span<'static>> {
    match tab.status.as_str() {
        "working" => {
            let ch = T::SPINNER_FRAMES[frame % T::SPINNER_FRAMES.len()];
            let txt = if extra_text.is_empty() {
                ch.to_owned()
            } else {
                format!("{ch} {extra_text}")
            };
            Some(T::span_styled(txt, Some(T::CYAN), bg, bold))
        }
        "blocked" => {
            let col = T::cosine_yellow(frame);
            let txt = if extra_text.is_empty() {
                T::ICON_WARN.to_owned()
            } else {
                format!("{}{}{extra_text}", T::ICON_WARN, T::icon_gap(T::ICON_WARN))
            };
            Some(T::span_styled(txt, Some(col), bg, bold))
        }
        "error" => {
            let txt = if extra_text.is_empty() {
                T::ICON_ERR.to_owned()
            } else {
                format!("{}{}{extra_text}", T::ICON_ERR, T::icon_gap(T::ICON_ERR))
            };
            Some(T::span_styled(txt, Some(T::RED), bg, bold))
        }
        // Glass Zen: active "done" tabs stay quiet; inactive "done" collapses into the unread dot.
        _ => None,
    }
}

fn build_notice_pill(notice: &str, max_w: usize) -> Vec<Span<'static>> {
    let cleaned: String = notice.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || max_w < 4 {
        return Vec::new();
    }
    let text = T::truncate(&cleaned, max_w.saturating_sub(2).max(1));
    if text.is_empty() {
        return Vec::new();
    }
    vec![T::span_styled(
        format!(" {text} "),
        Some(T::BLUE),
        Some(T::blend(T::BLUE, 0.20)),
        true,
    )]
}

/// Glass Zen session anchor: omits static `●` and redundant `local` host chip, floating on
/// transparent `Color::Reset` glass locally and tinting softly in Mauve only when remote.
fn build_session_pill(state: &BarState, max_w: usize, hovered: bool) -> Vec<Span<'static>> {
    if max_w < 5 {
        return Vec::new();
    }
    let ul = state.hub_open.then_some(T::CYAN);
    let hub_prefix = format!(" {}{}", T::ICON_HUB, T::icon_gap(T::ICON_HUB));
    let prefix_w = T::display_width(&hub_prefix);

    if state.session.is_empty() {
        let bg = if hovered {
            Some(T::blend(T::CYAN, 0.26))
        } else if state.hub_open {
            Some(T::blend(T::CYAN, 0.16))
        } else {
            None
        };
        let icon_fg = if hovered || state.hub_open {
            T::CYAN
        } else {
            T::SUB0
        };
        return vec![
            T::span_full(hub_prefix, Some(icon_fg), bg, true, ul),
            T::span_full("hub ", Some(T::TEXT), bg, true, ul),
        ];
    }

    let (machine, short_raw) = split_session_display(&state.session);
    let bg = if hovered {
        Some(T::blend(T::CYAN, 0.26))
    } else if state.hub_open {
        Some(T::blend(T::CYAN, 0.18))
    } else if machine.is_some() {
        Some(T::blend(T::MAUVE, 0.14))
    } else {
        None
    };
    let icon_fg = if hovered || state.hub_open {
        T::CYAN
    } else if machine.is_some() {
        T::MAUVE
    } else {
        T::CYAN
    };

    if let Some(host_raw) = machine {
        // Remote session: ` ☰  short·host ` (only show `·host` when space permits).
        let show_host = max_w >= prefix_w + 6;
        if show_host {
            let mut short = short_raw.to_owned();
            let mut host = host_raw.to_owned();
            let avail_names = max_w.saturating_sub(prefix_w + 2); // minus `·` and trailing ` `
            if T::display_width(&short) + T::display_width(&host) > avail_names {
                let host_budget = T::display_width(&host)
                    .min((avail_names / 2).max(2))
                    .min(avail_names.saturating_sub(2));
                host = T::truncate(&host, host_budget.max(1));
                let short_budget = avail_names.saturating_sub(T::display_width(&host)).max(1);
                short = T::truncate(&short, short_budget);
            }
            return vec![
                T::span_full(hub_prefix, Some(icon_fg), bg, true, ul),
                T::span_full(short, Some(T::TEXT), bg, true, ul),
                T::span_full("·", Some(T::OV0), bg, false, ul),
                T::span_full(
                    format!("{host} "),
                    Some(if hovered { T::TEXT } else { T::MAUVE }),
                    bg,
                    hovered,
                    ul,
                ),
            ];
        }
    }

    let short_budget = max_w.saturating_sub(prefix_w + 1).max(1);
    let short = T::truncate(short_raw, short_budget);
    vec![
        T::span_full(hub_prefix, Some(icon_fg), bg, true, ul),
        T::span_full(format!("{short} "), Some(T::TEXT), bg, true, ul),
    ]
}

/// Glass Zen right inbox pill: completely silent (`0` cols) when `errors + blocked + working == 0`,
/// ignoring accumulated `done` history so peripheral vision only catches live actionable states.
fn build_alerts_pill(state: &BarState, hovered: bool, frame: usize) -> Vec<Span<'static>> {
    let live = state.errors + state.blocked + state.working;
    if live == 0 {
        return Vec::new();
    }

    let accent = if state.errors > 0 {
        T::RED
    } else if state.blocked > 0 {
        T::cosine_yellow(frame)
    } else {
        T::CYAN
    };
    let bg = Some(if hovered {
        T::blend(T::CYAN, 0.22)
    } else {
        T::blend(accent, 0.15)
    });
    let num_fg = if hovered { T::TEXT } else { T::SUB1 };

    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    if state.errors > 0 {
        items.push(vec![
            T::span_styled(T::ICON_ERR, Some(T::RED), bg, true),
            T::span_styled(
                format!("{}{}", T::icon_gap(T::ICON_ERR), state.errors),
                Some(num_fg),
                bg,
                hovered,
            ),
        ]);
    }
    if state.blocked > 0 {
        items.push(vec![
            T::span_styled(T::ICON_WARN, Some(T::cosine_yellow(frame)), bg, true),
            T::span_styled(
                format!("{}{}", T::icon_gap(T::ICON_WARN), state.blocked),
                Some(num_fg),
                bg,
                hovered,
            ),
        ]);
    }
    if state.working > 0 {
        items.push(vec![
            T::span_styled(T::spinner_glyph(frame), Some(T::CYAN), bg, false),
            T::span_styled(state.working.to_string(), Some(num_fg), bg, hovered),
        ]);
    }

    let mut segs = vec![T::span_styled(" ", None, bg, false)];
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            segs.push(T::span_styled("  ", None, bg, false));
        }
        segs.extend(item);
    }
    segs.push(T::span_styled(" ", None, bg, false));
    segs
}

#[allow(clippy::type_complexity)]
fn fit_tab_body(
    title: &str,
    status_span: Option<Span<'static>>,
    app_icon: Option<(&'static str, Color)>,
    suffixes: &[(&'static str, Color)],
    budget: usize,
) -> (
    Option<Span<'static>>,
    Option<(&'static str, Color)>,
    String,
    Vec<(&'static str, Color)>,
) {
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

    let mut kept_icon = None;
    if let Some((ic, col)) = app_icon {
        let need = T::display_width(ic) + T::display_width(T::icon_gap(ic));
        if remaining >= need + min_title.max(2) {
            kept_icon = Some((ic, col));
            remaining -= need;
        }
    }

    let mut kept_suffixes: Vec<(&'static str, Color)> = Vec::new();
    for &(icon, col) in suffixes {
        let need = T::display_width(icon)
            + usize::from(
                !title.is_empty()
                    || kept_status.is_some()
                    || kept_icon.is_some()
                    || !kept_suffixes.is_empty(),
            );
        if remaining >= need + min_title {
            kept_suffixes.push((icon, col));
            remaining -= need;
        }
    }

    (
        kept_status,
        kept_icon,
        T::truncate(title, remaining),
        kept_suffixes,
    )
}

struct BuiltTabPill {
    segs: Vec<Span<'static>>,
    total_w: usize,
    close_off: usize,
    underline_w: usize,
    underline: TabUnderline,
}

#[allow(clippy::too_many_arguments)]
fn build_tab_pill(
    tab: &BarTab,
    index: usize,
    budget: usize,
    closable: bool,
    is_remote: bool,
    tab_hovered: bool,
    close_hovered: bool,
    dragging: bool,
    frame: usize,
) -> BuiltTabPill {
    let idx_str = index.to_string();
    let cap_w = idx_str.len() + 2; // " 1 "
    let (progress, extra_status_text) = extract_progress_and_text(tab);

    let accent = match tab.status.as_str() {
        "error" => T::RED,
        "blocked" => T::cosine_yellow(frame),
        "working" => T::CYAN,
        _ => T::MAUVE,
    };

    let underline = if dragging {
        TabUnderline::Solid(T::CYAN)
    } else {
        match tab.status.as_str() {
            "error" => TabUnderline::Curly(T::RED),
            "blocked" => TabUnderline::Curly(T::cosine_yellow(frame)),
            "working" => match progress {
                Some(pct) => TabUnderline::Progress {
                    pct,
                    active: tab.active,
                    frame,
                },
                None if tab.active => TabUnderline::Shimmer { frame },
                None => TabUnderline::None,
            },
            _ if tab.active => TabUnderline::Solid(T::MAUVE),
            _ => TabUnderline::None,
        }
    };

    let (cap_bg, cap_fg, body_bg, title_fg, title_bold) = if dragging {
        (
            Some(T::CYAN),
            T::BASE,
            Some(T::blend(T::CYAN, 0.28)),
            T::TEXT,
            true,
        )
    } else if tab.active {
        let surface = Some(T::blend(accent, if tab_hovered { 0.22 } else { 0.16 }));
        (surface, accent, surface, T::TEXT, true)
    } else if tab_hovered {
        let surface = Some(T::blend(T::CYAN, 0.13));
        (surface, T::SUB1, surface, T::TEXT, false)
    } else {
        // True 0.8 Kitty glass (`Color::Reset`) on unhovered inactive tabs.
        let fg = match tab.status.as_str() {
            "error" => T::RED,
            "blocked" | "working" => T::SUB1,
            "done" => T::TEXT,
            _ if tab.needs_attention => T::TEXT,
            _ => T::SUB0,
        };
        (None, T::OV0, None, fg, false)
    };

    if budget < cap_w + 3 {
        if budget >= cap_w {
            return BuiltTabPill {
                segs: vec![T::span_styled(
                    format!(" {idx_str} "),
                    Some(cap_fg),
                    cap_bg,
                    tab.active || dragging,
                )],
                total_w: cap_w,
                close_off: 0,
                underline_w: cap_w,
                underline,
            };
        }
        let txt = T::truncate(&idx_str, budget.max(1));
        let w = T::display_width(&txt);
        return BuiltTabPill {
            segs: vec![T::span_styled(
                txt,
                Some(cap_fg),
                cap_bg,
                tab.active || dragging,
            )],
            total_w: w,
            close_off: 0,
            underline_w: w,
            underline,
        };
    }

    let title = distill_tab_title(tab, index, is_remote);
    let icon_probe = if !tab.app.is_empty() {
        T::notable_program_icon(&tab.app).or_else(|| T::notable_program_icon(&tab.title))
    } else {
        T::notable_program_icon(&tab.title)
    };
    let status_span = tab_status_span(tab, &extra_status_text, frame, body_bg, title_bold);

    // Collapse inactive `done` and `needs_attention` into a single 1-cell unread dot `•`.
    let mut suffixes: Vec<(&'static str, Color)> = Vec::new();
    if tab.zoomed {
        suffixes.push((T::ICON_ZOOM, if tab.active { T::MAUVE } else { T::OV1 }));
    }
    if !tab.active {
        if tab.status == "done" {
            suffixes.push(("•", T::GREEN));
        } else if tab.needs_attention {
            suffixes.push(("•", T::YELLOW));
        }
    }

    let has_close_slot = closable && budget >= cap_w + 5;
    let close_w = if has_close_slot { 2 } else { 0 };
    let body_budget = budget.saturating_sub(cap_w + 1 + close_w);
    let (kept_st, kept_ic, kept_title, kept_sufs) =
        fit_tab_body(&title, status_span, icon_probe, &suffixes, body_budget);

    // Unified surface: `" 1 "` already ends with a separating space, saving 1 cell per tab.
    let mut segs = vec![T::span_styled(
        format!(" {idx_str} "),
        Some(cap_fg),
        cap_bg,
        tab.active || dragging,
    )];
    let mut need_sep = false;
    if let Some(st) = kept_st {
        segs.push(st);
        need_sep = true;
    }
    if let Some((ic, ic_col)) = kept_ic {
        if need_sep {
            segs.push(T::span_styled(" ", Some(title_fg), body_bg, false));
        }
        let col = if tab.active || tab_hovered {
            ic_col
        } else {
            T::blend(ic_col, 0.78)
        };
        segs.push(T::span_styled(
            format!("{ic}{}", T::icon_gap(ic)),
            Some(col),
            body_bg,
            false,
        ));
        need_sep = false; // `ic` + `icon_gap` already includes a trailing space!
    }
    if !kept_title.is_empty() {
        if need_sep {
            segs.push(T::span_styled(" ", Some(title_fg), body_bg, false));
        }
        segs.push(T::span_styled(
            kept_title,
            Some(title_fg),
            body_bg,
            title_bold,
        ));
        need_sep = true;
    }
    for (icon, col) in kept_sufs {
        if need_sep {
            segs.push(T::span_styled(" ", Some(title_fg), body_bg, false));
        }
        segs.push(T::span_styled(icon, Some(col), body_bg, false));
        need_sep = true;
    }

    // Symmetric 1-cell right margin on the visible pill body.
    segs.push(T::span_styled(" ", Some(title_fg), body_bg, false));
    let pill_body_w = T::spans_width(&segs);

    let (close_off, underline_w) = if has_close_slot {
        if !dragging && close_hovered {
            segs.push(T::span_styled(
                CLOSE_GLYPH_SLOT,
                Some(T::RED),
                body_bg,
                true,
            ));
            (pill_body_w, pill_body_w + 2)
        } else if !dragging && tab_hovered {
            segs.push(T::span_styled(
                CLOSE_GLYPH_SLOT,
                Some(T::OV1),
                body_bg,
                false,
            ));
            (pill_body_w, pill_body_w + 2)
        } else {
            // Unhovered / dragging: transparent glass tail so the visible pill stays 100% symmetric!
            segs.push(T::span_styled(CLOSE_BLANK_SLOT, None, None, false));
            (pill_body_w, pill_body_w)
        }
    } else {
        (0, pill_body_w)
    };

    let total_w = T::spans_width(&segs);
    BuiltTabPill {
        segs,
        total_w,
        close_off,
        underline_w,
        underline,
    }
}

fn paint_tab_underline(
    buf: &mut Buffer,
    y: u16,
    x0: usize,
    width: usize,
    right_bound: u16,
    ul: TabUnderline,
) {
    if width == 0 || matches!(ul, TabUnderline::None) {
        return;
    }
    let filled = match ul {
        TabUnderline::Progress { pct, .. } => {
            if pct == 0 {
                0
            } else if pct >= 100 {
                width
            } else {
                ((pct as usize * width) / 100).max(1)
            }
        }
        _ => 0,
    };

    for i in 0..width {
        let cx = (x0 + i) as u16;
        if cx >= right_bound {
            break;
        }
        let cell = &mut buf[(cx, y)];
        match ul {
            TabUnderline::None => {}
            TabUnderline::Solid(col) => {
                cell.modifier.insert(Modifier::UNDERLINED);
                cell.underline_color = col;
            }
            TabUnderline::Curly(col) => {
                cell.modifier.insert(T::MOD_UNDERCURL);
                cell.underline_color = col;
            }
            TabUnderline::Shimmer { frame } => {
                cell.modifier.insert(Modifier::UNDERLINED);
                cell.underline_color = T::shimmer_cyan(frame, i, width);
            }
            TabUnderline::Progress { active, frame, .. } => {
                cell.modifier.insert(Modifier::UNDERLINED);
                cell.underline_color = if i < filled {
                    if active {
                        T::shimmer_cyan(frame, i, width)
                    } else {
                        T::blend(T::CYAN, 0.78)
                    }
                } else if active {
                    T::SURFACE1
                } else {
                    T::SURFACE0
                };
            }
        }
    }
}

fn allocate_tab_widths(
    tabs: &[BarTab],
    avail: usize,
    closable: bool,
    is_remote: bool,
    gap_w: usize,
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
                is_remote,
                false,
                false,
                false,
                frame,
            )
            .total_w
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

/// Render the 1-row Glass Zen dock bar into `buf` at `area`, returning interactive hit regions.
pub fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    dragging_tab_id: Option<i64>,
    frame: usize,
) -> Vec<BarHit> {
    let cols = area.width as usize;
    if cols <= 2 || area.height == 0 {
        T::render_spans(buf, area.x, area.y, area.width, Vec::new(), None, None);
        return Vec::new();
    }

    let is_dragging_any = dragging_tab_id.is_some();
    let is_remote = split_session_display(&state.session).0.is_some();
    let mut hits: Vec<BarHit> = Vec::new();
    let max_left = (cols / 3).clamp(8, 28);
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

    // Ghost `+` on glass (`bg: None` until hovered).
    let plus_hovered = !is_dragging_any && hover.kind == Some(HitKind::NewTab);
    let plus_bg = plus_hovered.then(|| T::blend(T::GREEN, 0.22));
    let plus_fg = if plus_hovered { T::GREEN } else { T::OV0 };
    let plus_segs = vec![T::span_styled(" + ", Some(plus_fg), plus_bg, plus_hovered)];
    let plus_w = 3usize;

    struct TabItem {
        segs: Vec<Span<'static>>,
        width: usize,
        close_off: usize,
        underline_w: usize,
        underline: TabUnderline,
        kind: HitKind,
        tab_id: i64,
    }

    let mut items: Vec<TabItem> = Vec::new();
    let tabs = &state.tabs;
    let closable = tabs.len() > 1;
    // Because closable tabs already carry a 2-cell transparent close tail when unhovered,
    // a 1-cell inter-tab gap provides clean breathing room without wasting columns.
    let gap_w = if !closable && center_avail >= tabs.len() * 12 + plus_w {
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
        let tab_widths = allocate_tab_widths(tabs, tabs_avail, closable, is_remote, gap_w, frame);
        for (i, (tab, tw)) in tabs.iter().zip(tab_widths).enumerate() {
            let is_dragging = dragging_tab_id == Some(tab.tab_id);
            let close_hov = !is_dragging_any
                && hover.kind == Some(HitKind::Close)
                && hover.tab_id == tab.tab_id;
            let tab_hov = !is_dragging_any
                && (close_hov || (hover.kind == Some(HitKind::Tab) && hover.tab_id == tab.tab_id));
            let built = build_tab_pill(
                tab,
                i + 1,
                tw,
                closable,
                is_remote,
                tab_hov,
                close_hov,
                is_dragging,
                frame,
            );
            items.push(TabItem {
                segs: built.segs,
                width: built.total_w,
                close_off: built.close_off,
                underline_w: built.underline_w,
                underline: built.underline,
                kind: HitKind::Tab,
                tab_id: tab.tab_id,
            });
        }
    }

    if show_plus {
        items.push(TabItem {
            segs: plus_segs,
            width: plus_w,
            close_off: 0,
            underline_w: 0,
            underline: TabUnderline::None,
            kind: HitKind::NewTab,
            tab_id: 0,
        });
    }

    let mut line_segs: Vec<Span<'static>> = Vec::new();
    let mut underlines: Vec<(usize, usize, TabUnderline)> = Vec::new();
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
            x0: (area.x as usize + col) as u16,
            x1: (area.x as usize + col + left_w) as u16,
            kind: HitKind::Session,
            tab_id: 0,
        });
        line_segs.extend(left_segs);
        col += left_w;
    }

    // Left-anchored tab strip: tab coordinates stay rock-steady when titles change length.
    if !items.is_empty() {
        pad_to(avail_start, &mut col, &mut line_segs);
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                line_segs.push(Span::raw(" ".repeat(gap_w)));
                col += gap_w;
            }
            let x0 = col;
            let x1 = col + item.width;
            let hx0 = (area.x as usize + x0) as u16;
            let hx1 = (area.x as usize + x1) as u16;
            if item.kind == HitKind::Tab && item.close_off > 0 && x0 + item.close_off < x1 {
                let hclose = (area.x as usize + x0 + item.close_off) as u16;
                hits.push(BarHit {
                    x0: hx0,
                    x1: hclose,
                    kind: HitKind::Tab,
                    tab_id: item.tab_id,
                });
                hits.push(BarHit {
                    x0: hclose,
                    x1: hx1,
                    kind: HitKind::Close,
                    tab_id: item.tab_id,
                });
            } else {
                hits.push(BarHit {
                    x0: hx0,
                    x1: hx1,
                    kind: item.kind,
                    tab_id: item.tab_id,
                });
            }
            if item.underline_w > 0 && !matches!(item.underline, TabUnderline::None) {
                underlines.push((area.x as usize + x0, item.underline_w, item.underline));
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
                    x0: (area.x as usize + col) as u16,
                    x1: (area.x as usize + col + alerts_w) as u16,
                    kind: HitKind::Alerts,
                    tab_id: 0,
                });
                line_segs.extend(alerts_segs);
            }
        }
    }

    T::render_spans(buf, area.x, area.y, area.width, line_segs, None, None);
    let right_bound = area.right();
    for (ux0, uw, ul) in underlines {
        paint_tab_underline(buf, area.y, ux0, uw, right_bound, ul);
    }
    hits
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
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "shell".into(),
                    active: false,
                    status: String::new(),
                    status_text: String::new(),
                    zoomed: false,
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
        assert_eq!(T::display_width(CLOSE_GLYPH_SLOT), 2);
        assert_eq!(T::display_width(CLOSE_BLANK_SLOT), 2);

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
    fn glass_zen_prunes_local_host_and_silences_idle_or_done_alerts() {
        let state = BarState {
            session: "herdr".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "user@box: ~/indesperate/kitty-herdr".into(),
                    active: true,
                    status: "done".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "claude --resume bar-redesign".into(),
                    active: false,
                    status: "done".into(),
                    needs_attention: true,
                    ..Default::default()
                },
            ],
            errors: 0,
            blocked: 0,
            working: 0,
            done: 7,
            hub_open: false,
            status_notice: String::new(),
        };
        let area = Rect::new(0, 0, 120, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
        let line = row_text(&buf, area);

        // No `local` badge, no static `●`, no `done` checkmark count or Alerts hit when live == 0.
        assert!(!line.contains("local"), "unexpected local badge: {line:?}");
        assert!(!line.contains('●'), "unexpected static dot: {line:?}");
        assert!(!hits.iter().any(|h| h.kind == HitKind::Alerts));

        // Title distillation strips `user@box:` and noisy `--resume` CLI flags.
        assert!(!line.contains("user@box"), "raw prompt leaked: {line:?}");
        assert!(
            line.contains("~/in/kitty-herdr"),
            "missing distilled path: {line:?}"
        );
        assert!(!line.contains("--resume"), "CLI flag leaked: {line:?}");
        assert!(line.contains("claude"), "missing claude label: {line:?}");

        // Inactive tab floats on true Color::Reset glass (`bg == Color::Reset`).
        let tab2 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        assert_eq!(buf[(tab2.x0 + 1, 0)].bg, Color::Reset);
    }

    #[test]
    fn renders_per_cell_progress_underline_and_curly_error_undercurl() {
        let state = BarState {
            session: "dev".into(),
            tabs: vec![
                BarTab {
                    tab_id: 1,
                    title: "cargo".into(),
                    active: true,
                    status: "working".into(),
                    progress: Some(50),
                    status_text: "50%".into(),
                    ..Default::default()
                },
                BarTab {
                    tab_id: 2,
                    title: "tests".into(),
                    active: false,
                    status: "error".into(),
                    ..Default::default()
                },
            ],
            working: 1,
            errors: 1,
            ..Default::default()
        };
        let area = Rect::new(0, 0, 100, 1);
        let mut buf = Buffer::empty(area);
        let hits = render_bar(&mut buf, area, &state, BarHover::default(), None, 0);
        let line = row_text(&buf, area);

        // Percentage text is encoded into the underline rather than wasting title columns.
        assert!(
            !line.contains("50%"),
            "percentage text should be omitted: {line:?}"
        );

        let tab1 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 1)
            .unwrap();
        let vis_w = (tab1.x1 - tab1.x0) as usize;
        let half = vis_w / 2;
        assert!(buf[(tab1.x0, 0)].modifier.contains(Modifier::UNDERLINED));
        assert_ne!(buf[(tab1.x0, 0)].underline_color, T::SURFACE1);
        assert_eq!(
            buf[(tab1.x0 + half as u16 + 1, 0)].underline_color,
            T::SURFACE1
        );

        // Unhovered close tail on active tab stays transparent glass with no underline overhang.
        let close1 = hits
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .unwrap();
        assert_eq!(buf[(close1.x0, 0)].bg, Color::Reset);
        assert!(
            !buf[(close1.x0, 0)].modifier.contains(Modifier::UNDERLINED),
            "unhovered close tail should not extend active underline"
        );

        // Error tab uses SGR 4:3m curly undercurl (`MOD_UNDERCURL`) in RED.
        let tab2 = hits
            .iter()
            .find(|h| h.kind == HitKind::Tab && h.tab_id == 2)
            .unwrap();
        assert!(buf[(tab2.x0 + 1, 0)].modifier.contains(T::MOD_UNDERCURL));
        assert_eq!(buf[(tab2.x0 + 1, 0)].underline_color, T::RED);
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

        // Cap uses inverted cyan accent + underline; body uses elevated cyan blend + underline.
        let cap_cell = &drag_buf[(tab1.x0, 0)];
        assert_eq!(cap_cell.bg, T::CYAN);
        assert_eq!(cap_cell.fg, T::BASE);
        assert!(cap_cell.modifier.contains(Modifier::UNDERLINED));

        let body_cell = &drag_buf[(tab1.x0 + 4, 0)];
        assert_eq!(body_cell.bg, T::blend(T::CYAN, 0.28));
        assert!(body_cell.modifier.contains(Modifier::UNDERLINED));

        // Close glyph is hidden while dragging even if hover still points at Close.
        let close_text: String = (close1.x0..close1.x1)
            .map(|x| drag_buf[(x, 0)].symbol())
            .collect();
        assert_eq!(close_text, "  ");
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
        assert_eq!(notice_cell.bg, T::blend(T::BLUE, 0.20));
        assert!(notice_cell.modifier.contains(Modifier::BOLD));
    }
}
