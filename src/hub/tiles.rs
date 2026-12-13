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
    pub is_active: bool,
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

fn block_height(units: u16, unit_h: u16) -> u16 {
    if unit_h == 2 {
        units.saturating_mul(3).saturating_sub(1)
    } else {
        units.saturating_mul(unit_h)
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
            T::render_spans(buf, r.x, sy, r.width, vec![edge], Some(bg), None);
            continue;
        }

        let mut left = T::card_gutter(
            tile.digit,
            is_sel,
            is_hovered,
            detail_focus,
            bg,
            None,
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
        T::render_spans(buf, r.x, sy, r.width, left, Some(bg), None);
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

/// Return pane `hc_id`s in the exact sequential tile order used by `render_tabs_tiles`.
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
    pub focus_idx: usize,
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
pub struct TileRenderOutput {
    pub tiles: Vec<Tile>,
    pub delete_hits: Vec<TileDeleteHit>,
}

/// Renders tab split tiles into `area`.
pub fn render_tabs_tiles(
    buf: &mut Buffer,
    area: Rect,
    params: &TileRenderParams<'_>,
) -> TileRenderOutput {
    if area.width < MIN_TILE_W || area.height == 0 || params.tabs.is_empty() {
        return TileRenderOutput::default();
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
        return TileRenderOutput::default();
    }

    let sep_rows = (prepared.len() as u16).saturating_sub(1);
    let mut unit_h = 1u16;
    for cand in [3u16, 2, 1] {
        let need: u16 = prepared
            .iter()
            .map(|(_, _, u)| block_height(*u, cand))
            .sum::<u16>()
            + sep_rows;
        if need <= area.height {
            unit_h = cand;
            break;
        }
    }
    let use_caps = unit_h == 3;

    let mut tiles: Vec<Tile> = Vec::new();
    let mut delete_hits: Vec<TileDeleteHit> = Vec::new();
    let mut seq = 0usize;
    let mut cur_y = 0u16;
    let total_tabs = prepared.len();

    for (idx, (tab, tree, units)) in prepared.into_iter().enumerate() {
        if cur_y >= area.height {
            break;
        }
        if idx > 0 {
            if cur_y + 2 > area.height {
                break;
            }
            T::render_spans(
                buf,
                area.x,
                area.y + cur_y,
                area.width,
                vec![T::span_fg("─".repeat(area.width as usize), T::SURFACE0)],
                None,
                None,
            );
            cur_y += 1;
        }

        let want_h = block_height(units, unit_h);
        let remaining_tabs = (total_tabs - idx - 1) as u16;
        let max_h = area
            .height
            .saturating_sub(cur_y + remaining_tabs * 2)
            .max(1);
        let block_h = want_h.min(max_h).max(1);

        let mut rects: Vec<(String, Rect)> = Vec::new();
        layout_tree(
            &tree,
            Rect::new(area.x, area.y + cur_y, area.width, block_h),
            &mut rects,
            use_caps,
        );

        for (hc_id, rect) in rects {
            let Some(pane) = params.panes_by_hc.get(&hc_id) else {
                continue;
            };
            let ti = seq;
            seq += 1;
            let tile = Tile {
                key: pane.key.clone(),
                entry: pane.clone(),
                session: params.session.to_owned(),
                digit: if seq <= 9 { Some(seq) } else { None },
                rect,
                is_active: hc_id == tab.active_hc_id,
            };
            let is_focused = params.detail_focus && ti == params.focus_idx;
            let is_hovered = tile.key == params.hover_key;
            let delete_hovered = params.hover_delete_key == Some(tile.key.as_str());
            let is_current =
                !params.highlight_hc_id.is_empty() && tile.entry.hc_id == params.highlight_hc_id;
            if let Some((y, x0, x1)) = draw_tile(
                buf,
                &tile,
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
            tiles.push(tile);
        }
        cur_y += block_h;
    }

    TileRenderOutput {
        tiles,
        delete_hits,
    }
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
    let (cx0, cy0, cx1, cy1) = (
        cur.rect.x as f64,
        cur.rect.y as f64,
        cur.rect.right() as f64,
        cur.rect.bottom() as f64,
    );
    let cy = (cy0 + cy1) / 2.0;

    let mut best: Option<(usize, f64)> = None;
    for (idx, t) in tiles.iter().enumerate() {
        if idx == cur_idx {
            continue;
        }
        let (tx0, ty0, tx1, ty1) = (
            t.rect.x as f64,
            t.rect.y as f64,
            t.rect.right() as f64,
            t.rect.bottom() as f64,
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
}
