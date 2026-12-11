use crate::protocol::{BarState, BarTab, split_session_display};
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
    state.working > 0
        || state.blocked > 0
        || state
            .tabs
            .iter()
            .any(|t| matches!(t.status.as_str(), "working" | "blocked"))
}

fn tab_status_span(tab: &BarTab, frame: usize, bg: Color, bold: bool) -> Option<Span<'static>> {
    match tab.status.as_str() {
        "working" => {
            let ch = T::SPINNER_FRAMES[frame % T::SPINNER_FRAMES.len()];
            let txt = if tab.status_text.is_empty() {
                ch.to_owned()
            } else {
                format!("{ch} {}", tab.status_text)
            };
            Some(T::span_styled(txt, Some(T::CYAN), Some(bg), bold))
        }
        "blocked" => {
            let col = T::pulse_yellow(frame);
            let txt = if tab.status_text.is_empty() {
                T::ICON_WARN.to_owned()
            } else {
                format!(
                    "{}{}{}",
                    T::ICON_WARN,
                    T::icon_gap(T::ICON_WARN),
                    tab.status_text
                )
            };
            Some(T::span_styled(txt, Some(col), Some(bg), bold))
        }
        "error" => {
            let txt = if tab.status_text.is_empty() {
                T::ICON_ERR.to_owned()
            } else {
                format!(
                    "{}{}{}",
                    T::ICON_ERR,
                    T::icon_gap(T::ICON_ERR),
                    tab.status_text
                )
            };
            Some(T::span_styled(txt, Some(T::RED), Some(bg), bold))
        }
        "done" => {
            let txt = if tab.status_text.is_empty() {
                T::ICON_CHECK.to_owned()
            } else {
                format!(
                    "{}{}{}",
                    T::ICON_CHECK,
                    T::icon_gap(T::ICON_CHECK),
                    tab.status_text
                )
            };
            Some(T::span_styled(txt, Some(T::GREEN), Some(bg), bold))
        }
        _ => None,
    }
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
    if state.session.is_empty() {
        let cap_bg = T::blend(
            T::CYAN,
            if hovered {
                0.34
            } else if state.hub_open {
                0.26
            } else {
                0.18
            },
        );
        return vec![
            T::span_styled(
                format!(" {}{}", T::ICON_HUB, T::icon_gap(T::ICON_HUB)),
                Some(hub_fg),
                Some(cap_bg),
                true,
            ),
            T::span_styled("hub ", Some(T::TEXT), Some(cap_bg), true),
        ];
    }

    let (machine, short_raw) = split_session_display(&state.session);
    let is_remote = machine.is_some();
    let mut host = machine.unwrap_or("local").to_owned();
    let mut short = short_raw.to_owned();
    let (host_icon, host_col) = if is_remote {
        (T::ICON_REMOTE, T::MAUVE)
    } else {
        (T::ICON_LOCAL, T::CYAN)
    };

    let cap_bg = if hovered {
        T::blend(T::CYAN, 0.34)
    } else if state.hub_open {
        T::blend(T::CYAN, 0.26)
    } else {
        T::blend(T::GREEN, 0.22)
    };
    let body_bg = if hovered {
        T::blend(T::CYAN, 0.18)
    } else if is_remote {
        T::blend(T::MAUVE, 0.12)
    } else {
        T::blend(T::GREEN, 0.12)
    };

    let hub_prefix = format!(" {}{}", T::ICON_HUB, T::icon_gap(T::ICON_HUB));
    let prefix_w = T::display_width(&hub_prefix) + 2; // + "● "
    let host_prefix = format!(" {host_icon}{}", T::icon_gap(host_icon));
    let host_prefix_w = T::display_width(&host_prefix);

    let show_host = max_w >= prefix_w + 4 + host_prefix_w + 4;
    if show_host {
        let cap_need = prefix_w + T::display_width(&short) + 1;
        let host_need = host_prefix_w + T::display_width(&host) + 1;
        if cap_need + host_need > max_w {
            let host_budget = T::display_width(&host)
                .min(max_w.saturating_sub(prefix_w + host_prefix_w + 6))
                .max(3);
            host = T::truncate(&host, host_budget);
            let host_need = host_prefix_w + T::display_width(&host) + 1;
            let short_budget = max_w.saturating_sub(host_need + prefix_w + 1).max(2);
            short = T::truncate(&short, short_budget);
        }
    } else {
        let short_budget = max_w.saturating_sub(prefix_w + 1).max(2);
        short = T::truncate(&short, short_budget);
    }

    let mut segs = vec![
        T::span_styled(hub_prefix, Some(hub_fg), Some(cap_bg), true),
        T::span_styled("● ", Some(T::GREEN), Some(cap_bg), true),
        T::span_styled(format!("{short} "), Some(T::TEXT), Some(cap_bg), true),
    ];
    if show_host {
        segs.push(T::span_styled(
            host_prefix,
            Some(host_col),
            Some(body_bg),
            false,
        ));
        segs.push(T::span_styled(
            format!("{host} "),
            Some(if hovered { T::TEXT } else { T::SUB1 }),
            Some(body_bg),
            hovered,
        ));
    }
    segs
}

