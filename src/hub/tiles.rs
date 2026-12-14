use crate::hub::model::{CLOSE_SLOT, CLOSE_SLOT_BLANK, DELETE_MIN_W, DELETE_RESERVE_W};
use crate::protocol::{SplitNode, StatusEntry, TabInfo};
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, text::Span};
use std::collections::{HashMap, HashSet};

const MIN_TILE_W: u16 = 8;

#[derive(Debug, Clone)]
pub struct Tile {
    pub key: String,
    pub entry: StatusEntry,
    pub session: String,
    pub digit: Option<usize>,
    pub rect: Rect,
    pub layout_rect: Rect,
    pub is_active: bool,
}

impl Tile {
    pub fn is_visible(&self) -> bool {
        self.rect.width > 0 && self.rect.height > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

fn is_active_state(s: &str) -> bool {
    matches!(s, "blocked" | "error" | "working" | "done")
}

fn balanced_tree(hc_ids: &[String], horizontal: bool) -> Option<SplitNode> {
    match hc_ids.len() {
        0 => None,
        1 => Some(SplitNode::Leaf(hc_ids[0].clone())),
        n => {
            let mid = n / 2;
            Some(SplitNode::Branch {
                h: horizontal,
                bias: 0.5,
                one: Box::new(balanced_tree(&hc_ids[..mid], !horizontal)?),
                two: Box::new(balanced_tree(&hc_ids[mid..], !horizontal)?),
            })
        }
    }
}

fn collect_leaves<'a>(node: &'a SplitNode, out: &mut HashSet<&'a str>) {
    match node {
        SplitNode::Leaf(id) => {
            out.insert(id.as_str());
        }
        SplitNode::Branch { one, two, .. } => {
            collect_leaves(one, out);
            collect_leaves(two, out);
        }
    }
}

fn prune_tree(node: &SplitNode, valid: &HashSet<&str>) -> Option<SplitNode> {
    match node {
        SplitNode::Leaf(id) => valid
            .contains(id.as_str())
            .then(|| SplitNode::Leaf(id.clone())),
        SplitNode::Branch { h, bias, one, two } => {
            let p1 = prune_tree(one, valid);
            let p2 = prune_tree(two, valid);
            match (p1, p2) {
                (None, None) => None,
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (Some(a), Some(b)) => Some(SplitNode::Branch {
                    h: *h,
                    bias: *bias,
                    one: Box::new(a),
                    two: Box::new(b),
                }),
            }
        }
    }
}

fn normalize_tab_tree(
    tab: &TabInfo,
    panes_by_hc: &HashMap<String, StatusEntry>,
) -> Option<SplitNode> {
    let pane_ids: Vec<String> = tab
        .panes
        .iter()
        .filter(|hc| panes_by_hc.contains_key(hc.as_str()))
        .cloned()
        .collect();
    if pane_ids.is_empty() {
        return None;
    }
    let valid: HashSet<&str> = pane_ids.iter().map(String::as_str).collect();
    let Some(mut tree) = tab.splits.as_ref().and_then(|s| prune_tree(s, &valid)) else {
        return balanced_tree(&pane_ids, true);
    };
    let present: HashSet<String> = {
        let mut s = HashSet::new();
        collect_leaves(&tree, &mut s);
        s.into_iter().map(str::to_owned).collect()
    };
    let missing: Vec<String> = pane_ids
        .into_iter()
        .filter(|hc| !present.contains(hc))
        .collect();
    if !missing.is_empty()
        && let Some(extra) = balanced_tree(&missing, false)
    {
        tree = SplitNode::Branch {
            h: true,
            bias: 0.65,
            one: Box::new(tree),
            two: Box::new(extra),
        };
    }
    Some(tree)
}

fn height_units(node: &SplitNode) -> u16 {
    match node {
        SplitNode::Leaf(_) => 1,
        SplitNode::Branch { h, one, two, .. } => {
            let (u1, u2) = (height_units(one), height_units(two));
            if *h { u1.max(u2) } else { u1 + u2 }
        }
    }
}

fn layout_tree(node: &SplitNode, rect: Rect, out: &mut Vec<(String, Rect)>, use_caps: bool) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    match node {
        SplitNode::Leaf(id) => out.push((id.clone(), rect)),
        SplitNode::Branch {
            h: true,
            bias,
            one,
            two,
        } => {
            if rect.width < 2 * MIN_TILE_W + 1 {
                if rect.height >= 2 {
                    let h1 = rect.height / 2;
                    layout_tree(
                        one,
                        Rect::new(rect.x, rect.y, rect.width, h1),
                        out,
                        use_caps,
                    );
                    layout_tree(
                        two,
                        Rect::new(rect.x, rect.y + h1, rect.width, rect.height - h1),
                        out,
                        use_caps,
                    );
                } else {
                    layout_tree(one, rect, out, use_caps);
                }
                return;
            }
            let b = bias.clamp(0.25, 0.75);
            let usable = rect.width - 1;
            let w1 = ((usable as f64 * b).round() as u16)
                .clamp(MIN_TILE_W, usable.saturating_sub(MIN_TILE_W));
            layout_tree(
                one,
                Rect::new(rect.x, rect.y, w1, rect.height),
                out,
                use_caps,
            );
            layout_tree(
                two,
                Rect::new(rect.x + w1 + 1, rect.y, usable - w1, rect.height),
                out,
                use_caps,
            );
        }
        SplitNode::Branch {
            h: false,
            bias,
            one,
            two,
        } => {
            if rect.height <= 1 {
                layout_tree(one, rect, out, use_caps);
                return;
            }
            let (u1, u2) = (height_units(one), height_units(two));
            let caps_fit = use_caps && rect.height >= 3 * (u1 + u2);
            let gap: u16 = if caps_fit {
                0
            } else if rect.height >= 3 {
                1
            } else {
                0
            };
            let usable = rect.height - gap;
            let ratio = if u1 == u2 {
                bias.clamp(0.25, 0.75)
            } else {
                u1 as f64 / (u1 + u2) as f64
            };
            let min1 = if caps_fit { 3 * u1 } else { 1 };
            let min2 = if caps_fit { 3 * u2 } else { 1 };
            let h1 =
                ((usable as f64 * ratio).round() as u16).clamp(min1, usable.saturating_sub(min2));
            layout_tree(
                one,
                Rect::new(rect.x, rect.y, rect.width, h1),
                out,
                use_caps,
            );
            layout_tree(
                two,
                Rect::new(rect.x, rect.y + h1 + gap, rect.width, usable - h1),
                out,
                use_caps,
            );
        }
    }
}

