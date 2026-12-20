use super::HubController;
use super::input::readline_input_request;
use crate::hub::model::{HitMap, Mode, SearchState};
use crate::hub::search::SearchTarget;
use crate::protocol::{HUB_VIEW_SEARCH, HubAction};
use crate::terminal::{KeyCode, KeyEvent};
use ratatui::layout::Position;
use tui_input::{Input, InputRequest};

impl HubController {
    pub(super) fn reset_for_fresh_search(&mut self) {
        self.hiding = false;
        self.anim_frame = 0;
        self.peek_scroll = 0;
        self.mode = Mode::Search(SearchState::new(false));
        self.clear_toast();
        self.clear_hover();
    }

    pub fn open_search(&mut self, return_to_hub: bool) -> bool {
        self.mode = Mode::Search(SearchState::new(return_to_hub));
        self.peek_scroll = 0;
        self.clear_toast();
        self.clear_hover();
        self.refresh_search_results(true);
        self.emit_action(HubAction::SetView {
            view: HUB_VIEW_SEARCH,
        });
        true
    }

    pub fn exit_search(&mut self) -> bool {
        let return_to_hub = match &self.mode {
            Mode::Search(s) => s.return_to_hub,
            _ => return false,
        };
        if return_to_hub {
            self.mode = Mode::Normal;
            self.peek_scroll = 0;
            self.clear_hover();
            self.emit_action(HubAction::SetView {
                view: self.focused_pane,
            });
            true
        } else {
            self.run_action(HubAction::Back, "");
            false
        }
    }

    pub(crate) fn refresh_search_results(&mut self, reset_sel: bool) {
        let (query, prev_key, prev_hc) = match &self.mode {
            Mode::Search(s) => (
                s.input.value().to_owned(),
                (!reset_sel)
                    .then(|| s.selected().map(|it| it.key.clone()))
                    .flatten(),
                s.selected()
                    .and_then(|it| it.preview_pane.as_ref())
                    .map(|p| p.hc_id.clone())
                    .unwrap_or_default(),
            ),
            _ => return,
        };
        let results = self
            .search_engine
            .borrow_mut()
            .search(&query, &self.snapshot);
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
        let next_hc = results
            .get(new_sel)
            .and_then(|it| it.preview_pane.as_ref())
            .map(|p| p.hc_id.as_str())
            .unwrap_or("");
        let hc_changed = prev_hc != next_hc;
        s.results = results;
        s.sel_idx = new_sel;
        if reset_sel {
            s.scroll = 0;
            s.reveal_selection = true;
        }
        if hc_changed {
            self.peek_scroll = 0;
        }
    }

    pub fn select_search_index(&mut self, idx: usize) -> bool {
        let (changed, hc_changed) = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            if idx >= s.results.len() {
                return false;
            }
            let prev_hc = s
                .selected()
                .and_then(|it| it.preview_pane.as_ref())
                .map(|p| p.hc_id.as_str())
                .unwrap_or("")
                .to_owned();
            let changed = s.sel_idx != idx;
            s.sel_idx = idx;
            s.reveal_selection = true;
            let next_hc = s
                .selected()
                .and_then(|it| it.preview_pane.as_ref())
                .map(|p| p.hc_id.as_str())
                .unwrap_or("");
            (changed, prev_hc != next_hc)
        };
        if hc_changed {
            self.peek_scroll = 0;
        }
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
            KeyCode::Down | KeyCode::Tab => return self.move_search(1),
            KeyCode::Char('k' | 'K' | 'p' | 'P') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_search(-1);
            }
            KeyCode::Char('j' | 'J' | 'n' | 'N') if ev.mods.ctrl && !ev.mods.alt => {
                return self.move_search(1);
            }
            KeyCode::Char('o' | 'O') if ev.mods.ctrl && !ev.mods.alt => {
                return self.peek_search_selection();
            }
            KeyCode::Char(d @ '1'..='9') if ev.mods.alt && !ev.mods.ctrl => {
                let idx = (d as usize) - ('1' as usize);
                let in_bounds = matches!(&self.mode, Mode::Search(s) if idx < s.results.len());
                if in_bounds {
                    self.select_search_index(idx);
                    return self.activate_search_selection();
                }
                return false;
            }
            KeyCode::PageUp => {
                if ev.mods.ctrl || ev.mods.alt || ev.mods.shift {
                    return self.step_peek_scroll(true, self.hit_map.peek_page_step.max(1));
                }
                let step = self.hit_map.search_page_step.max(1) as isize;
                return self.move_search(-step);
            }
            KeyCode::PageDown => {
                if ev.mods.ctrl || ev.mods.alt || ev.mods.shift {
                    return self.step_peek_scroll(false, self.hit_map.peek_page_step.max(1));
                }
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
            if !hit.button.is_empty() {
                return match hit.button {
                    "↵" => self.activate_search_selection(),
                    "ctrl+o" => self.peek_search_selection(),
                    "esc" => self.exit_search(),
                    _ => false,
                };
            }
            if let Some(host) = hit.host {
                self.mode = Mode::Normal;
                self.peek_scroll = 0;
                self.clear_hover();
                self.emit_action(HubAction::SetView {
                    view: self.focused_pane,
                });
                self.select_machine(&host);
                return true;
            }
        }
        if !hit.search_row.is_empty() {
            let found = match &self.mode {
                Mode::Search(s) => s
                    .results
                    .iter()
                    .position(|r| r.key == hit.search_row)
                    .map(|idx| (idx, idx == s.sel_idx)),
                _ => None,
            };
            if let Some((idx, already_sel)) = found {
                if right {
                    self.select_search_index(idx);
                    return self.peek_search_selection();
                }
                if already_sel {
                    return self.activate_search_selection();
                }
                return self.select_search_index(idx);
            }
        }
        if right && HitMap::box_contains(self.hit_map.peek, pos) {
            return self.peek_search_selection();
        }
        false
    }
}
