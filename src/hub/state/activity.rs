use super::HubController;
use super::input::readline_input_request;
use crate::hub::activity::{ActivityState, build_activity_items};
use crate::hub::model::Mode;
use crate::protocol::HubAction;
use crate::terminal::{KeyCode, KeyEvent};
use ratatui::layout::Position;
use tui_input::{Input, InputRequest};

impl HubController {
    pub(super) fn reset_for_fresh_activity(&mut self) {
        self.hiding = false;
        self.anim_frame = 0;
        self.peek_scroll = 0;
        self.last_mouse_pos = None;
        self.mode = Mode::Activity(ActivityState::new());
        self.clear_toast();
        self.clear_hover();
    }

    pub fn exit_activity(&mut self) -> bool {
        let cleared = if let Mode::Activity(a) = &mut self.mode
            && !a.input.value().is_empty()
        {
            a.input = Input::default();
            true
        } else {
            false
        };
        if cleared {
            self.clear_hover();
            self.refresh_activity_items(true);
            return true;
        }
        self.run_action(HubAction::Back, "");
        false
    }

    pub(crate) fn refresh_activity_items(&mut self, reset_sel: bool) {
        let (query, prev_key) = match &self.mode {
            Mode::Activity(a) => (
                a.input.value().to_owned(),
                (!reset_sel)
                    .then(|| a.selected().map(|it| it.key.clone()))
                    .flatten(),
            ),
            _ => return,
        };
        let items =
            build_activity_items(&mut self.search_engine.borrow_mut(), &query, &self.snapshot);
        let Mode::Activity(a) = &mut self.mode else {
            return;
        };
        let new_sel = if reset_sel {
            0
        } else if let Some(ref k) = prev_key {
            items
                .iter()
                .position(|it| &it.key == k)
                .unwrap_or_else(|| a.sel_idx.min(items.len().saturating_sub(1)))
        } else {
            0
        };
        a.items = items;
        a.sel_idx = new_sel;
        if reset_sel {
            a.scroll = 0;
            a.reveal_selection = true;
        }
    }

    pub fn select_activity_index(&mut self, idx: usize) -> bool {
        let changed = {
            let Mode::Activity(a) = &mut self.mode else {
                return false;
            };
            if idx >= a.items.len() {
                return false;
            }
            let changed = a.sel_idx != idx;
            a.sel_idx = idx;
            a.reveal_selection = true;
            changed
        };
        if changed {
            self.clear_hover();
        }
        changed
    }

    pub fn move_activity(&mut self, delta: isize) -> bool {
        let next_idx = {
            let Mode::Activity(a) = &self.mode else {
                return false;
            };
            if a.items.is_empty() {
                return false;
            }
            (a.sel_idx as isize + delta).clamp(0, a.items.len() as isize - 1) as usize
        };
        self.select_activity_index(next_idx)
    }

    /// Jump across visible status sections (`Error <-> Blocked <-> Working <-> Done`).
    pub fn cycle_activity_group(&mut self, delta: isize) -> bool {
        let next_idx = {
            let Mode::Activity(a) = &self.mode else {
                return false;
            };
            if a.items.is_empty() {
                return false;
            }
            let mut group_starts = Vec::with_capacity(4);
            let mut last_group = None;
            for (idx, item) in a.items.iter().enumerate() {
                if last_group != Some(item.group) {
                    group_starts.push(idx);
                    last_group = Some(item.group);
                }
            }
            if group_starts.len() <= 1 {
                return false;
            }
            let sel = a.sel_idx.min(a.items.len() - 1);
            let cur_g = group_starts
                .partition_point(|&start| start <= sel)
                .saturating_sub(1);
            let next_g = (cur_g as isize + delta).rem_euclid(group_starts.len() as isize) as usize;
            group_starts[next_g]
        };
        self.select_activity_index(next_idx)
    }

    pub(super) fn edit_activity(&mut self, request: InputRequest) -> bool {
        let changed = {
            let Mode::Activity(a) = &mut self.mode else {
                return false;
            };
            a.input.handle(request).is_some()
        };
        if !changed {
            return false;
        }
        self.clear_hover();
        self.refresh_activity_items(true);
        true
    }

    pub fn activate_activity_selection(&mut self) -> bool {
        let entry = match &self.mode {
            Mode::Activity(a) => a.selected().map(|it| it.entry.clone()),
            _ => None,
        };
        let Some(entry) = entry else {
            return false;
        };
        self.activate_pane(&entry, "");
        false
    }

    pub fn peek_activity_selection(&mut self) -> bool {
        let hc_id = match &self.mode {
            Mode::Activity(a) => a
                .selected()
                .map(|it| it.entry.hc_id.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.peek_terminal(hc_id)
    }

    pub(super) fn handle_activity_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Escape => return self.exit_activity(),
            _ if !self.has_snapshot => return false,
            KeyCode::Enter => return self.activate_activity_selection(),
            KeyCode::Up => return self.move_activity(-1),
            KeyCode::Down => return self.move_activity(1),
            KeyCode::Tab if !ev.mods.has_non_shift() => return self.cycle_activity_group(1),
            KeyCode::BackTab if !ev.mods.has_non_shift() => return self.cycle_activity_group(-1),
            KeyCode::Char('k' | 'K' | 'p' | 'P') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_activity(-1);
            }
            KeyCode::Char('j' | 'J' | 'n' | 'N') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_activity(1);
            }
            KeyCode::Char('o' | 'O') if ev.mods.ctrl && !ev.mods.alt => {
                return self.peek_activity_selection();
            }
            KeyCode::PageUp => {
                let step = self.hit_map.activity_page_step.max(1) as isize;
                return self.move_activity(-step);
            }
            KeyCode::PageDown => {
                let step = self.hit_map.activity_page_step.max(1) as isize;
                return self.move_activity(step);
            }
            _ => {}
        }

        readline_input_request(ev, false).is_some_and(|r| self.edit_activity(r))
    }

    pub(super) fn step_activity_scroll(&mut self, up: bool) -> bool {
        let max_s = self.hit_map.activity_max_scroll;
        let Mode::Activity(a) = &mut self.mode else {
            return false;
        };
        let cur = a.scroll.min(max_s);
        let next = if up {
            cur.saturating_sub(1)
        } else {
            cur.saturating_add(1).min(max_s)
        };
        if next != a.scroll {
            a.scroll = next;
            a.reveal_selection = false;
            return true;
        }
        false
    }

    pub(super) fn handle_activity_click(&mut self, pos: Position, right: bool) -> bool {
        let hit = self.hit_map.hover_at(pos);
        if !right {
            if self.hit_map.toast_rect.is_some_and(|r| r.contains(pos)) {
                self.clear_toast();
                return true;
            }
            if hit.activity_clear {
                let cleared = if let Mode::Activity(a) = &mut self.mode
                    && !a.input.value().is_empty()
                {
                    a.input = Input::default();
                    true
                } else {
                    false
                };
                if cleared {
                    self.clear_hover();
                    self.refresh_activity_items(true);
                    return true;
                }
                return false;
            }
            if !hit.button.is_empty() {
                return match hit.button {
                    "ctrl+o" => self.peek_activity_selection(),
                    _ => false,
                };
            }
        }
        if !hit.activity_row.is_empty() {
            let found = match &self.mode {
                Mode::Activity(a) => a.items.iter().position(|it| it.key == hit.activity_row),
                _ => None,
            };
            let Some(idx) = found else {
                return false;
            };
            self.select_activity_index(idx);
            if right {
                return self.peek_activity_selection();
            }
            return self.activate_activity_selection();
        }
        false
    }
}