/// Format Hub Panes tile text under Rule 3A (unified with Top Bar):
/// - OSC 7501 panes: `app · title` (or `app` when title repeats app or is a wrapper cmd)
/// - Running non-shell foreground programs: live command (`btop`, `gitui`, `nvim src/icons.rs`)
/// - Idle shells: `shell · short_cwd` (or `short_cwd` when tight)
fn format_pane_tile_label(entry: &StatusEntry, is_remote: bool, budget: usize) -> String {
    let app = crate::protocol::collapse_ws(&entry.app);
    let title = crate::protocol::collapse_ws(&entry.title);

    if !app.is_empty() {
        let title_distinct = !title.is_empty()
            && title != entry.hc_id
            && !title.eq_ignore_ascii_case(&app)
            && !T::is_wrapper_cmd_for(&title, &app);
        if title_distinct {
            let prefix = format!("{} ", app.to_ascii_lowercase());
            if title.to_ascii_lowercase().starts_with(&prefix) {
                return title;
            }
            return format!("{app} · {title}");
        }
        return app;
    }

    if !title.is_empty() && title != entry.hc_id {
        if T::is_shell_program(&title) && !entry.cwd.is_empty() {
            let shell = title.split_whitespace().next().unwrap_or(&title);
            let cwd_budget = budget.saturating_sub(T::display_width(shell) + 3);
            if cwd_budget >= 6 {
                let short = T::short_cwd(&entry.cwd, cwd_budget, is_remote);
                if !short.is_empty() {
                    return format!("{shell} · {short}");
                }
            }
            let short = T::short_cwd(&entry.cwd, budget.max(6), is_remote);
            if !short.is_empty() {
                return short;
            }
        }
        return title;
    }

    if !entry.cwd.is_empty() {
        let short = T::short_cwd(&entry.cwd, budget.max(6), is_remote);
        if !short.is_empty() {
            return short;
        }
    }

    entry.hc_id.clone()
}