fn build_alerts_pill(state: &BarState, hovered: bool, frame: usize) -> Vec<Span<'static>> {
    let total = state.errors + state.blocked + state.working + state.done;
    if total == 0 {
        let bg = if hovered {
            T::blend(T::CYAN, 0.18)
        } else {
            T::TILE_BG
        };
        return vec![
            T::span_styled(
                format!(" {}{}", T::ICON_PROGRAMS, T::icon_gap(T::ICON_PROGRAMS)),
                Some(if hovered { T::CYAN } else { T::OV1 }),
                Some(bg),
                hovered,
            ),
            T::span_styled(
                format!("{} ", T::ICON_CHECK),
                Some(T::GREEN),
                Some(bg),
                false,
            ),
        ];
    }

    let accent = if state.errors > 0 {
        T::RED
    } else if state.blocked > 0 {
        T::YELLOW
    } else if state.working > 0 {
        T::CYAN
    } else {
        T::GREEN
    };
    let cap_bg = if hovered {
        T::blend(T::CYAN, 0.32)
    } else {
        T::blend(accent, 0.22)
    };
    let body_bg = if hovered {
        T::blend(T::CYAN, 0.18)
    } else {
        T::blend(accent, 0.11)
    };
    let num_fg = if hovered { T::TEXT } else { T::SUB1 };

    let mut items: Vec<Vec<Span<'static>>> = Vec::new();
    if state.errors > 0 {
        items.push(vec![
            T::span_styled(T::ICON_ERR, Some(T::RED), Some(body_bg), true),
            T::span_styled(
                format!("{}{}", T::icon_gap(T::ICON_ERR), state.errors),
                Some(num_fg),
                Some(body_bg),
                hovered,
            ),
        ]);
    }
    if state.blocked > 0 {
        items.push(vec![
            T::span_styled(
                T::ICON_WARN,
                Some(T::pulse_yellow(frame)),
                Some(body_bg),
                true,
            ),
            T::span_styled(
                format!("{}{}", T::icon_gap(T::ICON_WARN), state.blocked),
                Some(num_fg),
                Some(body_bg),
                hovered,
            ),
        ]);
    }
    if state.working > 0 {
        items.push(vec![
            T::span_styled(T::spinner_glyph(frame), Some(T::CYAN), Some(body_bg), false),
            T::span_styled(
                state.working.to_string(),
                Some(num_fg),
                Some(body_bg),
                hovered,
            ),
        ]);
    }
    if state.done > 0 {
        items.push(vec![
            T::span_styled(T::ICON_CHECK, Some(T::GREEN), Some(body_bg), false),
            T::span_styled(
                format!("{}{}", T::icon_gap(T::ICON_CHECK), state.done),
                Some(num_fg),
                Some(body_bg),
                hovered,
            ),
        ]);
    }

    let mut segs = vec![
        T::span_styled(
            format!(" {}{}", T::ICON_PROGRAMS, T::icon_gap(T::ICON_PROGRAMS)),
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
    segs.push(T::span_styled(" ", None, Some(body_bg), false));
    segs
}

fn fit_tab_body(
    title: &str,
    status_span: Option<Span<'static>>,
    suffixes: &[(&'static str, Color)],
    budget: usize,
) -> (Option<Span<'static>>, String, Vec<(&'static str, Color)>) {
    let min_title = usize::from(!title.is_empty());
    let mut remaining = budget;
    let mut kept_suffixes: Vec<(&'static str, Color)> = Vec::new();

    for &(icon, col) in suffixes {
        let need = T::display_width(icon)
            + usize::from(!title.is_empty() || status_span.is_some() || !kept_suffixes.is_empty());
        if remaining >= need + min_title {
            kept_suffixes.push((icon, col));
            remaining -= need;
        }
    }

    let mut kept_status = None;
    if let Some(st) = status_span {
        let need = T::display_width(st.content.as_ref()) + usize::from(!title.is_empty());
        if remaining >= need + min_title {
            kept_status = Some(st);
            remaining -= need;
        }
    }

    (kept_status, T::truncate(title, remaining), kept_suffixes)
}

const CLOSE_SLOT: &str = " \u{00d7} ";
const CLOSE_SLOT_BLANK: &str = "   ";

fn build_tab_pill(
    tab: &BarTab,
    index: usize,
    budget: usize,
    closable: bool,
    tab_hovered: bool,
    close_hovered: bool,
    frame: usize,
) -> (Vec<Span<'static>>, usize, usize) {
    let idx_str = index.to_string();
    let cap_w = idx_str.len() + 2;

    let (cap_bg, cap_fg, body_bg, title_fg, title_bold) = if tab.active {
        let accent = match tab.status.as_str() {
            "blocked" => T::YELLOW,
            "error" => T::RED,
            _ => T::MAUVE,
        };
        (
            T::blend(accent, if tab_hovered { 0.44 } else { 0.34 }),
            accent,
            T::blend(accent, if tab_hovered { 0.20 } else { 0.14 }),
            T::TEXT,
            true,
        )
    } else if tab_hovered {
        (
            T::blend(T::PEACH, 0.28),
            T::PEACH,
            T::blend(T::CYAN, 0.13),
            T::TEXT,
            false,
        )
    } else {
        (
            T::blend(T::PEACH, 0.08),
            T::blend(T::PEACH, 0.50),
            T::TILE_BG,
            T::SUB0,
            false,
        )
    };

    if budget < cap_w + 3 {
        if budget >= cap_w {
            return (
                vec![T::span_styled(
                    format!(" {idx_str} "),
                    Some(cap_fg),
                    Some(cap_bg),
                    true,
                )],
                cap_w,
                0,
            );
        }
        let txt = T::truncate(&idx_str, budget.max(1));
        let w = T::display_width(&txt);
        return (
            vec![T::span_styled(txt, Some(cap_fg), Some(cap_bg), true)],
            w,
            0,
        );
    }

    let cleaned: String = tab.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = if cleaned.is_empty() {
        format!("tab {index}")
    } else {
        cleaned
    };
    let status_span = tab_status_span(tab, frame, body_bg, title_bold);
    let mut suffixes: Vec<(&'static str, Color)> = Vec::new();
    if tab.zoomed {
        suffixes.push((T::ICON_ZOOM, if tab.active { T::MAUVE } else { T::OV1 }));
    }
    if tab.needs_attention && !tab.active {
        suffixes.push((T::ICON_BELL, T::YELLOW));
    }

    let has_close_slot = closable && budget >= cap_w + 6;
    let tail_w = if has_close_slot { 3 } else { 1 };
    let body_budget = budget.saturating_sub(cap_w + 1 + tail_w);
    let (kept_st, kept_title, kept_sufs) =
        fit_tab_body(&title, status_span, &suffixes, body_budget);

    let mut segs = vec![
        T::span_styled(format!(" {idx_str} "), Some(cap_fg), Some(cap_bg), true),
        T::span_styled(" ", Some(title_fg), Some(body_bg), false),
    ];
    let mut need_sep = false;
    if let Some(st) = kept_st {
        segs.push(st);
        need_sep = true;
    }
    if !kept_title.is_empty() {
        if need_sep {
            segs.push(T::span_styled(" ", Some(title_fg), Some(body_bg), false));
        }
        segs.push(T::span_styled(
            kept_title,
            Some(title_fg),
            Some(body_bg),
            title_bold,
        ));
        need_sep = true;
    }
    for (icon, col) in kept_sufs {
        if need_sep {
            segs.push(T::span_styled(" ", Some(title_fg), Some(body_bg), false));
        }
        segs.push(T::span_styled(icon, Some(col), Some(body_bg), false));
        need_sep = true;
    }

    let mut close_offset = 0usize;
    if has_close_slot {
        close_offset = T::spans_width(&segs);
        if close_hovered {
            segs.push(T::span_styled(
                CLOSE_SLOT,
                Some(T::RED),
                Some(body_bg),
                true,
            ));
        } else if tab_hovered {
            segs.push(T::span_styled(
                CLOSE_SLOT,
                Some(T::OV1),
                Some(body_bg),
                false,
            ));
        } else {
            segs.push(T::span_styled(CLOSE_SLOT_BLANK, None, Some(body_bg), false));
        }
    } else {
        segs.push(T::span_styled(" ", Some(title_fg), Some(body_bg), false));
    }

    let total_w = T::spans_width(&segs);
    (segs, total_w, close_offset)
}

fn allocate_tab_widths(
    tabs: &[BarTab],
    avail: usize,
    closable: bool,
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
        .map(|(i, t)| build_tab_pill(t, i + 1, unconstrained, closable, false, false, frame).1)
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

/// Render the 1-row dock bar into `buf` at `area`, returning interactive hit regions.
pub fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    state: &BarState,
    hover: BarHover,
    frame: usize,
) -> Vec<BarHit> {
    let cols = area.width as usize;
    if cols <= 2 || area.height == 0 {
        T::render_spans(buf, area.x, area.y, area.width, Vec::new(), None, None);
        return Vec::new();
    }

    let mut hits: Vec<BarHit> = Vec::new();
    let max_left = (cols / 3).clamp(10, 34);
    let left_segs = build_session_pill(state, max_left, hover.kind == Some(HitKind::Session));
    let left_w = T::spans_width(&left_segs);

    let mut right_segs = build_alerts_pill(state, hover.kind == Some(HitKind::Alerts), frame);
    let mut right_w = T::spans_width(&right_segs);
    let show_right = !right_segs.is_empty() && cols >= 1 + left_w + 2 + right_w + 1 + 10;
    if !show_right {
        right_segs.clear();
        right_w = 0;
    }

    let avail_start = if left_w > 0 { 1 + left_w + 2 } else { 1 };
    let avail_end = if show_right {
        cols.saturating_sub(1 + right_w + 2)
    } else {
        cols.saturating_sub(1)
    };
    let center_avail = avail_end.saturating_sub(avail_start);

    let plus_hovered = hover.kind == Some(HitKind::NewTab);
    let plus_bg = if plus_hovered {
        T::blend(T::GREEN, 0.22)
    } else {
        T::TILE_BG
    };
    let plus_fg = if plus_hovered { T::GREEN } else { T::OV1 };
    let plus_segs = vec![T::span_styled(
        " + ",
        Some(plus_fg),
        Some(plus_bg),
        plus_hovered,
    )];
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
        let tab_widths = allocate_tab_widths(tabs, tabs_avail, closable, gap_w, frame);
        for (i, (tab, tw)) in tabs.iter().zip(tab_widths).enumerate() {
            let close_hov = hover.kind == Some(HitKind::Close) && hover.tab_id == tab.tab_id;
            let tab_hov =
                close_hov || (hover.kind == Some(HitKind::Tab) && hover.tab_id == tab.tab_id);
            let (t_segs, actual_w, close_off) =
                build_tab_pill(tab, i + 1, tw, closable, tab_hov, close_hov, frame);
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
            hits.push(BarHit {
                x0: col as u16,
                x1: (col + right_w) as u16,
                kind: HitKind::Alerts,
                tab_id: 0,
            });
            line_segs.extend(right_segs);
        }
    }

    T::render_spans(buf, area.x, area.y, area.width, line_segs, None, None);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_tabs_and_invariant_hover_widths() {
        let state = BarState {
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
                },
                BarTab {
                    tab_id: 2,
                    title: "shell".into(),
                    active: false,
                    status: String::new(),
                    status_text: String::new(),
                    zoomed: false,
                    needs_attention: true,
                },
            ],
            errors: 0,
            blocked: 1,
            working: 1,
            done: 2,
            hub_open: false,
        };
        let area = Rect::new(0, 0, 120, 1);
        let mut buf1 = Buffer::empty(area);
        let hits1 = render_bar(&mut buf1, area, &state, BarHover::default(), 0);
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
            0,
        );
        // Hovering a tab or close button must not shift any hit coordinates.
        assert_eq!(hits1, hits2);
    }
}
