use super::HubController;
use crate::hub::model::{ConfirmState, FocusCol, Mode, PromptKind, PromptState};
use crate::hub::tiles::Dir;
use crate::protocol::HubAction;
use crate::session::{display_session, unused_session_name, validate_session_name};
use crate::terminal::{KeyCode, KeyEvent};
use tui_input::{Input, InputRequest};

pub(super) fn readline_input_request(
    ev: KeyEvent,
    allow_ctrl_k_kill: bool,
) -> Option<InputRequest> {
    match ev.code {
        KeyCode::Backspace => Some(if ev.mods.ctrl || ev.mods.alt {
            InputRequest::DeletePrevWord
        } else {
            InputRequest::DeletePrevChar
        }),
        KeyCode::Delete => Some(if ev.mods.ctrl || ev.mods.alt {
            InputRequest::DeleteNextWord
        } else {
            InputRequest::DeleteNextChar
        }),
        KeyCode::Left => Some(if ev.mods.ctrl || ev.mods.alt {
            InputRequest::GoToPrevWord
        } else {
            InputRequest::GoToPrevChar
        }),
        KeyCode::Right => Some(if ev.mods.ctrl || ev.mods.alt {
            InputRequest::GoToNextWord
        } else {
            InputRequest::GoToNextChar
        }),
        KeyCode::Home => Some(InputRequest::GoToStart),
        KeyCode::End => Some(InputRequest::GoToEnd),
        KeyCode::Char('h' | 'H') if ev.mods.ctrl => Some(InputRequest::DeletePrevChar),
        KeyCode::Char('u' | 'U') if ev.mods.ctrl => Some(InputRequest::DeleteLine),
        KeyCode::Char('w' | 'W') if ev.mods.ctrl => Some(InputRequest::DeletePrevWord),
        KeyCode::Char('a' | 'A') if ev.mods.ctrl => Some(InputRequest::GoToStart),
        KeyCode::Char('e' | 'E') if ev.mods.ctrl => Some(InputRequest::GoToEnd),
        KeyCode::Char('b' | 'B') if ev.mods.ctrl => Some(InputRequest::GoToPrevChar),
        KeyCode::Char('f' | 'F') if ev.mods.ctrl => Some(InputRequest::GoToNextChar),
        KeyCode::Char('k' | 'K') if allow_ctrl_k_kill && ev.mods.ctrl => {
            Some(InputRequest::DeleteTillEnd)
        }
        KeyCode::Char(c) if !ev.mods.has_non_shift() && (c as u32) >= 0x20 && c != '\x7f' => {
            Some(InputRequest::InsertChar(c))
        }
        _ => None,
    }
}

pub(super) fn insert_clean_paste(input: &mut Input, clean: &str) {
    let cursor = input.cursor();
    let mut value = input.value().to_owned();
    let at = value
        .char_indices()
        .nth(cursor)
        .map_or(value.len(), |(i, _)| i);
    value.insert_str(at, clean);
    *input = Input::new(value).with_cursor(cursor + clean.chars().count());
}

impl HubController {
    pub fn cancel_mode(&mut self) -> bool {
        self.mode = Mode::Normal;
        self.clear_hover();
        true
    }

    pub(super) fn open_prompt(&mut self, prompt: PromptState) -> bool {
        self.mode = Mode::Prompt(prompt);
        if self.focus_col == FocusCol::Panes {
            self.focus_col = FocusCol::Left;
            self.tile_selected = false;
        }
        self.clear_toast();
        self.clear_hover();
        true
    }

    pub(super) fn edit_prompt(&mut self, request: InputRequest) -> bool {
        let Mode::Prompt(prompt) = &mut self.mode else {
            return false;
        };
        if prompt.input.handle(request).is_none() {
            return false;
        }
        prompt.error.clear();
        true
    }

    pub(super) fn session_exists(&self, full: &str) -> bool {
        self.snapshot
            .entries
            .iter()
            .any(|e| e.section == "session" && e.session == full)
    }