#[allow(clippy::too_many_arguments)]
fn draw_tile(
    buf: &mut Buffer,
    tile: &Tile,
    detail_focus: bool,
    is_focused: bool,
    is_hovered: bool,
    delete_hovered: bool,
    is_current: bool,
    frame: usize,
) -> Option<(u16, u16, u16)> {
    let r = tile.rect;
    if r.width == 0 || r.height == 0 {
        return None;
    }
    let tw = r.width as usize;
    let th = r.height;
    let emph = is_current || tile.is_active;
    let hi = is_focused || is_hovered;
    let is_sel = is_focused || is_current;
    let is_alert = is_active_state(&tile.entry.state);
    let bg = T::surface_bg(&tile.entry.state, frame, is_sel, detail_focus, is_hovered);
    let content_y = if th >= 3 { (th - 1) / 2 } else { 0 };
    let can_delete = !tile.entry.hc_id.is_empty() && tw >= DELETE_MIN_W;
    let reserve_close = can_delete && tw >= DELETE_RESERVE_W;
    let show_close = can_delete && (is_hovered || delete_hovered);
    let include_close_slot = reserve_close || show_close;
    let rail = T::card_rail_color(is_sel, detail_focus);

    for local_y in 0..th {
        let sy = r.y + local_y;
        if th >= 3 && local_y == 0 {
            T::render_spans(
                buf,
                r.x,
                sy,
                r.width,
                vec![T::card_cap_top(tw, bg)],
                None,
            );
            continue;
        }
        if th >= 3 && local_y == th - 1 {
            T::render_spans(
                buf,
                r.x,
                sy,
                r.width,
                vec![T::card_cap_bot(tw, bg)],
                None,
            );
            continue;
        }
        let rail_ch = if th >= 3 {
            T::rail_char(local_y.saturating_sub(1) as usize, (th - 2) as usize)
        } else {
            T::rail_char(local_y as usize, th as usize)
        };
        if local_y != content_y {
            let edge = match rail {
                Some((rc, bold)) => T::span_styled(rail_ch.to_string(), Some(rc), Some(bg), bold),
                None => T::span_styled(" ", None, Some(bg), false),
            };
            T::render_spans(buf, r.x, sy, r.width, vec![edge], Some(bg));
            continue;
        }

        let mut left = T::card_gutter(
            tile.digit,
            is_sel,
            is_hovered,
            detail_focus,
            bg,
            rail_ch,
        );
        let (icon, icon_col) = if !tile.entry.app.is_empty() {
            T::program_icon(&tile.entry.app)
        } else {
            T::program_icon_match_title(&tile.entry.title).unwrap_or((T::ICON_TERM, T::OV1))
        };
        let show_badge = is_alert
            && if include_close_slot {
                tw >= DELETE_RESERVE_W
            } else {
                tw >= 16
            };
        let mut tail: Vec<Span<'static>> = if show_badge {
            let (glyph, gcol) = T::state_glyph(&tile.entry.state, frame);
            let show_word = tw >= if include_close_slot { 30 } else { 26 };
            let unseen_dot = tile.entry.unseen
                && matches!(tile.entry.state.as_str(), "blocked" | "error" | "done");
            let donut = tile
                .entry
                .progress
                .filter(|_| matches!(tile.entry.state.as_str(), "working" | "blocked"))
                .map(T::donut_glyph);
            let badge_txt = if show_word {
                let tail_word = if unseen_dot {
                    format!("{} ● ", tile.entry.state)
                } else {
                    format!("{} ", tile.entry.state)
                };
                let body = match donut {
                    Some(d) => T::icon_text(&d, &tail_word),
                    None => tail_word,
                };
                format!(" {}", T::icon_text(&glyph, &body))
            } else if let Some(d) = donut
                && tw >= 22
            {
                let body = if unseen_dot {
                    T::icon_text(&d, "● ")
                } else {
                    d
                };
                format!(" {}", T::icon_text(&glyph, &body))
            } else if unseen_dot && tw >= 20 {
                format!(" {}", T::icon_text(&glyph, "● "))
            } else {
                format!(" {glyph}")
            };
            let mut v = vec![T::span_styled(
                badge_txt,
                Some(gcol),
                Some(bg),
                tile.entry.state != "working",
            )];
            if !include_close_slot {
                v.push(T::span_styled(" ", None, Some(bg), false));
            }
            v
        } else {
            Vec::new()
        };
        if include_close_slot {
            tail.push(if delete_hovered {
                T::span_styled(CLOSE_SLOT, Some(T::RED), Some(bg), true)
            } else if show_close {
                T::span_styled(CLOSE_SLOT, Some(T::OV1), Some(bg), false)
            } else {
                T::span_styled(CLOSE_SLOT_BLANK, None, Some(bg), false)
            });
        }

        left.push(T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(icon_col),
            Some(bg),
            false,
        ));
        let tail_w = T::spans_width(&tail);
        let reserve = if tail.is_empty() { 1 } else { tail_w + 1 };
        let title_budget = tw.saturating_sub(T::spans_width(&left) + reserve);
        let is_remote = crate::protocol::addr_machine(&tile.entry.hc_id).is_some()
            || crate::session::split_session_display(&tile.session).0.is_some();
        let raw_title = format_pane_tile_label(&tile.entry, is_remote, title_budget);
        let title = T::truncate(&raw_title, title_budget);
        if !title.is_empty() {
            left.push(T::span_styled(
                title,
                Some(if is_alert || hi || emph {
                    T::TEXT
                } else {
                    T::SUB0
                }),
                Some(bg),
                hi || emph || tile.entry.state == "blocked",
            ));
        }
        if !tail.is_empty() {
            let gap = tw.saturating_sub(T::spans_width(&left) + tail_w);
            if gap > 0 {
                left.push(T::span_styled(" ".repeat(gap), None, Some(bg), false));
            }
            left.extend(tail);
        }
        T::render_spans(buf, r.x, sy, r.width, left, Some(bg));
    }

    can_delete.then_some((r.y + content_y, r.x + r.width - 3, r.x + r.width))
}

fn collect_ordered_leaves(node: &SplitNode, out: &mut Vec<String>) {
    match node {
        SplitNode::Leaf(id) => out.push(id.clone()),
        SplitNode::Branch { one, two, .. } => {
            collect_ordered_leaves(one, out);
            collect_ordered_leaves(two, out);
        }
    }
}

/// Return pane `hc_id`s in the exact sequential tile order used by `plan_tabs_tiles`.
pub fn ordered_tile_hc_ids(
    tabs: &[TabInfo],
    panes_by_hc: &HashMap<String, StatusEntry>,
) -> Vec<String> {
    let mut out = Vec::new();
    for tab in tabs {
        if let Some(tree) = normalize_tab_tree(tab, panes_by_hc) {
            collect_ordered_leaves(&tree, &mut out);
        }
    }
    out
}

