use super::HubController;
use super::input::readline_input_request;
use crate::hub::model::{MACHINE_LOCAL, Mode, SearchState};
use crate::hub::search::SearchTarget;
use crate::protocol::HubAction;
use crate::session::{display_session, unused_session_name};
use crate::terminal::{KeyCode, KeyEvent};
use ratatui::layout::Position;
use tui_input::{Input, InputRequest};

impl HubController {
    pub(super) fn reset_for_fresh_search(&mut self) {
        self.hiding = false;
        self.anim_frame = 0;
        self.peek_scroll = 0;
        self.last_mouse_pos = None;
        let target_machine = self.current_os_machine();
        self.mode = Mode::Search(SearchState::new(target_machine));
        self.clear_toast();
        self.clear_hover();
    }

    pub fn exit_search(&mut self) -> bool {
        let cleared = if let Mode::Search(s) = &mut self.mode
            && !s.input.value().is_empty()
        {
            s.input = Input::default();
            true
        } else {
            false
        };
        if cleared {
            self.clear_hover();
            self.refresh_search_results(true);
            return true;
        }
        self.run_action(HubAction::Back, "");
        false
    }

    pub(crate) fn refresh_search_results(&mut self, reset_sel: bool) {
        let (query, target_machine, prev_key) = match &self.mode {
            Mode::Search(s) => (
                s.input.value().to_owned(),
                s.target_machine.clone(),
                (!reset_sel)
                    .then(|| s.selected().map(|it| it.key.clone()))
                    .flatten(),
            ),
            _ => return,
        };
        let online_target = if self
            .machines
            .iter()
            .any(|m| m.key == target_machine && m.state == "connected")
        {
            target_machine
        } else {
            self.machines
                .iter()
                .find(|m| m.state == "connected")
                .map(|m| m.key.clone())
                .unwrap_or_else(|| MACHINE_LOCAL.to_owned())
        };
        let (results, create_spec) = self.search_engine.borrow_mut().search_grouped(
            &query,
            &online_target,
            &self.machines,
            &self.snapshot,
        );
        let Mode::Search(s) = &mut self.mode else {
            return;
        };
        let new_sel = if reset_sel {
            0
        } else if let Some(ref k) = prev_key {
            results
                .iter()
                .position(|it| &it.key == k)
                .unwrap_or_else(|| s.sel_idx.min(results.len().saturating_sub(1)))
        } else {
            0
        };
        s.target_machine = online_target;
        s.results = results;
        s.create_spec = create_spec;
        s.sel_idx = new_sel;
        if reset_sel {
            s.scroll = 0;
            s.reveal_selection = true;
        }
    }