    pub(super) fn is_machine_offline(&self, machine: Option<&str>) -> bool {
        let Some(m) = machine else {
            return false;
        };
        self.snapshot
            .machines
            .iter()
            .find(|(name, _)| name == m)
            .is_some_and(|(_, st)| st != "connected")
    }

    fn prompt_action(&self, prompt: &PromptState) -> Result<Option<(HubAction, String)>, String> {
        let machine = prompt.machine.as_deref();
        let raw = prompt.input.value().trim();
        if prompt.kind == PromptKind::New && self.is_machine_offline(machine) {
            return Err(format!("{} is offline", machine.unwrap_or("")));
        }
        let short = if prompt.kind == PromptKind::New && raw.is_empty() {
            unused_session_name(|name| self.session_exists(&display_session(machine, name)))
        } else {
            validate_session_name(raw).map_err(|_| "Invalid session name")?
        };
        let full = display_session(machine, &short);
        if prompt.kind == PromptKind::Rename && full == prompt.session_key {
            return Ok(None);
        }
        if self.session_exists(&full) {
            return Err(format!("{full} already exists"));
        }
        Ok(Some(match prompt.kind {
            PromptKind::New => (
                HubAction::Create {
                    session: full.clone(),
                    open: false,
                },
                format!("created {full}"),
            ),
            PromptKind::Rename => (
                HubAction::Rename {
                    session: prompt.session_key.clone(),
                    new_name: short,
                },
                format!("renamed to {full}"),
            ),
        }))
    }

    pub fn submit_prompt(&mut self) -> bool {
        let Mode::Prompt(prompt) = &self.mode else {
            return false;
        };
        match self.prompt_action(prompt) {
            Err(error) => {
                if let Mode::Prompt(prompt) = &mut self.mode {
                    prompt.error = error;
                }
            }
            Ok(action) => {
                self.cancel_mode();
                if let Some((action, note)) = action {
                    self.run_action(action, note);
                }
            }
        }
        true
    }

    pub fn confirm_delete(&mut self, yes: bool) -> bool {
        let Mode::ConfirmRm(cf) = std::mem::take(&mut self.mode) else {
            return false;
        };
        self.clear_hover();
        if yes {
            self.run_action(cf.action, cf.ok_note);
        }
        true
    }

    pub(super) fn open_confirm(&mut self, cf: ConfirmState) -> bool {
        self.mode = Mode::ConfirmRm(cf);
        self.clear_toast();
        self.clear_hover();
        true
    }

    pub fn handle_interrupt(&mut self) -> bool {
        if matches!(self.mode, Mode::Search(_)) {
            return self.exit_search();
        }
        if matches!(self.mode, Mode::Activity(_)) {
            return self.exit_activity();
        }
        if !matches!(self.mode, Mode::Normal) {
            return self.cancel_mode();
        }
        self.run_action(HubAction::Back, "");
        false
    }

    pub fn handle_eot(&mut self) -> bool {
        if matches!(self.mode, Mode::Prompt(_)) {
            return self.edit_prompt(InputRequest::DeleteNextChar);
        }
        if let Mode::Search(s) = &self.mode {
            if !s.input.value().is_empty() {
                return self.edit_search(InputRequest::DeleteNextChar);
            }
            return self.exit_search();
        }
        if let Mode::Activity(a) = &self.mode {
            if !a.input.value().is_empty() {
                return self.edit_activity(InputRequest::DeleteNextChar);
            }
            return self.exit_activity();
        }
        self.run_action(HubAction::Back, "");
        false
    }