pub struct TileRenderParams<'a> {
    pub tabs: &'a [TabInfo],
    pub panes_by_hc: &'a HashMap<String, StatusEntry>,
    pub session: &'a str,
    pub detail_focus: bool,
    pub reveal_focus: bool,
    pub focus_idx: usize,
    pub scroll_y: u16,
    pub hover_key: &'a str,
    pub hover_delete_key: Option<&'a str>,
    pub highlight_hc_id: &'a str,
    pub frame: usize,
}

pub struct TileDeleteHit {
    pub y: u16,
    pub x0: u16,
    pub x1: u16,
    pub key: String,
}

#[derive(Default)]
pub struct PlannedPanes {
    pub tiles: Vec<Tile>,
    pub separators: Vec<u16>,
    pub scroll_y: u16,
    pub snap_ys: Vec<u16>,
    pub has_above: bool,
    pub has_below: bool,
}

struct PlannedTab {
    start_y: u16,
    end_y: u16,
    sep_above_y: Option<u16>,
    tile_range: std::ops::Range<usize>,
}

fn tile_visible_screen_rect(
    tab: &PlannedTab,
    lr: Rect,
    area: Rect,
    scroll: u16,
) -> Option<Rect> {
    let view_top = scroll;
    let view_bot = scroll.saturating_add(area.height);
    let tab_h = tab.end_y.saturating_sub(tab.start_y);
    if lr.height <= area.height {
        let (y0, y1) = if tab_h <= area.height {
            (tab.start_y, tab.end_y)
        } else {
            (lr.y, lr.bottom())
        };
        return (y0 >= view_top && y1 <= view_bot)
            .then(|| Rect::new(lr.x, area.y + (lr.y - view_top), lr.width, lr.height));
    }
    if lr.bottom() > view_top && lr.y < view_bot {
        let vis_y0 = lr.y.max(view_top);
        let vis_y1 = lr.bottom().min(view_bot);
        Some(Rect::new(
            lr.x,
            area.y + (vis_y0 - view_top),
            lr.width,
            vis_y1 - vis_y0,
        ))
    } else {
        None
    }
}

fn visible_tile_flags(
    planned_tabs: &[PlannedTab],
    raw_tiles: &[(StatusEntry, Rect, bool)],
    area: Rect,
    scroll: u16,
) -> Vec<bool> {
    let mut flags = vec![false; raw_tiles.len()];
    for tab in planned_tabs {
        for ti in tab.tile_range.clone() {
            flags[ti] = tile_visible_screen_rect(tab, raw_tiles[ti].1, area, scroll).is_some();
        }
    }
    flags
}