    pub fn select_search_index(&mut self, idx: usize) -> bool {
        let changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            if idx >= s.results.len() {
                return false;
            }
            let changed = s.sel_idx != idx;
            s.sel_idx = idx;
            s.reveal_selection = true;
            changed
        };
        if changed {
            self.clear_hover();
        }
        changed
    }

    pub fn move_search(&mut self, delta: isize) -> bool {
        let next_idx = {
            let Mode::Search(s) = &self.mode else {
                return false;
            };
            if s.results.is_empty() {
                return false;
            }
            (s.sel_idx as isize + delta).clamp(0, s.results.len() as isize - 1) as usize
        };
        self.select_search_index(next_idx)
    }

    pub fn cycle_search_target_machine(&mut self) -> bool {
        let connected: Vec<String> = self
            .machines
            .iter()
            .filter(|m| m.state == "connected")
            .map(|m| m.key.clone())
            .collect();
        if connected.len() <= 1 {
            return false;
        }
        let changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            let idx = connected
                .iter()
                .position(|k| k == &s.target_machine)
                .unwrap_or(0);
            let next = connected[(idx + 1) % connected.len()].clone();
            if s.target_machine == next {
                false
            } else {
                s.target_machine = next;
                true
            }
        };
        if changed {
            self.clear_hover();
            self.refresh_search_results(false);
        }
        changed
    }

    pub fn toggle_search_hidden(&mut self) -> bool {
        let next = !self.snapshot.show_hidden;
        self.run_action(HubAction::SetShowHidden { show_hidden: next }, "");
        true
    }

    fn create_random_session_on(&mut self, machine: Option<&str>) -> bool {
        if self.is_machine_offline(machine) {
            self.set_toast(format!("{} is offline", machine.unwrap_or("")), true);
            return true;
        }
        let short =
            unused_session_name(|name| self.session_exists(&display_session(machine, name)));
        self.run_action(
            HubAction::Create {
                session: display_session(machine, &short),
                open: true,
            },
            "",
        );
        false
    }

    pub fn create_from_search(&mut self) -> bool {
        let (spec, target_machine) = match &self.mode {
            Mode::Search(s) => (s.create_spec.clone(), s.target_machine.clone()),
            _ => return false,
        };
        if let Some(spec) = spec {
            self.run_action(
                HubAction::Create {
                    session: spec.full_session(),
                    open: true,
                },
                "",
            );
            return false;
        }
        let machine = (!target_machine.is_empty()).then_some(target_machine.as_str());
        self.create_random_session_on(machine)
    }

    pub(super) fn edit_search(&mut self, request: InputRequest) -> bool {
        let changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            s.input.handle(request).is_some()
        };
        if !changed {
            return false;
        }
        self.clear_hover();
        self.refresh_search_results(true);
        true
    }

    pub fn activate_search_selection(&mut self) -> bool {
        let target = match &self.mode {
            Mode::Search(s) => s.selected().map(|it| it.target.clone()),
            _ => None,
        };
        let Some(target) = target else {
            return false;
        };
        match target {
            SearchTarget::Session { session } => {
                self.run_action(HubAction::Open { session }, "");
            }
            SearchTarget::Pane { session, pane } => {
                self.activate_pane(&pane, &session);
            }
            SearchTarget::NewOnMachine { machine } => {
                return self.create_random_session_on(machine.as_deref());
            }
            SearchTarget::Create(spec) => {
                self.run_action(
                    HubAction::Create {
                        session: spec.full_session(),
                        open: true,
                    },
                    "",
                );
            }
        }
        false
    }

    pub fn peek_search_selection(&mut self) -> bool {
        let hc_id = match &self.mode {
            Mode::Search(s) => s
                .selected()
                .and_then(|it| it.preview_pane.as_ref())
                .map(|p| p.hc_id.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.peek_terminal(hc_id)
    }

    pub(super) fn handle_search_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Escape => return self.exit_search(),
            _ if !self.has_snapshot => return false,
            KeyCode::Enter => return self.activate_search_selection(),
            KeyCode::Up | KeyCode::BackTab => return self.move_search(-1),
            KeyCode::Down => return self.move_search(1),
            KeyCode::Tab => {
                let is_unlocked_create = matches!(
                    &self.mode,
                    Mode::Search(s)
                        if matches!(
                            s.selected().map(|it| &it.target),
                            Some(SearchTarget::Create(spec)) if !spec.explicit_host
                        )
                );
                if is_unlocked_create {
                    return self.cycle_search_target_machine();
                }
                return self.move_search(1);
            }
            KeyCode::Char('k' | 'K' | 'p' | 'P') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_search(-1);
            }
            KeyCode::Char('j' | 'J' | 'n' | 'N') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_search(1);
            }
            KeyCode::Char('o' | 'O') if ev.mods.ctrl && !ev.mods.alt => {
                return self.peek_search_selection();
            }
            KeyCode::Char('n' | 'N') if ev.mods.alt && !ev.mods.ctrl => {
                return self.create_from_search();
            }
            KeyCode::Char('h' | 'H') if ev.mods.alt && !ev.mods.ctrl => {
                return self.toggle_search_hidden();
            }
            KeyCode::PageUp => {
                let step = self.hit_map.search_page_step.max(1) as isize;
                return self.move_search(-step);
            }
            KeyCode::PageDown => {
                let step = self.hit_map.search_page_step.max(1) as isize;
                return self.move_search(step);
            }
            _ => {}
        }

        readline_input_request(ev, false).is_some_and(|r| self.edit_search(r))
    }

    pub(super) fn step_search_scroll(&mut self, up: bool) -> bool {
        let max_s = self.hit_map.search_max_scroll;
        let Mode::Search(s) = &mut self.mode else {
            return false;
        };
        let cur = s.scroll.min(max_s);
        let next = if up {
            cur.saturating_sub(1)
        } else {
            cur.saturating_add(1).min(max_s)
        };
        if next != s.scroll {
            s.scroll = next;
            s.reveal_selection = false;
            return true;
        }
        false
    }

    pub(super) fn handle_search_click(&mut self, pos: Position, right: bool) -> bool {
        let hit = self.hit_map.hover_at(pos);
        if !right {
            if self.hit_map.toast_rect.is_some_and(|r| r.contains(pos)) {
                self.clear_toast();
                return true;
            }
            if self.hit_map.hidden_toggle.is_some_and(|r| r.contains(pos)) {
                return self.toggle_search_hidden();
            }
            if hit.search_clear {
                let cleared = if let Mode::Search(s) = &mut self.mode
                    && !s.input.value().is_empty()
                {
                    s.input = Input::default();
                    true
                } else {
                    false
                };
                if cleared {
                    self.clear_hover();
                    self.refresh_search_results(true);
                    return true;
                }
                return false;
            }
            if hit.search_host_pill {
                return self.cycle_search_target_machine();
            }
            if hit.search_footer_create {
                return self.create_from_search();
            }
            if !hit.button.is_empty() {
                return match hit.button {
                    "ctrl+o" => self.peek_search_selection(),
                    "tab" => self.cycle_search_target_machine(),
                    "alt+n" => self.create_from_search(),
                    "alt+h" => self.toggle_search_hidden(),
                    _ => false,
                };
            }
        }
        if !hit.search_row.is_empty() {
            let found = match &self.mode {
                Mode::Search(s) => s.results.iter().position(|it| it.key == hit.search_row),
                _ => None,
            };
            let Some(idx) = found else {
                return false;
            };
            self.select_search_index(idx);
            if right {
                return self.peek_search_selection();
            }
            return self.activate_search_selection();
        }
        false
    }
}