    /// Cycle focus across Full Hub columns (`Sessions -> Panes -> Peek -> Sessions`, or reverse),
    /// skipping `Panes` when empty or collapsed.
    pub fn cycle_focus_col(&mut self, forward: bool) -> bool {
        if self.current_row().is_none() {
            return false;
        }
        let has_tiles = !self.hit_map.tiles.is_empty();
        let target = match (self.focus_col, forward, has_tiles) {
            (FocusCol::Left, true, true) => FocusCol::Panes,
            (FocusCol::Left, true, false) | (FocusCol::Left, false, _) => FocusCol::Peek,
            (FocusCol::Panes, true, _) => FocusCol::Peek,
            (FocusCol::Panes, false, _) => FocusCol::Left,
            (FocusCol::Peek, true, _) | (FocusCol::Peek, false, false) => FocusCol::Left,
            (FocusCol::Peek, false, true) => FocusCol::Panes,
        };
        match target {
            FocusCol::Left => {
                self.focus_col = FocusCol::Left;
                self.tile_selected = false;
                self.peek_tile_key.clear();
                self.clear_hover();
                true
            }
            FocusCol::Panes => {
                if self.tile_selected
                    && self.peek_tile_key.is_empty()
                    && self.detail_sel_idx < self.hit_map.tiles.len()
                {
                    self.focus_col = FocusCol::Panes;
                    self.clear_hover();
                    return true;
                }
                let entry = if self.focus_col == FocusCol::Peek {
                    self.hit_map.inspected_entry.as_ref()
                } else {
                    self.current_row().map(|row| &row.entry)
                };
                self.select_tile(self.preferred_tile(entry), true)
            }
            FocusCol::Peek => {
                self.focus_col = FocusCol::Peek;
                self.clear_hover();
                true
            }
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.hiding {
            return false;
        }
        if matches!(self.mode, Mode::Search(_)) {
            return self.handle_search_key(ev);
        }
        if matches!(self.mode, Mode::Activity(_)) {
            return self.handle_activity_key(ev);
        }
        if matches!(self.mode, Mode::Prompt(_)) {
            return self.handle_prompt_key(ev);
        }
        if matches!(self.mode, Mode::ConfirmRm(_)) {
            if matches!(ev.code, KeyCode::Tab | KeyCode::BackTab) {
                return false;
            }
            let yes = matches!(ev.code, KeyCode::Char('y' | 'Y')) && !ev.mods.has_non_shift();
            return self.confirm_delete(yes);
        }

        match ev.code {
            KeyCode::Escape => {
                self.run_action(HubAction::Back, "");
                false
            }
            _ if !self.has_snapshot => false,
            KeyCode::Enter => self.trigger_action("↵"),
            KeyCode::Tab if !ev.mods.has_non_shift() => self.cycle_focus_col(true),
            KeyCode::BackTab if !ev.mods.has_non_shift() => self.cycle_focus_col(false),
            KeyCode::Left => self.handle_char('h'),
            KeyCode::Down => self.handle_char('j'),
            KeyCode::Up => self.handle_char('k'),
            KeyCode::Right => self.handle_char('l'),
            KeyCode::Char('n' | 'N' | 'j' | 'J') if ev.mods.ctrl && !ev.mods.alt => {
                if self.focus_col == FocusCol::Panes && !self.hit_map.tiles.is_empty() {
                    let next = (self.detail_sel_idx + 1).min(self.hit_map.tiles.len() - 1);
                    next != self.detail_sel_idx && self.select_tile(next, true)
                } else {
                    self.handle_char('j')
                }
            }
            KeyCode::Char('p' | 'P' | 'k' | 'K') if ev.mods.ctrl && !ev.mods.alt => {
                if self.focus_col == FocusCol::Panes && !self.hit_map.tiles.is_empty() {
                    let prev = self.detail_sel_idx.saturating_sub(1);
                    prev != self.detail_sel_idx && self.select_tile(prev, true)
                } else {
                    self.handle_char('k')
                }
            }
            KeyCode::PageUp if self.focus_col == FocusCol::Peek => {
                self.step_peek_scroll(true, self.hit_map.peek_page_step.max(1))
            }
            KeyCode::PageDown if self.focus_col == FocusCol::Peek => {
                self.step_peek_scroll(false, self.hit_map.peek_page_step.max(1))
            }
            KeyCode::Home if self.focus_col == FocusCol::Peek => self.jump_peek_edge(true),
            KeyCode::End if self.focus_col == FocusCol::Peek => self.jump_peek_edge(false),
            KeyCode::Char(c) if !ev.mods.has_non_shift() => self.handle_char(c),
            _ => false,
        }
    }

    fn handle_prompt_key(&mut self, ev: KeyEvent) -> bool {
        match ev.code {
            KeyCode::Escape => return self.cancel_mode(),
            KeyCode::Enter => return self.submit_prompt(),
            _ => {}
        }
        readline_input_request(ev, true).is_some_and(|r| self.edit_prompt(r))
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if matches!(self.mode, Mode::Search(_)) {
            return (ch as u32) >= 0x20
                && ch != '\x7f'
                && self.edit_search(InputRequest::InsertChar(ch));
        }
        if matches!(self.mode, Mode::Activity(_)) {
            return (ch as u32) >= 0x20
                && ch != '\x7f'
                && self.edit_activity(InputRequest::InsertChar(ch));
        }
        if matches!(self.mode, Mode::ConfirmRm(_)) {
            return self.confirm_delete(ch.eq_ignore_ascii_case(&'y'));
        }
        if ch == 'q' {
            self.run_action(HubAction::Back, "");
            return false;
        }
        if !self.has_snapshot {
            return false;
        }
        if ch == '[' {
            return self.move_machine(-1);
        }
        if ch == ']' {
            return self.move_machine(1);
        }

        match self.focus_col {
            FocusCol::Peek => match ch {
                'h' => {
                    if !self.hit_map.tiles.is_empty() {
                        if !self.tile_selected || !self.peek_tile_key.is_empty() {
                            let entry = self.hit_map.inspected_entry.as_ref();
                            return self.select_tile(self.preferred_tile(entry), true);
                        }
                        self.focus_col = FocusCol::Panes;
                        self.clear_hover();
                        return true;
                    }
                    self.focus_col = FocusCol::Left;
                    self.tile_selected = false;
                    self.peek_tile_key.clear();
                    self.clear_hover();
                    true
                }
                'j' => self.step_peek_scroll(false, 1),
                'k' => self.step_peek_scroll(true, 1),
                'g' => self.jump_peek_edge(true),
                'G' => self.jump_peek_edge(false),
                'p' => self.trigger_action("p"),
                _ => false,
            },
            FocusCol::Panes => match ch {
                'h' => {
                    if self.move_tile(Dir::Left) {
                        return true;
                    }
                    self.focus_col = FocusCol::Left;
                    self.tile_selected = false;
                    self.peek_tile_key.clear();
                    self.clear_hover();
                    true
                }
                'j' => self.move_tile(Dir::Down),
                'k' => self.move_tile(Dir::Up),
                'l' => {
                    if self.move_tile(Dir::Right) {
                        return true;
                    }
                    self.focus_col = FocusCol::Peek;
                    self.clear_hover();
                    true
                }
                '1'..='9' => {
                    let ti = (ch as usize) - ('1' as usize);
                    if ti < self.hit_map.tiles.len() {
                        if self.detail_sel_idx == ti {
                            return self.trigger_action("↵");
                        }
                        return self.select_tile(ti, true);
                    }
                    false
                }
                '\\' | '|' => self.trigger_action("|"),
                'p' => self.trigger_action("p"),
                'a' => self.trigger_action("a"),
                '-' => self.trigger_action("-"),
                'x' => self.trigger_action("x"),
                _ => false,
            },
            FocusCol::Left => match ch {
                'l' => {
                    if !self.hit_map.tiles.is_empty() {
                        let entry = self.current_row().map(|row| &row.entry);
                        return self.select_tile(self.preferred_tile(entry), true);
                    }
                    if self.current_row().is_some() {
                        self.focus_col = FocusCol::Peek;
                        self.clear_hover();
                        return true;
                    }
                    false
                }
                'j' => self.move_left(1),
                'k' => self.move_left(-1),
                '1'..='9' => {
                    let digit = (ch as usize) - ('0' as usize);
                    if let Some(m) = self.rows.iter().find(|r| r.digit == Some(digit)).cloned() {
                        if m.key == self.selected_key {
                            return self.trigger_action("↵");
                        }
                        return self.select_row_key(&m.key);
                    }
                    false
                }
                'a' => self.trigger_action("a"),
                'H' => self.trigger_action("H"),
                '.' => self.trigger_action("."),
                'r' => self.trigger_action("r"),
                'x' => self.trigger_action("x"),
                _ => false,
            },
        }
    }

    pub fn handle_text(&mut self, text: &str, bracketed_paste: bool) -> bool {
        if self.hiding || text.is_empty() {
            return false;
        }
        if bracketed_paste {
            // Paste is data, never a sequence of navigation or confirmation keys.
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            if clean.is_empty() {
                return false;
            }
            match &mut self.mode {
                Mode::Prompt(prompt) => {
                    insert_clean_paste(&mut prompt.input, &clean);
                    prompt.error.clear();
                    return true;
                }
                Mode::Search(search) => {
                    insert_clean_paste(&mut search.input, &clean);
                    search.create_host_origin = search.target_machine.clone();
                    self.clear_hover();
                    self.refresh_search_results(true);
                    return true;
                }
                Mode::Activity(activity) => {
                    insert_clean_paste(&mut activity.input, &clean);
                    self.clear_hover();
                    self.refresh_activity_items(true);
                    return true;
                }
                _ => return false,
            }
        }
        let mut chars = text.chars().peekable();
        let mut dirty = false;
        while let Some(ch) = chars.next() {
            if self.hiding {
                return false;
            }
            if matches!(self.mode, Mode::Search(_)) {
                dirty |= match ch {
                    '\r' | '\n' => self.activate_search_selection(),
                    '\x1b' => self.exit_search(),
                    '\t' => self.handle_search_tab(true),
                    c if !c.is_control() => self.edit_search(InputRequest::InsertChar(c)),
                    _ => false,
                };
            } else if matches!(self.mode, Mode::Activity(_)) {
                dirty |= match ch {
                    '\r' | '\n' => self.activate_activity_selection(),
                    '\x1b' => self.exit_activity(),
                    '\t' => self.cycle_activity_group(1),
                    c if !c.is_control() => self.edit_activity(InputRequest::InsertChar(c)),
                    _ => false,
                };
            } else if matches!(self.mode, Mode::Prompt(_)) {
                dirty |= match ch {
                    '\r' | '\n' => self.submit_prompt(),
                    '\x1b' => self.cancel_mode(),
                    c if !c.is_control() => self.edit_prompt(InputRequest::InsertChar(c)),
                    _ => false,
                };
            } else if matches!(self.mode, Mode::Normal) && self.has_snapshot && ch == '\t' {
                dirty |= self.cycle_focus_col(true);
            } else if matches!(self.mode, Mode::Normal)
                && self.has_snapshot
                && matches!(self.focus_col, FocusCol::Left | FocusCol::Peek)
                && matches!(ch, 'j' | 'k')
            {
                let mut count = 1;
                while chars.next_if_eq(&ch).is_some() {
                    count += 1;
                }
                dirty |= if self.focus_col == FocusCol::Left {
                    let signed = count as isize;
                    self.move_left(if ch == 'j' { signed } else { -signed })
                } else {
                    self.step_peek_scroll(ch == 'k', count)
                };
            } else {
                dirty |= self.handle_char(ch);
            }
        }
        dirty && !self.hiding
    }
}