/// Plans full-height tab split tiles into a scrollable vertical strip for `area`,
/// keeping 3-row rounded cards without shrinking to 1 line when full and assigning
/// stable item-bound shortcut digits `1..=9` to the first 9 tiles.
pub fn plan_tabs_tiles(area: Rect, params: &TileRenderParams<'_>) -> PlannedPanes {
    if area.width < MIN_TILE_W || area.height == 0 || params.tabs.is_empty() {
        return PlannedPanes::default();
    }
    let prepared: Vec<(&TabInfo, SplitNode, u16)> = params
        .tabs
        .iter()
        .filter_map(|tab| {
            let tree = normalize_tab_tree(tab, params.panes_by_hc)?;
            let units = height_units(&tree);
            Some((tab, tree, units))
        })
        .collect();
    if prepared.is_empty() {
        return PlannedPanes::default();
    }

    let use_caps = area.height >= 3;
    let unit_h: u16 = if use_caps { 3 } else { 1 };

    let mut planned_tabs: Vec<PlannedTab> = Vec::with_capacity(prepared.len());
    let mut raw_tiles: Vec<(StatusEntry, Rect, bool)> = Vec::new();
    let mut cand_snaps: Vec<u16> = Vec::new();
    let mut cur_y: u16 = 0;

    for (idx, (tab, tree, units)) in prepared.into_iter().enumerate() {
        let sep_above_y = if idx > 0 {
            let sy = cur_y;
            cur_y = cur_y.saturating_add(1);
            Some(sy)
        } else {
            None
        };
        let tab_start = cur_y;
        let block_h = units.saturating_mul(unit_h).max(1);
        let mut rects: Vec<(String, Rect)> = Vec::new();
        layout_tree(
            &tree,
            Rect::new(area.x, tab_start, area.width, block_h),
            &mut rects,
            use_caps,
        );
        let start_ti = raw_tiles.len();
        for (hc_id, layout_rect) in rects {
            let Some(pane) = params.panes_by_hc.get(&hc_id) else {
                continue;
            };
            raw_tiles.push((pane.clone(), layout_rect, hc_id == tab.active_hc_id));
        }
        let end_ti = raw_tiles.len();
        if end_ti == start_ti {
            continue;
        }
        cand_snaps.push(tab_start);
        if block_h > area.height {
            for (_, lr, _) in &raw_tiles[start_ti..end_ti] {
                cand_snaps.push(lr.y);
            }
        }
        cur_y = cur_y.saturating_add(block_h);
        planned_tabs.push(PlannedTab {
            start_y: tab_start,
            end_y: cur_y,
            sep_above_y,
            tile_range: start_ti..end_ti,
        });
    }

    if raw_tiles.is_empty() {
        return PlannedPanes::default();
    }

    cand_snaps.sort_unstable();
    cand_snaps.dedup();

    // Keep only snap stops that reveal at least one tile not already visible at the previous stop.
    let mut valid_snaps: Vec<u16> = Vec::new();
    let mut prev_flags: Vec<bool> = Vec::new();
    for s in cand_snaps {
        let flags = visible_tile_flags(&planned_tabs, &raw_tiles, area, s);
        if valid_snaps.is_empty()
            || flags.iter().zip(prev_flags.iter()).any(|(&now, &was)| now && !was)
        {
            valid_snaps.push(s);
            prev_flags = flags;
        }
    }
    if valid_snaps.is_empty() {
        valid_snaps.push(0);
    }
    let max_scroll = *valid_snaps.last().unwrap_or(&0);

    let mut scroll = valid_snaps
        .iter()
        .copied()
        .rev()
        .find(|&s| s <= params.scroll_y.min(max_scroll))
        .unwrap_or(0);

    if params.reveal_focus {
        let fi = params.focus_idx.min(raw_tiles.len() - 1);
        let tab = planned_tabs
            .iter()
            .find(|t| t.tile_range.contains(&fi))
            .unwrap();
        let lr = raw_tiles[fi].1;
        let is_vis = |s: u16| tile_visible_screen_rect(tab, lr, area, s).is_some();
        if !is_vis(scroll) {
            let target_y = if tab.end_y.saturating_sub(tab.start_y) <= area.height {
                tab.start_y
            } else {
                lr.y
            };
            if target_y < scroll {
                // Scrolling up: prefer the largest valid snap <= target_y where the tile is visible.
                if let Some(s) = valid_snaps
                    .iter()
                    .copied()
                    .rev()
                    .find(|&s| s <= target_y && is_vis(s))
                    .or_else(|| valid_snaps.iter().copied().find(|&s| is_vis(s)))
                {
                    scroll = s;
                }
            } else {
                // Scrolling down: prefer the smallest valid snap where the tile is visible.
                if let Some(s) = valid_snaps.iter().copied().find(|&s| is_vis(s)) {
                    scroll = s;
                }
            }
        }
    }

    let mut tiles: Vec<Tile> = Vec::with_capacity(raw_tiles.len());
    let mut tab_has_visible: Vec<bool> = vec![false; planned_tabs.len()];
    let mut has_above = false;
    let mut has_below = false;
    let view_top = scroll;
    let view_bot = scroll.saturating_add(area.height);

    for (tab_idx, tab) in planned_tabs.iter().enumerate() {
        for ti in tab.tile_range.clone() {
            let (ref pane, layout_rect, is_active) = raw_tiles[ti];
            let screen_rect = tile_visible_screen_rect(tab, layout_rect, area, scroll);
            if screen_rect.is_some() {
                tab_has_visible[tab_idx] = true;
            } else {
                if layout_rect.y < view_top {
                    has_above = true;
                }
                if layout_rect.bottom() > view_bot {
                    has_below = true;
                }
            }
            tiles.push(Tile {
                key: pane.key.clone(),
                entry: pane.clone(),
                session: params.session.to_owned(),
                digit: (ti < 9).then_some(ti + 1),
                rect: screen_rect.unwrap_or_default(),
                layout_rect,
                is_active,
            });
        }
    }

    let first_vis_tab = tab_has_visible.iter().position(|&v| v);
    let last_vis_tab = tab_has_visible.iter().rposition(|&v| v);
    let mut separators: Vec<u16> = Vec::new();
    if let (Some(first), Some(last)) = (first_vis_tab, last_vis_tab) {
        for (tab_idx, tab) in planned_tabs.iter().enumerate() {
            if tab_idx > first
                && tab_idx <= last
                && let Some(sy) = tab.sep_above_y
                && sy >= view_top
                && sy < view_bot
            {
                separators.push(area.y + (sy - view_top));
            }
        }
    }

    PlannedPanes {
        tiles,
        separators,
        scroll_y: scroll,
        snap_ys: valid_snaps,
        has_above,
        has_below,
    }
}

/// Renders a pre-planned `PlannedPanes` layout into `buf` and returns interactive delete hitboxes.
pub fn draw_planned_tiles(
    buf: &mut Buffer,
    area: Rect,
    plan: &PlannedPanes,
    params: &TileRenderParams<'_>,
) -> Vec<TileDeleteHit> {
    for &sep_y in &plan.separators {
        T::render_spans(
            buf,
            area.x,
            sep_y,
            area.width,
            vec![T::span_fg("─".repeat(area.width as usize), T::SURFACE0)],
            None,
        );
    }

    let mut delete_hits: Vec<TileDeleteHit> = Vec::new();
    for (ti, tile) in plan.tiles.iter().enumerate() {
        if !tile.is_visible() {
            continue;
        }
        let is_focused = params.detail_focus && ti == params.focus_idx;
        let is_hovered = tile.key == params.hover_key;
        let delete_hovered = params.hover_delete_key == Some(tile.key.as_str());
        let is_current =
            !params.highlight_hc_id.is_empty() && tile.entry.hc_id == params.highlight_hc_id;
        if let Some((y, x0, x1)) = draw_tile(
            buf,
            tile,
            params.detail_focus,
            is_focused,
            is_hovered,
            delete_hovered,
            is_current,
            params.frame,
        ) {
            delete_hits.push(TileDeleteHit {
                y,
                x0,
                x1,
                key: tile.key.clone(),
            });
        }
    }
    delete_hits
}

