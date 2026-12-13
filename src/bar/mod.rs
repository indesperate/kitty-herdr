pub mod ui;

use crate::bar::ui::{BarHit, BarHover, HitKind, is_animated, render_bar, render_bar_osc66};
use crate::protocol::{
    BarAction, BarState, BarTab, BossMessage, HUB_VIEW_INBOX, HUB_VIEW_SESSIONS,
};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

const ANIM_INTERVAL: Duration = Duration::from_millis(33);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);
const PENDING_MOVE_TTL: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabDrag {
    pub tab_id: i64,
    pub start_x: u16,
    pub active: bool,
}

#[derive(Debug, Clone)]
struct PendingMove {
    expected_order: Vec<i64>,
    at: Instant,
}

#[derive(Debug, Default)]
pub struct BarController {
    pub state: BarState,
    pub hover: BarHover,
    pub hits: Vec<BarHit>,
    pub bar_rows: u16,
    pub drag: Option<TabDrag>,
    pending_move: Option<PendingMove>,
    last_empty_click: Option<Instant>,
    pub pointer_hand: bool,
    pub dirty: bool,
    outgoing: Vec<BarAction>,
}

impl BarController {
    pub fn new() -> Self {
        Self {
            bar_rows: 2,
            dirty: true,
            ..Self::default()
        }
    }

    pub fn dragging_tab_id(&self) -> Option<i64> {
        self.drag.filter(|d| d.active).map(|d| d.tab_id)
    }

    pub fn take_actions(&mut self) -> Vec<BarAction> {
        std::mem::take(&mut self.outgoing)
    }

