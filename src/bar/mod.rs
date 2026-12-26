mod tab;
mod ui;

use crate::protocol::{
    BarAction, BarState, BarTab, BossMessage, HUB_VIEW_ACTIVITY, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS,
};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::{ANIM_CYCLE, ANIM_INTERVAL};
use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};
use ui::{is_animated, render_bar};

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);
const PENDING_MOVE_TTL: Duration = Duration::from_millis(150);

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabDrag {
    pub tab_id: i64,
    pub start_x: u16,
    pub active: bool,
}

#[derive(Debug, Clone)]
struct PendingMove {
    boss_order: Vec<i64>,
    deadline: Instant,
}

fn tab_order(tabs: &[BarTab]) -> Vec<i64> {
    tabs.iter().map(|tab| tab.tab_id).collect()
}

/// A tab being opened or closed invalidates the optimistic order.
fn apply_order(tabs: &mut [BarTab], order: &[i64]) -> bool {
    if tabs.len() != order.len() {
        return false;
    }
    let positions: HashMap<_, _> = order.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    if positions.len() != tabs.len() || !tabs.iter().all(|t| positions.contains_key(&t.tab_id)) {
        return false;
    }
    tabs.sort_unstable_by_key(|t| positions[&t.tab_id]);
    true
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
            TermEvent::MouseDrag { x, y, btn } => {
                if y < self.bar_rows {
                    self.handle_mouse_drag(x, btn, now);
                } else {
                    self.handle_mouse_leave();
                }
            }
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
        if let Some(pending) = self.pending_move.as_mut() {
            let expected = tab_order(&self.state.tabs);
            pending.boss_order = tab_order(&new_state.tabs);
            if now >= pending.deadline
                || pending.boss_order == expected
                || !apply_order(&mut new_state.tabs, &expected)
            {
                self.pending_move = None;
            }
        }
        // A drag can follow this message in the same poll batch, before
        // a repaint can supply geometry for the new tab order.
        if self
            .state
            .tabs
            .iter()
            .map(|t| t.tab_id)
            .ne(new_state.tabs.iter().map(|t| t.tab_id))
        {
            self.hits.clear();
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

    fn expire_move(&mut self, now: Instant) {
        if self
            .pending_move
            .as_ref()
            .is_some_and(|p| now >= p.deadline)
        {
            let pending = self.pending_move.take().unwrap();
            if apply_order(&mut self.state.tabs, &pending.boss_order) {
                self.hits.clear();
                self.dirty = true;
            }
        }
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
        if btn != MouseBtn::Left || self.hits.is_empty() {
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
            let pending = self.pending_move.get_or_insert_with(|| PendingMove {
                boss_order: tab_order(&self.state.tabs),
                deadline: now + PENDING_MOVE_TTL,
            });
            pending.deadline = now + PENDING_MOVE_TTL;
            move_tab_hits(&mut self.hits, &self.state.tabs, cur_idx, target_idx);
            let tab = self.state.tabs.remove(cur_idx);
            self.state.tabs.insert(target_idx, tab);
            self.outgoing.push(BarAction::MoveTab {
                tab_id: drag_tab_id,
                to_index: target_idx,
            });
            self.dirty = true;
        }
    }

    fn handle_mouse_click(&mut self, x: u16, y: u16, btn: MouseBtn, now: Instant) {
        if self.hits.is_empty() {
            return;
        }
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
                        view: HUB_VIEW_SEARCH,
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
                        view: HUB_VIEW_ACTIVITY,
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

    host.emit_action(&BarAction::BarReady)?;

    loop {
        if ctrl.dirty {
            let dragging = ctrl.dragging_tab_id();
            host.draw_frame(|f| {
                let area = f.area();
                ctrl.bar_rows = area.height.clamp(1, 2);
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
            if is_animated(&ctrl.state) {
                if next_anim.is_none() {
                    next_anim = Some(Instant::now() + ANIM_INTERVAL);
                }
            } else {
                next_anim = None;
            }
            ctrl.dirty = false;
        }

        // A rejected move need not generate another Boss frame, even on an idle bar.
        let timeout = next_anim
            .into_iter()
            .chain(ctrl.pending_move.as_ref().map(|m| m.deadline))
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let events = host.poll_events(timeout)?;

        if let Some(deadline) = next_anim
            && Instant::now() >= deadline
        {
            frame = (frame + 1) % ANIM_CYCLE;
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
        ctrl.expire_move(Instant::now());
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

/// Multiple drag events can arrive before the next render. Move the dragged
/// pill to the far edge of the target and slide the crossed pills into its
/// old slot, preserving their widths and the gap between pills.
fn move_tab_hits(hits: &mut [BarHit], tabs: &[BarTab], from: usize, to: usize) {
    let range = |idx: usize| tab_pill_range(hits, tabs[idx].tab_id);
    let neighbor = if from < to { from + 1 } else { from - 1 };
    let (Some((x0, x1)), Some((n0, n1)), Some((t0, t1))) =
        (range(from), range(neighbor), range(to))
    else {
        return;
    };
    let (crossed, drag_delta, shift) = if from < to {
        (
            n0..t1,
            i32::from(t1) - i32::from(x1),
            i32::from(x0) - i32::from(n0),
        )
    } else {
        (
            t0..n1,
            i32::from(t0) - i32::from(x0),
            i32::from(x1) - i32::from(n1),
        )
    };
    for hit in hits {
        if !matches!(hit.kind, HitKind::Tab | HitKind::Close) {
            continue;
        }
        let delta = if hit.tab_id == tabs[from].tab_id {
            drag_delta
        } else if crossed.contains(&hit.x0) {
            shift
        } else {
            continue;
        };
        hit.x0 = (i32::from(hit.x0) + delta) as u16;
        hit.x1 = (i32::from(hit.x1) + delta) as u16;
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
        let area = Rect::new(0, 0, 120, 2);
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
    fn consecutive_drag_hits_match_a_fresh_render_in_both_directions() {
        let mut ctrl = BarController::new();
        ctrl.state = make_tabs(&[(1, "a", true), (2, "long title", false), (3, "end", false)]);
        render_into_ctrl(&mut ctrl);
        for (from, to) in [(0, 2), (2, 0), (0, 1), (1, 0)] {
            move_tab_hits(&mut ctrl.hits, &ctrl.state.tabs, from, to);
            let tab = ctrl.state.tabs.remove(from);
            ctrl.state.tabs.insert(to, tab);
            let mut repacked = ctrl.hits.clone();
            repacked.sort_by_key(|hit| hit.x0);
            render_into_ctrl(&mut ctrl);
            assert_eq!(repacked, ctrl.hits);
        }
    }

    #[test]
    fn stale_drag_geometry_is_discarded_on_authoritative_reorder() {
        for boss_refresh in [false, true] {
            let start = Instant::now();
            let mut ctrl = BarController::new();
            ctrl.state = make_tabs(&[
                (1, "long enough terminal title", true),
                (2, "x", false),
                (3, "x", false),
            ]);
            let wide = &mut ctrl.state.tabs[0];
            wide.status = "working".into();
            wide.status_count = 2;
            wide.progress = Some(55);
            wide.group_ids = vec![1, 2];
            let original = ctrl.state.clone();
            let render = |ctrl: &mut BarController| {
                let area = Rect::new(0, 0, 71, 2);
                ctrl.hits = render_bar(
                    &mut Buffer::empty(area),
                    area,
                    &ctrl.state,
                    ctrl.hover,
                    ctrl.dragging_tab_id(),
                    0,
                );
            };
            render(&mut ctrl);
            let press = tab_pill_range(&ctrl.hits, 1).unwrap().0;
            let drag = tab_pill_range(&ctrl.hits, 2).unwrap().1;
            ctrl.handle_mouse_click(press, 0, MouseBtn::Left, start);
            ctrl.handle_mouse_drag(drag, MouseBtn::Left, start);
            assert_eq!(tab_ids(&ctrl), [2, 1, 3]);
            ctrl.take_actions();
            render(&mut ctrl);
            let deadline = start + PENDING_MOVE_TTL;
            if boss_refresh {
                ctrl.apply_boss_state(original, deadline);
            } else {
                ctrl.expire_move(deadline);
            }
            // Another event can arrive in the same batch before any repaint.
            ctrl.handle_mouse_drag(drag, MouseBtn::Left, deadline);
            assert_eq!(tab_ids(&ctrl), [1, 2, 3]);
            assert!(ctrl.take_actions().is_empty());
            assert!(ctrl.hits.is_empty());
            render(&mut ctrl);
            ctrl.handle_mouse_drag(drag, MouseBtn::Left, deadline);
            assert_eq!(tab_ids(&ctrl), [2, 1, 3]);
        }
    }

    #[test]
    fn unconfirmed_drag_rolls_back_on_idle_timeout_without_losing_fresh_metadata() {
        let now = Instant::now();
        let mut ctrl = BarController::new();
        ctrl.state = make_tabs(&[(1, "alpha", true), (2, "beta", false)]);
        render_into_ctrl(&mut ctrl);
        let start = tab_pill_range(&ctrl.hits, 1).unwrap().0;
        let end = tab_pill_range(&ctrl.hits, 2).unwrap().1;
        ctrl.handle_mouse_click(start, 0, MouseBtn::Left, now);
        ctrl.handle_mouse_drag(end, MouseBtn::Left, now);
        ctrl.handle_mouse_up(end, 0, MouseBtn::Left);
        ctrl.apply_boss_state(make_tabs(&[(1, "updated", true), (2, "beta", false)]), now);
        assert_eq!(tab_ids(&ctrl), vec![2, 1]);
        ctrl.dirty = false;
        ctrl.expire_move(now + PENDING_MOVE_TTL);
        assert!(ctrl.dirty);
        assert_eq!(tab_ids(&ctrl), vec![1, 2]);
        assert_eq!(ctrl.state.tabs[0].title, "updated");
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

        // Hover on row 0 (top cap) and click on row 1 (text row) both hit tab 2.
        ctrl.handle_event(TermEvent::MouseMove { x: x2_0 + 1, y: 0 }, t0);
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