fn interval_gap(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    if b1 <= a0 {
        a0 - b1
    } else if b0 >= a1 {
        b0 - a1
    } else {
        0.0
    }
}

pub fn spatial_move(tiles: &[Tile], cur_idx: usize, dir: Dir, nav_x: f64) -> Option<usize> {
    let cur = tiles.get(cur_idx)?;
    let cur_r = cur.layout_rect;
    let (cx0, cy0, cx1, cy1) = (
        cur_r.x as f64,
        cur_r.y as f64,
        cur_r.right() as f64,
        cur_r.bottom() as f64,
    );
    let cy = (cy0 + cy1) / 2.0;

    let mut best: Option<(usize, f64)> = None;
    for (idx, t) in tiles.iter().enumerate() {
        if idx == cur_idx {
            continue;
        }
        let tr = t.layout_rect;
        let (tx0, ty0, tx1, ty1) = (
            tr.x as f64,
            tr.y as f64,
            tr.right() as f64,
            tr.bottom() as f64,
        );
        let rcx = (tx0 + tx1) / 2.0;
        let rcy = (ty0 + ty1) / 2.0;
        let (primary, secondary) = match dir {
            Dir::Right => {
                if tx0 < cx1 {
                    continue;
                }
                (
                    tx0 - cx1,
                    interval_gap(cy0, cy1, ty0, ty1) * 10.0 + (rcy - cy).abs(),
                )
            }
            Dir::Left => {
                if tx1 > cx0 {
                    continue;
                }
                (
                    cx0 - tx1,
                    interval_gap(cy0, cy1, ty0, ty1) * 10.0 + (rcy - cy).abs(),
                )
            }
            Dir::Down => {
                if ty0 < cy1 {
                    continue;
                }
                let h_gap = interval_gap(nav_x, nav_x, tx0, tx1);
                (ty0 - cy1, h_gap * 10.0 + (rcx - nav_x).abs() * 0.1)
            }
            Dir::Up => {
                if ty1 > cy0 {
                    continue;
                }
                let h_gap = interval_gap(nav_x, nav_x, tx0, tx1);
                (cy0 - ty1, h_gap * 10.0 + (rcx - nav_x).abs() * 0.1)
            }
        };
        let score = primary * 1000.0 + secondary;
        if best.is_none_or(|(_, s)| score < s) {
            best = Some((idx, score));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_move_navigates_2x2_grid() {
        let mk = |k: &str, x, y, w, h| Tile {
            key: k.into(),
            entry: StatusEntry::default(),
            session: String::new(),
            digit: None,
            rect: Rect::new(x, y, w, h),
            layout_rect: Rect::new(x, y, w, h),
            is_active: false,
        };
        let tiles = vec![
            mk("tl", 0, 0, 10, 3),
            mk("tr", 11, 0, 10, 3),
            mk("bl", 0, 3, 10, 3),
            mk("br", 11, 3, 10, 3),
        ];
        assert_eq!(spatial_move(&tiles, 0, Dir::Right, 5.0), Some(1));
        assert_eq!(spatial_move(&tiles, 0, Dir::Down, 5.0), Some(2));
        assert_eq!(spatial_move(&tiles, 3, Dir::Left, 16.0), Some(2));
        assert_eq!(spatial_move(&tiles, 3, Dir::Up, 16.0), Some(1));
    }

    #[test]
    fn format_pane_tile_label_unifies_osc_fg_and_idle_shell() {
        // 1. OSC 7501 pane with distinct title -> `app · title`.
        let osc_distinct = StatusEntry {
            hc_id: "t1".into(),
            app: "claude".into(),
            title: "Fix push".into(),
            cwd: "/srv/app".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&osc_distinct, true, 32), "claude · Fix push");

        // 2. OSC 7501 pane whose title already starts with `app ` -> keep clean title without duplication.
        let osc_prefixed = StatusEntry {
            hc_id: "t2".into(),
            app: "claude".into(),
            title: "claude refactor".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&osc_prefixed, false, 32), "claude refactor");

        // 3. OSC 7501 pane whose title is a wrapper cmd (`oscrun cargo` / `node .../claude`) -> `app` only.
        let osc_wrapped = StatusEntry {
            hc_id: "t3".into(),
            app: "cargo".into(),
            title: "oscrun cargo test".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&osc_wrapped, false, 32), "cargo");

        let osc_node_wrapped = StatusEntry {
            hc_id: "t3b".into(),
            app: "claude".into(),
            title: "node /usr/local/bin/claude --resume".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&osc_node_wrapped, false, 32), "claude");

        // 4. Non-shell foreground program -> live command (`btop`, `gitui`, `nvim src/icons.rs`).
        for cmd in ["btop", "gitui", "nvim src/icons.rs"] {
            let fg = StatusEntry {
                hc_id: "t4".into(),
                title: cmd.into(),
                cwd: "/srv/app".into(),
                ..Default::default()
            };
            assert_eq!(format_pane_tile_label(&fg, true, 32), cmd);
        }

        // 5. Idle shell with cwd -> `shell · short_cwd`, dropping shell prefix when budget is tight.
        let idle = StatusEntry {
            hc_id: "t5".into(),
            title: "fish".into(),
            cwd: "/home/alice/kitty-herdr".into(),
            ..Default::default()
        };
        assert_eq!(
            format_pane_tile_label(&idle, true, 32),
            "fish · ~/kitty-herdr"
        );
        let tight = format_pane_tile_label(&idle, true, 12);
        assert_eq!(tight, "~/kitty-her…");

        // 6. Empty app/title falls back to short_cwd, then hc_id.
        let cwd_only = StatusEntry {
            hc_id: "t6".into(),
            cwd: "/srv/app".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&cwd_only, true, 24), "/srv/app");

        let id_only = StatusEntry {
            hc_id: "t7".into(),
            ..Default::default()
        };
        assert_eq!(format_pane_tile_label(&id_only, true, 24), "t7");
    }

    #[test]
    fn panes_scroll_keeps_full_3row_cards_and_item_digits() {
        let mut panes_by_hc = HashMap::new();
        let mut tabs = Vec::new();
        for i in 1..=10 {
            let id = format!("t{i}");
            panes_by_hc.insert(
                id.clone(),
                StatusEntry {
                    key: format!("pane:{id}"),
                    section: "pane".into(),
                    state: "live".into(),
                    title: format!("tab-{i}"),
                    session: "dev".into(),
                    hc_id: id.clone(),
                    ..Default::default()
                },
            );
            tabs.push(TabInfo {
                panes: vec![id.clone()],
                active_hc_id: id,
                splits: None,
            });
        }

        // Height = 15 fits exactly 4 full 3-row tabs + 3 1-row separators (4*3 + 3 = 15).
        let area = Rect::new(0, 0, 32, 15);
        let mk_params = |focus_idx: usize, scroll_y: u16, detail_focus: bool| TileRenderParams {
            tabs: &tabs,
            panes_by_hc: &panes_by_hc,
            session: "dev",
            detail_focus,
            reveal_focus: detail_focus,
            focus_idx,
            scroll_y,
            hover_key: "",
            hover_delete_key: None,
            highlight_hc_id: "",
            frame: 0,
        };

        // 1. At scroll 0: tabs 1..=4 render at full 3-row height (never shrunk to 1 line),
        //    with stable item-bound digits 1..=9 on tiles 0..9 and None on tile 10.
        let p0 = mk_params(0, 0, true);
        let plan0 = plan_tabs_tiles(area, &p0);
        assert!(!plan0.has_above && plan0.has_below);
        assert_eq!(plan0.scroll_y, 0);
        assert_eq!(plan0.separators, vec![3, 7, 11]);
        let mut buf0 = Buffer::empty(area);
        draw_planned_tiles(&mut buf0, area, &plan0, &p0);
        assert_eq!(plan0.tiles.len(), 10);
        for i in 0..4 {
            assert_eq!(plan0.tiles[i].rect.height, 3, "tile {i} must stay 3 rows");
            assert_eq!(plan0.tiles[i].digit, Some(i + 1));
            assert_eq!(
                buf0[(plan0.tiles[i].rect.x, plan0.tiles[i].rect.y)].symbol(),
                T::VG_CAP_TL.to_string()
            );
        }
        for (i, tile) in plan0.tiles.iter().enumerate().skip(4) {
            assert_eq!(tile.rect.height, 0);
            assert_eq!(tile.digit, (i < 9).then_some(i + 1));
        }

        // 2. spatial_move navigates from visible tile 3 down into off-screen tile 4.
        let nav_x =
            (plan0.tiles[3].layout_rect.x + plan0.tiles[3].layout_rect.right()) as f64 / 2.0;
        assert_eq!(spatial_move(&plan0.tiles, 3, Dir::Down, nav_x), Some(4));

        // 3. Focusing tile 4 (tab 5) scrolls cleanly to show tabs 2..=5 keeping item digits 2..=5.
        let p1 = mk_params(4, plan0.scroll_y, true);
        let plan1 = plan_tabs_tiles(area, &p1);
        assert!(plan1.has_above && plan1.has_below);
        assert_eq!(plan1.scroll_y, 4);
        let mut buf1 = Buffer::empty(area);
        draw_planned_tiles(&mut buf1, area, &plan1, &p1);
        assert_eq!(plan1.tiles[0].digit, Some(1));
        assert_eq!(plan1.tiles[0].rect.height, 0);
        for (ti, tile) in plan1.tiles.iter().enumerate().take(5).skip(1) {
            assert_eq!(tile.rect.height, 3);
            assert_eq!(tile.digit, Some(ti + 1));
        }

        // 4. Focusing last tile (tab 10) scrolls to bottom showing tabs 7..=10 (digits 7, 8, 9, None).
        let p2 = mk_params(9, plan1.scroll_y, true);
        let plan2 = plan_tabs_tiles(area, &p2);
        assert!(plan2.has_above && !plan2.has_below);
        assert_eq!(plan2.scroll_y, 24);
        let mut buf2 = Buffer::empty(area);
        draw_planned_tiles(&mut buf2, area, &plan2, &p2);
        for (ti, tile) in plan2.tiles.iter().enumerate().skip(6) {
            assert_eq!(tile.rect.height, 3);
            assert_eq!(tile.digit, (ti < 9).then_some(ti + 1));
        }
    }

    #[test]
    fn panes_scroll_handles_mixed_height_tabs_and_tall_single_tab() {
        // Part A: Mixed 1-unit and 2-unit tabs (heights 3, 6, 6 with 1-row separators) in 10-row viewport.
        let mut panes_by_hc = HashMap::new();
        for id in ["a", "b1", "b2", "c1", "c2"] {
            panes_by_hc.insert(
                id.to_owned(),
                StatusEntry {
                    key: format!("pane:{id}"),
                    section: "pane".into(),
                    title: id.into(),
                    session: "dev".into(),
                    hc_id: id.into(),
                    ..Default::default()
                },
            );
        }
        let vsplit = |x: &str, y: &str| {
            Some(SplitNode::Branch {
                h: false,
                bias: 0.5,
                one: Box::new(SplitNode::Leaf(x.into())),
                two: Box::new(SplitNode::Leaf(y.into())),
            })
        };
        let tabs = vec![
            TabInfo {
                panes: vec!["a".into()],
                active_hc_id: "a".into(),
                splits: None,
            },
            TabInfo {
                panes: vec!["b1".into(), "b2".into()],
                active_hc_id: "b1".into(),
                splits: vsplit("b1", "b2"),
            },
            TabInfo {
                panes: vec!["c1".into(), "c2".into()],
                active_hc_id: "c1".into(),
                splits: vsplit("c1", "c2"),
            },
        ];

        let area = Rect::new(0, 0, 30, 10);
        // At scroll 0: Tab 0 (0..3) + Sep (3) + Tab 1 (4..10) fit cleanly; Tab 2 (11..17) hidden.
        let params0 = TileRenderParams {
            tabs: &tabs,
            panes_by_hc: &panes_by_hc,
            session: "dev",
            detail_focus: true,
            reveal_focus: true,
            focus_idx: 0,
            scroll_y: 0,
            hover_key: "",
            hover_delete_key: None,
            highlight_hc_id: "",
            frame: 0,
        };
        let plan0 = plan_tabs_tiles(area, &params0);
        assert_eq!(plan0.snap_ys, vec![0, 11], "deduplicated snaps skip redundant mid stop");
        assert!(plan0.tiles[0].is_visible() && plan0.tiles[1].is_visible() && plan0.tiles[2].is_visible());
        assert!(!plan0.tiles[3].is_visible() && !plan0.tiles[4].is_visible());
        assert_eq!(plan0.tiles[0].digit, Some(1));
        assert_eq!(plan0.tiles[3].digit, Some(4));
        assert_eq!(plan0.tiles[4].digit, Some(5));

        // Focusing c1 (idx 3) scrolls cleanly to y=11 so BOTH c1 and c2 render at height 3 with digits 4, 5.
        let params1 = TileRenderParams {
            focus_idx: 3,
            ..params0
        };
        let plan1 = plan_tabs_tiles(area, &params1);
        assert_eq!(plan1.scroll_y, 11);
        assert_eq!(plan1.tiles[3].rect.height, 3);
        assert_eq!(plan1.tiles[4].rect.height, 3);
        assert_eq!(plan1.tiles[3].digit, Some(4));
        assert_eq!(plan1.tiles[4].digit, Some(5));

        // Part B: Single tall tab with 6 vertically stacked panes (18 rows) in a 10-row viewport.
        let mut tall_panes = HashMap::new();
        let mut ids = Vec::new();
        for i in 1..=6 {
            let id = format!("v{i}");
            tall_panes.insert(
                id.clone(),
                StatusEntry {
                    key: format!("pane:{id}"),
                    section: "pane".into(),
                    title: id.clone(),
                    session: "dev".into(),
                    hc_id: id.clone(),
                    ..Default::default()
                },
            );
            ids.push(id);
        }
        let mut tree = SplitNode::Leaf(ids[5].clone());
        for id in ids[..5].iter().rev() {
            tree = SplitNode::Branch {
                h: false,
                bias: 0.5,
                one: Box::new(SplitNode::Leaf(id.clone())),
                two: Box::new(tree),
            };
        }
        let tall_tabs = vec![TabInfo {
            panes: ids,
            active_hc_id: "v1".into(),
            splits: Some(tree),
        }];
        let p_tall = TileRenderParams {
            tabs: &tall_tabs,
            panes_by_hc: &tall_panes,
            session: "dev",
            detail_focus: true,
            reveal_focus: true,
            focus_idx: 5,
            scroll_y: 0,
            hover_key: "",
            hover_delete_key: None,
            highlight_hc_id: "",
            frame: 0,
        };
        let plan_tall = plan_tabs_tiles(area, &p_tall);
        assert!(!plan_tall.tiles[2].is_visible());
        assert!(plan_tall.tiles[3].is_visible() && plan_tall.tiles[4].is_visible() && plan_tall.tiles[5].is_visible());
        assert_eq!(plan_tall.tiles[5].rect.height, 3);
        assert_eq!(plan_tall.tiles[3].digit, Some(4));
        assert_eq!(plan_tall.tiles[4].digit, Some(5));
        assert_eq!(plan_tall.tiles[5].digit, Some(6));
    }
}