    /// Process a single terminal event; returns `true` if the bar loop should exit.
    pub fn handle_event(&mut self, ev: TermEvent, now: Instant) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return true,
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => {
                if let BossMessage::Bar(new_state) = *msg {
                    self.apply_boss_state(new_state, now);
                }
            }
            TermEvent::MouseLeave => self.handle_mouse_leave(),
            TermEvent::MouseMove { x, y } => self.handle_mouse_move(x, y),
            TermEvent::MouseDrag { x, btn, .. } => self.handle_mouse_drag(x, btn, now),
            TermEvent::MouseUp { x, y, btn } => self.handle_mouse_up(x, y, btn),
            TermEvent::MouseWheel { up, .. } => {
                self.outgoing.push(BarAction::CycleTab {
                    delta: if up { -1 } else { 1 },
                });
            }
            TermEvent::MouseClick { x, y, btn } => self.handle_mouse_click(x, y, btn, now),
            TermEvent::Key(_) | TermEvent::Text { .. } => {}
        }
        false
    }

    fn apply_boss_state(&mut self, mut new_state: BarState, now: Instant) {
        if let Some(pending) = self.pending_move.as_ref() {
            let matches_expected = new_state.tabs.len() == pending.expected_order.len()
                && new_state
                    .tabs
                    .iter()
                    .zip(&pending.expected_order)
                    .all(|(t, &id)| t.tab_id == id);
            if matches_expected || now.saturating_duration_since(pending.at) >= PENDING_MOVE_TTL {
                self.pending_move = None;
            } else {
                let same_set = new_state.tabs.len() == pending.expected_order.len()
                    && pending
                        .expected_order
                        .iter()
                        .all(|&id| new_state.tabs.iter().any(|t| t.tab_id == id));
                if same_set {
                    let mut by_id: HashMap<i64, BarTab> =
                        new_state.tabs.into_iter().map(|t| (t.tab_id, t)).collect();
                    if by_id.len() == pending.expected_order.len() {
                        new_state.tabs = pending
                            .expected_order
                            .iter()
                            .filter_map(|id| by_id.remove(id))
                            .collect();
                    } else {
                        new_state.tabs = by_id.into_values().collect();
                        self.pending_move = None;
                    }
                } else {
                    self.pending_move = None;
                }
            }
        }

        self.state = new_state;

        if let Some(d) = self.drag
            && (self.state.tabs.len() <= 1 || !self.state.tabs.iter().any(|t| t.tab_id == d.tab_id))
        {
            self.drag = None;
        }

        if self.dragging_tab_id().is_some() {
            self.hover = BarHover::default();
            self.pointer_hand = true;
        } else if matches!(self.hover.kind, Some(HitKind::Tab | HitKind::Close)) {
            if !self
                .state
                .tabs
                .iter()
                .any(|t| t.tab_id == self.hover.tab_id)
            {
                self.hover = BarHover::default();
                self.pointer_hand = false;
            } else if self.hover.kind == Some(HitKind::Close) && self.state.tabs.len() <= 1 {
                self.hover.kind = Some(HitKind::Tab);
            }
        }

        self.dirty = true;
    }

    fn clear_drag(&mut self) {
        if let Some(d) = self.drag.take()
            && d.active
        {
            self.dirty = true;
        }
    }

    fn update_hover(&mut self, x: u16, y: u16) {
        let hit = hit_at(&self.hits, x, y, self.bar_rows);
        let next_hover = match hit {
            Some(h) => BarHover {
                kind: Some(h.kind),
                tab_id: h.tab_id,
            },
            None => BarHover::default(),
        };
        self.pointer_hand = hit.is_some();
        if next_hover != self.hover {
            self.hover = next_hover;
            self.dirty = true;
        }
    }

    fn handle_mouse_leave(&mut self) {
        self.clear_drag();
        if self.hover.kind.is_some() {
            self.hover = BarHover::default();
            self.dirty = true;
        }
        self.pointer_hand = false;
    }

    fn handle_mouse_move(&mut self, x: u16, y: u16) {
        self.clear_drag();
        self.update_hover(x, y);
    }

    fn handle_mouse_up(&mut self, x: u16, y: u16, btn: MouseBtn) {
        if btn != MouseBtn::Left {
            return;
        }
        let had_drag = self.drag.take();
        if let Some(d) = had_drag {
            if d.active {
                self.dirty = true;
            }
            self.update_hover(x, y);
        }
    }

    fn handle_mouse_drag(&mut self, x: u16, btn: MouseBtn, now: Instant) {
        if btn != MouseBtn::Left {
            return;
        }
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if !drag.active {
            if x.abs_diff(drag.start_x) < 1 {
                return;
            }
            drag.active = true;
            self.dirty = true;
        }
        let drag_tab_id = drag.tab_id;

        if self.hover.kind.is_some() {
            self.hover = BarHover::default();
            self.dirty = true;
        }
        self.pointer_hand = true;

        let Some(cur_idx) = self.state.tabs.iter().position(|t| t.tab_id == drag_tab_id) else {
            self.drag = None;
            self.dirty = true;
            return;
        };
        if self.state.tabs.len() <= 1 {
            self.drag = None;
            self.dirty = true;
            return;
        }

        let target_idx = drag_target_index(&self.state.tabs, &self.hits, cur_idx, x);
        if target_idx != cur_idx {
            let tab = self.state.tabs.remove(cur_idx);
            self.state.tabs.insert(target_idx, tab);
            repack_tab_hits(&mut self.hits, &self.state.tabs);
            let expected_order = self.state.tabs.iter().map(|t| t.tab_id).collect();
            self.pending_move = Some(PendingMove {
                expected_order,
                at: now,
            });
            self.outgoing.push(BarAction::MoveTab {
                tab_id: drag_tab_id,
                to_index: target_idx,
            });
            self.dirty = true;
        }
    }

    fn handle_mouse_click(&mut self, x: u16, y: u16, btn: MouseBtn, now: Instant) {
        let hit = hit_at(&self.hits, x, y, self.bar_rows);
        let Some(h) = hit else {
            self.clear_drag();
            if btn == MouseBtn::Left {
                if self
                    .last_empty_click
                    .is_some_and(|t| now.saturating_duration_since(t) <= DOUBLE_CLICK_WINDOW)
                {
                    self.last_empty_click = None;
                    self.outgoing.push(BarAction::NewTab);
                } else {
                    self.last_empty_click = Some(now);
                }
            }
            return;
        };
        self.last_empty_click = None;
        match h.kind {
            HitKind::Session => {
                self.clear_drag();
                match btn {
                    MouseBtn::Right => self.outgoing.push(BarAction::ToggleHub {
                        view: HUB_VIEW_INBOX,
                    }),
                    MouseBtn::Left => self.outgoing.push(BarAction::ToggleHub {
                        view: HUB_VIEW_SESSIONS,
                    }),
                    _ => {}
                }
            }
            HitKind::Alerts => {
                self.clear_drag();
                if matches!(btn, MouseBtn::Left | MouseBtn::Right) {
                    self.outgoing.push(BarAction::ToggleHub {
                        view: HUB_VIEW_INBOX,
                    });
                }
            }
            HitKind::NewTab => {
                self.clear_drag();
                if btn == MouseBtn::Left {
                    self.outgoing.push(BarAction::NewTab);
                }
            }
            HitKind::Close => {
                self.clear_drag();
                if matches!(btn, MouseBtn::Left | MouseBtn::Middle) {
                    self.outgoing.push(BarAction::CloseTab { tab_id: h.tab_id });
                }
            }
            HitKind::Tab => match btn {
                MouseBtn::Middle => {
                    self.clear_drag();
                    self.outgoing.push(BarAction::CloseTab { tab_id: h.tab_id });
                }
                MouseBtn::Left => {
                    self.outgoing.push(BarAction::FocusTab { tab_id: h.tab_id });
                    if self.state.tabs.len() > 1 {
                        self.drag = Some(TabDrag {
                            tab_id: h.tab_id,
                            start_x: x,
                            active: false,
                        });
                    } else {
                        self.clear_drag();
                    }
                }
                _ => self.clear_drag(),
            },
        }
    }
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = BarController::new();
    let mut frame: usize = 0;
    let mut next_anim: Option<Instant> = None;
    let mut osc66_buf = String::with_capacity(2048);
    let mut prev_osc66 = false;

    host.emit_action(&BarAction::BarReady)?;

    loop {
        if ctrl.dirty {
            let dragging = ctrl.dragging_tab_id();
            ctrl.bar_rows = host.geom.rows.clamp(1, 2);
            if host.geom.rows >= 2 {
                ctrl.hits = render_bar_osc66(
                    &mut osc66_buf,
                    host.geom.cols,
                    &ctrl.state,
                    ctrl.hover,
                    dragging,
                    frame,
                );
                host.write_raw_frame(osc66_buf.as_bytes())?;
                prev_osc66 = true;
            } else {
                if prev_osc66 {
                    host.terminal.clear()?;
                    prev_osc66 = false;
                }
                host.draw_frame(|f| {
                    let area = f.area();
                    ctrl.hits = render_bar(
                        f.buffer_mut(),
                        area,
                        &ctrl.state,
                        ctrl.hover,
                        dragging,
                        frame,
                    );
                    None
                })?;
            }
            if is_animated(&ctrl.state) {
                if next_anim.is_none() {
                    next_anim = Some(Instant::now() + ANIM_INTERVAL);
                }
            } else {
                next_anim = None;
            }
            ctrl.dirty = false;
        }

        let timeout = next_anim.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let events = host.poll_events(timeout)?;

        if let Some(deadline) = next_anim
            && Instant::now() >= deadline
        {
            frame = (frame + 1) % 1260;
            next_anim = Some(Instant::now() + ANIM_INTERVAL);
            ctrl.dirty = true;
        }

        for ev in events {
            let quit = ctrl.handle_event(ev, Instant::now());
            host.set_pointer_hand(ctrl.pointer_hand)?;
            for act in ctrl.take_actions() {
                host.emit_action(&act)?;
            }
            if quit {
                return Ok(());
            }
        }
    }
}

