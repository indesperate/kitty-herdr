use super::HubController;
use super::input::readline_input_request;
use crate::hub::model::{MACHINE_LOCAL, Mode, SearchState};
use crate::hub::search::{CreateSpec, SearchItem, SearchTarget};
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
            s.create_host_origin = s.target_machine.clone();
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

    pub(crate) fn eligible_search_machines(&self, create_name: Option<&str>) -> Vec<String> {
        self.machines
            .iter()
            .filter(|m| m.state == "connected")
            .filter(|m| match create_name {
                Some(name) => {
                    let mach = (!m.key.is_empty()).then_some(m.key.as_str());
                    let full = display_session(mach, name);
                    !self
                        .snapshot
                        .entries
                        .iter()
                        .any(|e| e.section == "session" && e.session.eq_ignore_ascii_case(&full))
                }
                None => true,
            })
            .map(|m| m.key.clone())
            .collect()
    }

    pub(crate) fn can_cycle_search_host(&self, create_spec: Option<&CreateSpec>) -> bool {
        match create_spec {
            Some(spec) => {
                !spec.explicit_host && self.eligible_search_machines(Some(&spec.name)).len() > 1
            }
            None => self.eligible_search_machines(None).len() > 1,
        }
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
        let origin_online = matches!(&self.mode, Mode::Search(s) if self
            .machines
            .iter()
            .any(|m| m.key == s.create_host_origin && m.state == "connected"));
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
        if !origin_online {
            s.create_host_origin = online_target.clone();
        }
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

    pub fn cycle_search_target_machine_by(&mut self, delta: isize) -> bool {
        let create_info = match &self.mode {
            Mode::Search(s) => s.create_spec.clone(),
            _ => return false,
        };
        if create_info.as_ref().is_some_and(|spec| spec.explicit_host) {
            return false;
        }
        let eligible =
            self.eligible_search_machines(create_info.as_ref().map(|spec| spec.name.as_str()));
        if eligible.len() <= 1 {
            return false;
        }
        let changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            let idx = eligible
                .iter()
                .position(|k| k == &s.target_machine)
                .unwrap_or(0);
            let next_idx = (idx as isize + delta).rem_euclid(eligible.len() as isize) as usize;
            let next = eligible[next_idx].clone();
            if s.target_machine == next {
                false
            } else {
                s.target_machine = next.clone();
                s.create_host_origin = next;
                true
            }
        };
        if changed {
            self.clear_hover();
            self.refresh_search_results(false);
        }
        changed
    }

    pub fn cycle_search_target_machine(&mut self) -> bool {
        self.cycle_search_target_machine_by(1)
    }

    fn set_search_target_and_select_create(&mut self, host: &str) -> bool {
        let host_changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            if s.target_machine == host {
                false
            } else {
                s.target_machine = host.to_owned();
                true
            }
        };
        if host_changed {
            self.clear_hover();
            self.refresh_search_results(false);
        }
        let create_idx = match &self.mode {
            Mode::Search(s) => s.results.iter().position(SearchItem::is_create),
            _ => None,
        };
        let idx_changed = create_idx.is_some_and(|idx| self.select_search_index(idx));
        host_changed || idx_changed
    }

    fn set_search_target_and_select_index(&mut self, host: &str, target_idx: usize) -> bool {
        let host_changed = {
            let Mode::Search(s) = &mut self.mode else {
                return false;
            };
            if s.target_machine == host {
                false
            } else {
                s.target_machine = host.to_owned();
                true
            }
        };
        if host_changed {
            self.clear_hover();
            self.refresh_search_results(false);
        }
        let idx_changed = self.select_search_index(target_idx);
        host_changed || idx_changed
    }

    fn sync_search_group_target(&mut self, machine_key: &str, has_create_spec: bool) {
        if has_create_spec
            || !self
                .machines
                .iter()
                .any(|m| m.key == machine_key && m.state == "connected")
        {
            return;
        }
        if let Mode::Search(s) = &mut self.mode {
            s.target_machine = machine_key.to_owned();
            s.create_host_origin = machine_key.to_owned();
        }
    }

    /// Jump across machine sections (`local` <-> remote hosts) and cycle eligible target hosts
    /// forward/backward (`Tab` / `Shift+Tab`) when focused on an unlocked `+ create` row.
    pub fn handle_search_tab(&mut self, forward: bool) -> bool {
        let (sel_idx, machine_groups, create_info, has_create_spec, origin, cur_target) = {
            let Mode::Search(s) = &self.mode else {
                return false;
            };
            if s.results.is_empty() {
                return false;
            }
            let mut groups: Vec<(usize, String)> = Vec::new();
            let mut create_info: Option<(usize, CreateSpec)> = None;
            for (idx, item) in s.results.iter().enumerate() {
                if let SearchTarget::Create(spec) = &item.target {
                    create_info = Some((idx, spec.clone()));
                } else {
                    let m_key = item.machine_key();
                    if groups.last().is_none_or(|(_, last)| last != m_key) {
                        groups.push((idx, m_key.to_owned()));
                    }
                }
            }
            (
                s.sel_idx.min(s.results.len() - 1),
                groups,
                create_info,
                s.create_spec.is_some(),
                s.create_host_origin.clone(),
                s.target_machine.clone(),
            )
        };

        let rotated_hosts = |spec: &CreateSpec| -> Vec<String> {
            if spec.explicit_host {
                return Vec::new();
            }
            let eligible = self.eligible_search_machines(Some(&spec.name));
            if eligible.len() <= 1 {
                return Vec::new();
            }
            let orig_idx = eligible.iter().position(|k| k == &origin).unwrap_or(0);
            (0..eligible.len())
                .map(|k| eligible[(orig_idx + k) % eligible.len()].clone())
                .collect()
        };

        if let Some((c_idx, ref spec)) = create_info
            && sel_idx == c_idx
        {
            let hosts = rotated_hosts(spec);
            if !hosts.is_empty() {
                let m = hosts.len();
                let pos = hosts.iter().position(|k| k == &cur_target).unwrap_or(0);
                if machine_groups.is_empty() {
                    let next_host = &hosts[(pos + if forward { 1 } else { m - 1 }) % m];
                    return self.set_search_target_and_select_create(next_host);
                }
                if forward {
                    if pos + 1 < m {
                        return self.set_search_target_and_select_create(&hosts[pos + 1]);
                    }
                    let first_idx = machine_groups[0].0;
                    return self.set_search_target_and_select_index(&hosts[0], first_idx);
                }
                if pos > 0 {
                    return self.set_search_target_and_select_create(&hosts[pos - 1]);
                }
                let last_idx = machine_groups[machine_groups.len() - 1].0;
                return self.select_search_index(last_idx);
            }
            if machine_groups.is_empty() {
                return false;
            }
            let target_idx = if forward {
                machine_groups[0].0
            } else {
                machine_groups[machine_groups.len() - 1].0
            };
            return self.select_search_index(target_idx);
        }

        if machine_groups.is_empty() {
            return false;
        }
        let k = machine_groups.len();
        let cur_g = machine_groups
            .partition_point(|(start, _)| *start <= sel_idx)
            .saturating_sub(1);

        if forward {
            if cur_g + 1 < k {
                let (next_idx, ref next_mach) = machine_groups[cur_g + 1];
                self.sync_search_group_target(next_mach, has_create_spec);
                return self.select_search_index(next_idx);
            }
            if let Some((c_idx, ref spec)) = create_info {
                let hosts = rotated_hosts(spec);
                if let Some(first_host) = hosts.first() {
                    return self.set_search_target_and_select_create(first_host);
                }
                return self.select_search_index(c_idx);
            }
            if k > 1 {
                let (next_idx, ref next_mach) = machine_groups[0];
                self.sync_search_group_target(next_mach, has_create_spec);
                return self.select_search_index(next_idx);
            }
            false
        } else {
            if cur_g > 0 {
                let (prev_idx, ref prev_mach) = machine_groups[cur_g - 1];
                self.sync_search_group_target(prev_mach, has_create_spec);
                return self.select_search_index(prev_idx);
            }
            if let Some((c_idx, ref spec)) = create_info {
                let hosts = rotated_hosts(spec);
                if let Some(last_host) = hosts.last() {
                    return self.set_search_target_and_select_create(last_host);
                }
                return self.select_search_index(c_idx);
            }
            if k > 1 {
                let (prev_idx, ref prev_mach) = machine_groups[k - 1];
                self.sync_search_group_target(prev_mach, has_create_spec);
                return self.select_search_index(prev_idx);
            }
            false
        }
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
            let ok = s.input.handle(request).is_some();
            if ok {
                s.create_host_origin = s.target_machine.clone();
            }
            ok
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
            KeyCode::Up => return self.move_search(-1),
            KeyCode::Down => return self.move_search(1),
            KeyCode::Tab if !ev.mods.has_non_shift() => return self.handle_search_tab(true),
            KeyCode::BackTab if !ev.mods.has_non_shift() => return self.handle_search_tab(false),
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
                    s.create_host_origin = s.target_machine.clone();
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