fn hit_at(hits: &[BarHit], x: u16, y: u16, bar_rows: u16) -> Option<BarHit> {
    if y >= bar_rows.max(1) {
        return None;
    }
    hits.iter().copied().find(|h| x >= h.x0 && x < h.x1)
}

/// Compute a tab's full pill horizontal interval `[x0, x1)` by merging its `Tab` and `Close` hits.
pub(crate) fn tab_pill_range(hits: &[BarHit], tab_id: i64) -> Option<(u16, u16)> {
    let mut range: Option<(u16, u16)> = None;
    for h in hits {
        if matches!(h.kind, HitKind::Tab | HitKind::Close) && h.tab_id == tab_id {
            range = Some(match range {
                Some((x0, x1)) => (x0.min(h.x0), x1.max(h.x1)),
                None => (h.x0, h.x1),
            });
        }
    }
    range
}

fn drag_target_index(tabs: &[BarTab], hits: &[BarHit], cur_idx: usize, x: u16) -> usize {
    let mut target_idx = cur_idx;
    while target_idx + 1 < tabs.len() {
        let next_id = tabs[target_idx + 1].tab_id;
        let Some((nx0, nx1)) = tab_pill_range(hits, next_id) else {
            break;
        };
        let next_mid = nx0 + (nx1 - nx0) / 2;
        if x >= next_mid {
            target_idx += 1;
        } else {
            break;
        }
    }
    if target_idx == cur_idx {
        while target_idx > 0 {
            let prev_id = tabs[target_idx - 1].tab_id;
            let Some((px0, px1)) = tab_pill_range(hits, prev_id) else {
                break;
            };
            let prev_mid = px0 + (px1 - px0) / 2;
            if x < prev_mid {
                target_idx -= 1;
            } else {
                break;
            }
        }
    }
    target_idx
}

/// Keep cached tab hit coordinates aligned with `tabs` after an optimistic swap within an event batch.
fn repack_tab_hits(hits: &mut [BarHit], tabs: &[BarTab]) {
    let mut old_pills: Vec<(i64, u16, u16)> = tabs
        .iter()
        .filter_map(|t| tab_pill_range(hits, t.tab_id).map(|(x0, x1)| (t.tab_id, x0, x1)))
        .collect();
    if old_pills.len() < 2 {
        return;
    }
    old_pills.sort_by_key(|&(_, x0, _)| x0);
    let start_x = old_pills[0].1;
    let gap = old_pills[1].1.saturating_sub(old_pills[0].2);

    let ranges: HashMap<i64, (u16, u16)> = old_pills
        .into_iter()
        .map(|(id, x0, x1)| (id, (x0, x1)))
        .collect();

    let mut deltas: HashMap<i64, i32> = HashMap::with_capacity(tabs.len());
    let mut cursor = start_x;
    for t in tabs {
        if let Some(&(old_x0, old_x1)) = ranges.get(&t.tab_id) {
            let width = old_x1.saturating_sub(old_x0);
            deltas.insert(t.tab_id, cursor as i32 - old_x0 as i32);
            cursor = cursor.saturating_add(width).saturating_add(gap);
        }
    }

    for h in hits.iter_mut() {
        if matches!(h.kind, HitKind::Tab | HitKind::Close)
            && let Some(&delta) = deltas.get(&h.tab_id)
        {
            h.x0 = (h.x0 as i32 + delta).max(0) as u16;
            h.x1 = (h.x1 as i32 + delta).max(0) as u16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};

    fn make_tabs(specs: &[(i64, &str, bool)]) -> BarState {
        BarState {
            session: "dev".into(),
            tabs: specs
                .iter()
                .map(|&(id, title, active)| BarTab {
                    tab_id: id,
                    title: title.into(),
                    active,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn render_into_ctrl(ctrl: &mut BarController) {
        let area = Rect::new(0, 0, 120, 1);
        let mut buf = Buffer::empty(area);
        ctrl.hits = render_bar(
            &mut buf,
            area,
            &ctrl.state,
            ctrl.hover,
            ctrl.dragging_tab_id(),
            0,
        );
        ctrl.dirty = false;
    }

    fn tab_ids(ctrl: &BarController) -> Vec<i64> {
        ctrl.state.tabs.iter().map(|t| t.tab_id).collect()
    }

    #[test]
    fn drag_activation_threshold_and_single_tab_guard() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();

        // Single tab: clicking focuses but does not arm drag.
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[(1, "one", true)])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);
        let tab1_x = tab_pill_range(&ctrl.hits, 1).unwrap().0 + 1;
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: tab1_x,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(ctrl.take_actions(), vec![BarAction::FocusTab { tab_id: 1 }]);
        assert!(ctrl.drag.is_none());

        // Multiple tabs: click arms drag inactive; 0-cell drag stays inactive; >=1 cell activates.
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "one", true),
                (2, "two", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);
        let tab1_x = tab_pill_range(&ctrl.hits, 1).unwrap().0 + 1;
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: tab1_x,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(ctrl.take_actions(), vec![BarAction::FocusTab { tab_id: 1 }]);
        assert_eq!(
            ctrl.drag,
            Some(TabDrag {
                tab_id: 1,
                start_x: tab1_x,
                active: false,
            })
        );
        assert_eq!(ctrl.dragging_tab_id(), None);

        // Same-cell drag does not activate.
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: tab1_x,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(ctrl.dragging_tab_id(), None);
        assert!(!ctrl.dirty);

        // 1-cell movement activates drag.
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: tab1_x + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(ctrl.dragging_tab_id(), Some(1));
        assert!(ctrl.dirty);
        assert!(ctrl.take_actions().is_empty());
    }

    #[test]
    fn close_button_click_does_not_arm_drag() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "alpha", true),
                (2, "beta", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);

        let close_hit = ctrl
            .hits
            .iter()
            .find(|h| h.kind == HitKind::Close && h.tab_id == 1)
            .copied()
            .unwrap();
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: close_hit.x0,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert!(ctrl.drag.is_none());
        assert_eq!(ctrl.take_actions(), vec![BarAction::CloseTab { tab_id: 1 }]);
    }

    #[test]
    fn drag_right_and_left_across_midpoints_emits_move_tab_and_reorders_optimistically() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (10, "alpha", true),
                (20, "beta", false),
                (30, "gamma", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);

        let (x10_0, _) = tab_pill_range(&ctrl.hits, 10).unwrap();
        let (x20_0, x20_1) = tab_pill_range(&ctrl.hits, 20).unwrap();
        let (x30_0, x30_1) = tab_pill_range(&ctrl.hits, 30).unwrap();
        let mid20 = x20_0 + (x20_1 - x20_0) / 2;
        let mid30 = x30_0 + (x30_1 - x30_0) / 2;

        // Click tab 10 to arm drag.
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x10_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        let _ = ctrl.take_actions();

        // Drag just before tab 20's midpoint: active but no swap yet.
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid20 - 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![10, 20, 30]);
        assert!(ctrl.take_actions().is_empty());

        // Cross tab 20's midpoint -> optimistic swap to index 1 + move_tab payload.
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid20,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![20, 10, 30]);
        assert_eq!(
            ctrl.take_actions(),
            vec![BarAction::MoveTab {
                tab_id: 10,
                to_index: 1,
            }]
        );
        assert!(ctrl.dirty);

        // Even before re-rendering, dragging past tab 30's midpoint moves tab 10 to index 2!
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid30 + 5,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![20, 30, 10]);
        assert_eq!(
            ctrl.take_actions(),
            vec![BarAction::MoveTab {
                tab_id: 10,
                to_index: 2,
            }]
        );

        // Re-render and drag left all the way past tab 20's midpoint back to index 0.
        render_into_ctrl(&mut ctrl);
        let (x20_new0, x20_new1) = tab_pill_range(&ctrl.hits, 20).unwrap();
        let mid20_new = x20_new0 + (x20_new1 - x20_new0) / 2;
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid20_new - 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![10, 20, 30]);
        assert_eq!(
            ctrl.take_actions(),
            vec![BarAction::MoveTab {
                tab_id: 10,
                to_index: 0,
            }]
        );
    }

    #[test]
    fn mouse_up_mouse_leave_and_right_click_cancel_drag() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "one", true),
                (2, "two", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);
        let (x1_0, _) = tab_pill_range(&ctrl.hits, 1).unwrap();

        // Start active drag, then MouseUp clears drag and marks dirty.
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: x1_0 + 2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.dirty = false;
        ctrl.handle_event(
            TermEvent::MouseUp {
                x: x1_0 + 2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert!(ctrl.drag.is_none());
        assert!(ctrl.dirty);
        assert_eq!(ctrl.hover.kind, Some(HitKind::Tab));
        assert_eq!(ctrl.hover.tab_id, 1);

        // Start active drag, then MouseLeave clears drag + hover + pointer.
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: x1_0 + 2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.dirty = false;
        ctrl.handle_event(TermEvent::MouseLeave, t0);
        assert!(ctrl.drag.is_none());
        assert!(ctrl.dirty);
        assert!(!ctrl.pointer_hand);

        // Start active drag, then Right click cancels drag.
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: x1_0 + 2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.dirty = false;
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 2,
                y: 0,
                btn: MouseBtn::Right,
            },
            t0,
        );
        assert!(ctrl.drag.is_none());
        assert!(ctrl.dirty);
    }

    #[test]
    fn anti_flicker_preserves_optimistic_order_until_boss_echoes_or_ttl_expires() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "alpha", true),
                (2, "beta", false),
                (3, "gamma", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);

        let (x1_0, _) = tab_pill_range(&ctrl.hits, 1).unwrap();
        let (x2_0, x2_1) = tab_pill_range(&ctrl.hits, 2).unwrap();
        let mid2 = x2_0 + (x2_1 - x2_0) / 2;

        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1, 3]);
        assert_eq!(ctrl.dragging_tab_id(), Some(1));

        // Stale pre-move Boss state arrives 20ms later with updated notice -> no flicker,
        // keeps optimistic order [2, 1, 3], keeps drag alive, adopts fresh status_notice!
        let mut stale = make_tabs(&[
            (1, "alpha-updated", true),
            (2, "beta", false),
            (3, "gamma", false),
        ]);
        stale.status_notice = "↑ Sending file…".into();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(stale))),
            t0 + Duration::from_millis(20),
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1, 3]);
        assert_eq!(ctrl.state.tabs[1].title, "alpha-updated");
        assert_eq!(ctrl.state.status_notice, "↑ Sending file…");
        assert_eq!(ctrl.dragging_tab_id(), Some(1));

        // Boss echoes confirmed order [2, 1, 3] -> clears pending_move, drag stays alive.
        let echoed = make_tabs(&[
            (2, "beta", false),
            (1, "alpha-updated", true),
            (3, "gamma", false),
        ]);
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(echoed))),
            t0 + Duration::from_millis(35),
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1, 3]);
        assert!(ctrl.pending_move.is_none());
        assert_eq!(ctrl.dragging_tab_id(), Some(1));

        // Now test TTL expiration: move 1 to index 2, then wait > 150ms for stale Boss state.
        render_into_ctrl(&mut ctrl);
        let (x3_0, x3_1) = tab_pill_range(&ctrl.hits, 3).unwrap();
        let mid3 = x3_0 + (x3_1 - x3_0) / 2;
        let t1 = t0 + Duration::from_millis(40);
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid3,
                y: 0,
                btn: MouseBtn::Left,
            },
            t1,
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 3, 1]);

        let authoritative =
            make_tabs(&[(2, "beta", false), (1, "alpha", true), (3, "gamma", false)]);
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(authoritative))),
            t1 + PENDING_MOVE_TTL + Duration::from_millis(10),
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1, 3]);
        assert!(ctrl.pending_move.is_none());
    }

    #[test]
    fn asymmetric_tab_widths_and_mid_drag_tab_removal_are_stable() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "sh", true),
                (2, "very-long-workspace-title", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);

        let (x1_0, _) = tab_pill_range(&ctrl.hits, 1).unwrap();
        let (x2_0, x2_1) = tab_pill_range(&ctrl.hits, 2).unwrap();
        let mid2 = x2_0 + (x2_1 - x2_0) / 2;

        // Pre-populate hover on another tab's close button to ensure active drag clears it.
        ctrl.hover = BarHover {
            kind: Some(HitKind::Close),
            tab_id: 2,
        };
        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x1_0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        let _ = ctrl.take_actions();

        // Cross wide tab's midpoint -> swaps to [2, 1] and clears hover.
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid2,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1]);
        assert_eq!(ctrl.hover, BarHover::default());
        assert_eq!(
            ctrl.take_actions(),
            vec![BarAction::MoveTab {
                tab_id: 1,
                to_index: 1,
            }]
        );

        // Micro-jitter 1 cell left at mid2 - 1 must NOT oscillate back to [1, 2]!
        ctrl.handle_event(
            TermEvent::MouseDrag {
                x: mid2 - 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(tab_ids(&ctrl), vec![2, 1]);
        assert!(ctrl.take_actions().is_empty());

        // If Boss removes the dragged tab mid-drag, drag state clears cleanly.
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[(
                2,
                "very-long-workspace-title",
                true,
            )])))),
            t0 + Duration::from_millis(10),
        );
        assert!(ctrl.drag.is_none());
        assert_eq!(tab_ids(&ctrl), vec![2]);
    }

    #[test]
    fn two_row_bar_hits_both_rows_and_ignores_out_of_bounds() {
        let t0 = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.handle_event(
            TermEvent::Boss(Box::new(BossMessage::Bar(make_tabs(&[
                (1, "alpha", true),
                (2, "beta", false),
            ])))),
            t0,
        );
        render_into_ctrl(&mut ctrl);
        assert_eq!(ctrl.bar_rows, 2);

        let (x2_0, _) = tab_pill_range(&ctrl.hits, 2).unwrap();

        // Hover and click on row 1 (bottom half of 2-row pill) hit tab 2 just like row 0.
        ctrl.handle_event(TermEvent::MouseMove { x: x2_0 + 1, y: 1 }, t0);
        assert_eq!(ctrl.hover.kind, Some(HitKind::Tab));
        assert_eq!(ctrl.hover.tab_id, 2);
        assert!(ctrl.pointer_hand);

        ctrl.handle_event(
            TermEvent::MouseClick {
                x: x2_0 + 1,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(ctrl.take_actions(), vec![BarAction::FocusTab { tab_id: 2 }]);

        // Row 2 is outside a 2-row dock and clears hover.
        ctrl.handle_event(TermEvent::MouseMove { x: x2_0 + 1, y: 2 }, t0);
        assert_eq!(ctrl.hover, BarHover::default());
        assert!(!ctrl.pointer_hand);
    }
}
