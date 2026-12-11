use crate::hub::model::{
    ConfirmState, DeleteTarget, FocusCol, HitMap, LeftRow, MACHINE_LOCAL, MachineItem, Mode,
    PromptKind, PromptState, actions_for, build_left_rows, build_machine_items, format_session_key,
    has_animated_entries, random_session_name, validate_machine_name, validate_session_name,
};
use crate::hub::peek::{PeekState, encode_peek_key};
use crate::hub::tiles::{Dir, Tile, spatial_move};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_TREE, PeekMessage, ReplyMessage, SnapshotMessage, StatusEntry,
    StatusSnapshot, addr_machine, normalize_hub_view, split_session_display,
};
use crate::terminal::{KeyCode, KeyEvent};
use crate::theme as T;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use ratatui::style::Color;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tui_input::{Input, InputRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubFxEvent {
    Open,
    FocusCol { col: FocusCol, dir: i8 },
    SectionSwitch { to_inbox: bool },
    MachineSwitch { dir: i8 },
    RowSelect { dir: i8 },
    TileSelect { dir: i8 },
    BarOpen { accent: Color },
    BarError,
    BarClose,
    StatusNote { is_error: bool },
    PeekEnter,
    PeekTyping { entering: bool },
    PeekExit,
    OptimisticAction { accent: Color },
}

pub fn printable_text(text: &str) -> String {
    text.chars()
        .filter(|&c| (c as u32) >= 0x20 && c != '\x7f')
        .collect()
}

pub struct HubController {
    pub focused_pane: &'static str,
    pane_last_key: HashMap<&'static str, String>,
    pub snapshot: StatusSnapshot,
    pub machines: Vec<MachineItem>,
    pub active_machine: String,
    pub focus_col: FocusCol,
    pub rows: Vec<LeftRow>,
    pub selected_key: String,
    pub detail_sel_idx: usize,
    pub nav_x: f64,
    pub rail_scroll: usize,
    pub tree_scroll: usize,
    pub agent_scroll: usize,
    pub hover_rail: Option<String>,
    pub hover_left: String,
    pub hover_detail: String,
    pub hover_btn: &'static str,
    pub hover_delete: Option<DeleteTarget>,
    last_hover_cell: Option<(u16, u16)>,
    pub hit_map: HitMap,
    pending_tile_key: String,
    pending_select_key: String,
    pending_machine: String,

    pub mode: Mode,
    pub prompt: Option<PromptState>,
    pub prompt_input: Input,
    pub confirm: Option<ConfirmState>,
    pub peek: Option<PeekState>,

    pub status_note: String,
    pub anim_frame: usize,
    pub has_snapshot: bool,
    pub closing: bool,
    pub hiding: bool,
    next_req_id: u64,
    pending_action: Option<(u64, String)>,
    optimistic_backup: Option<StatusSnapshot>,
    optimistic_payload: Option<Value>,
    outgoing: Vec<Value>,
    fx_events: Vec<HubFxEvent>,
}

impl HubController {
    pub fn new(initial_view: &str) -> Self {
        Self {
            focused_pane: normalize_hub_view(initial_view),
            pane_last_key: HashMap::new(),
            snapshot: StatusSnapshot::default(),
            machines: Vec::new(),
            active_machine: MACHINE_LOCAL.to_owned(),
            focus_col: FocusCol::Middle,
            rows: Vec::new(),
            selected_key: String::new(),
            detail_sel_idx: 0,
            nav_x: 0.0,
            rail_scroll: 0,
            tree_scroll: 0,
            agent_scroll: 0,
            hover_rail: None,
            hover_left: String::new(),
            hover_detail: String::new(),
            hover_btn: "",
            hover_delete: None,
            last_hover_cell: None,
            hit_map: HitMap::default(),
            pending_tile_key: String::new(),
            pending_select_key: String::new(),
            pending_machine: String::new(),
            mode: Mode::Normal,
            prompt: None,
            prompt_input: Input::default(),
            confirm: None,
            peek: None,
            status_note: String::new(),
            anim_frame: 0,
            has_snapshot: false,
            closing: false,
            hiding: false,
            next_req_id: 0,
            pending_action: None,
            optimistic_backup: None,
            optimistic_payload: None,
            outgoing: Vec::new(),
            fx_events: Vec::new(),
        }
    }

    pub fn take_actions(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn take_fx_events(&mut self) -> Vec<HubFxEvent> {
        std::mem::take(&mut self.fx_events)
    }

    fn push_fx(&mut self, ev: HubFxEvent) {
        if !self.hiding && !self.closing {
            self.fx_events.push(ev);
        }
    }

    fn emit_action(&mut self, payload: Value) {
        self.outgoing.push(payload);
    }

    pub fn split_prompt_at_cursor(&self) -> (&str, &str) {
        let val = self.prompt_input.value();
        let char_idx = self.prompt_input.cursor();
        let byte_idx = val
            .char_indices()
            .nth(char_idx)
            .map_or(val.len(), |(i, _)| i);
        (&val[..byte_idx], &val[byte_idx..])
    }

    pub fn current_row(&self) -> Option<&LeftRow> {
        self.rows.iter().find(|r| r.key == self.selected_key)
    }

    pub fn current_tile(&self) -> Option<&Tile> {
        if self.focus_col == FocusCol::Right {
            self.hit_map.tiles.get(self.detail_sel_idx)
        } else {
            None
        }
    }

    pub fn needs_animation(&self) -> bool {
        if self.closing || self.hiding {
            return false;
        }
        if !self.has_snapshot {
            return true;
        }
        if self.mode == Mode::Peek {
            return self
                .peek
                .as_ref()
                .is_some_and(|p| (!p.connected || p.typing) && !p.closed && p.error.is_empty());
        }
        self.mode == Mode::Normal && has_animated_entries(&self.snapshot)
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % 1260;
    }

    pub fn clamp_after_render(&mut self, hit_map: &HitMap) -> bool {
        if self.mode == Mode::Peek {
            if hit_map.peek_view_h > 0
                && let Some(peek) = self.peek.as_mut()
            {
                return peek.set_view_h(hit_map.peek_view_h);
            }
            return false;
        }
        let mut dirty = false;
        if self.focus_col == FocusCol::Rail && hit_map.rail_x1 <= hit_map.rail_x0 {
            self.focus_col = FocusCol::Middle;
            dirty = true;
        }
        let tiles = &hit_map.tiles;
        if !self.pending_tile_key.is_empty() {
            let key = std::mem::take(&mut self.pending_tile_key);
            if !tiles.is_empty() {
                let ni = tiles
                    .iter()
                    .position(|t| t.key == key)
                    .unwrap_or_else(|| self.detail_sel_idx.min(tiles.len() - 1));
                if ni != self.detail_sel_idx {
                    self.detail_sel_idx = ni;
                    dirty = true;
                }
            }
        }
        if self.focus_col == FocusCol::Right {
            if tiles.is_empty() {
                self.focus_col = FocusCol::Middle;
                self.detail_sel_idx = 0;
                dirty = true;
            } else if self.detail_sel_idx >= tiles.len() {
                self.detail_sel_idx = tiles.len() - 1;
                dirty = true;
            }
        }
        dirty
    }

    pub fn commit_render(
        &mut self,
        hit_map: HitMap,
        rail_scroll: usize,
        tree_scroll: usize,
        agent_scroll: usize,
    ) {
        self.hit_map = hit_map;
        self.rail_scroll = rail_scroll;
        self.tree_scroll = tree_scroll;
        self.agent_scroll = agent_scroll;
    }

    fn sync_focused_pane(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        self.pane_last_key.insert(row.pane, row.key);
        if row.pane != self.focused_pane {
            self.focused_pane = row.pane;
            self.emit_action(json!({ "action": "set_view", "view": self.focused_pane }));
        }
    }

    pub fn clear_hover(&mut self) {
        self.hover_rail = None;
        self.hover_left.clear();
        self.hover_detail.clear();
        self.hover_btn = "";
        self.hover_delete = None;
        self.last_hover_cell = None;
    }

    pub fn begin_hide(&mut self) {
        if self.peek.take().is_some() || self.mode == Mode::Peek {
            self.mode = Mode::Normal;
            self.emit_action(json!({ "action": "peek_stop" }));
        }
        self.hiding = true;
        self.fx_events.clear();
        self.clear_hover();
    }

    pub fn run_action(&mut self, mut payload: Value, ok_note: impl Into<String>) {
        let act = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(act, "back" | "focus" | "open" | "attach") {
            self.begin_hide();
            self.emit_action(payload);
            return;
        }
        self.next_req_id += 1;
        let id = self.next_req_id;
        self.pending_action = Some((id, ok_note.into()));
        let mut mutated = false;
        if self.has_snapshot && self.is_optimistic_action(act) {
            if self.optimistic_backup.is_none() {
                self.optimistic_backup = Some(self.snapshot.clone());
            }
            self.optimistic_payload = Some(payload.clone());
            if let Some(note) = self.optimistic_status_note(&payload) {
                self.status_note = note;
                self.push_fx(HubFxEvent::StatusNote { is_error: false });
            }
            if self.apply_optimistic_patch(&payload) {
                self.rebuild_rows(false, false);
                mutated = true;
            }
        } else if let Some(note) = self.optimistic_status_note(&payload) {
            self.status_note = note;
            self.push_fx(HubFxEvent::StatusNote { is_error: false });
        }
        if mutated || matches!(act, "new_pane" | "rerun_task" | "add_machine") {
            let accent = match act {
                "rm" | "rm_terminal" | "rm_terminals" | "rm_machine" => T::RED,
                "rename" | "rename_machine" => T::MAUVE,
                _ => T::GREEN,
            };
            self.push_fx(HubFxEvent::OptimisticAction { accent });
        }
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("id".to_owned(), json!(id));
        }
        self.emit_action(payload);
    }

    fn is_optimistic_action(&self, act: &str) -> bool {
        matches!(
            act,
            "rm_terminal"
                | "rm_terminals"
                | "rm"
                | "rm_machine"
                | "create"
                | "rename"
                | "rename_machine"
        )
    }

    fn optimistic_status_note(&self, payload: &Value) -> Option<String> {
        let act = payload.get("action").and_then(Value::as_str)?;
        match act {
            "rm_terminal" | "rm_terminals" => Some("removing…".to_owned()),
            "rm" => payload
                .get("session")
                .and_then(Value::as_str)
                .map(|s| format!("deleting {s}…")),
            "rm_machine" => payload
                .get("machine")
                .and_then(Value::as_str)
                .map(|m| format!("removing {m}…")),
            "create" => payload
                .get("session")
                .and_then(Value::as_str)
                .map(|s| format!("creating {s}…")),
            "rename" => payload
                .get("new_name")
                .and_then(Value::as_str)
                .map(|n| format!("renaming to {n}…")),
            "rename_machine" => payload
                .get("new_name")
                .and_then(Value::as_str)
                .map(|n| format!("renaming to {n}…")),
            "new_pane" => match payload.get("location").and_then(Value::as_str) {
                Some("vsplit") => Some("splitting right…".to_owned()),
                Some("hsplit") => Some("splitting down…".to_owned()),
                _ => Some("creating tab…".to_owned()),
            },
            "rerun_task" => Some("rerunning…".to_owned()),
            _ => None,
        }
    }

    fn apply_optimistic_patch(&mut self, payload: &Value) -> bool {
        let Some(act) = payload.get("action").and_then(Value::as_str) else {
            return false;
        };
        match act {
            "rm_terminal" | "rm_terminals" => {
                let mut targets: HashSet<String> = HashSet::new();
                if let Some(id) = payload.get("hc_id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    targets.insert(id.to_owned());
                }
                if let Some(arr) = payload.get("hc_ids").and_then(Value::as_array) {
                    for v in arr {
                        if let Some(id) = v.as_str().filter(|s| !s.is_empty()) {
                            targets.insert(id.to_owned());
                        }
                    }
                }
                if targets.is_empty() {
                    return false;
                }
                self.snapshot
                    .entries
                    .retain(|e| e.section == "session" || !targets.contains(&e.hc_id));
                let mut emptied: HashSet<String> = HashSet::new();
                self.snapshot.session_panes.retain(|sess, panes| {
                    let had = !panes.is_empty();
                    panes.retain(|p| !targets.contains(&p.hc_id));
                    if had && panes.is_empty() {
                        emptied.insert(sess.clone());
                        false
                    } else {
                        true
                    }
                });
                self.snapshot.session_tabs.retain(|sess, tabs| {
                    if emptied.contains(sess) {
                        return false;
                    }
                    for tab in tabs.iter_mut() {
                        let before = tab.panes.len();
                        tab.panes.retain(|id| !targets.contains(id));
                        if tab.panes.len() != before {
                            tab.splits = None;
                            if targets.contains(&tab.active_hc_id) {
                                tab.active_hc_id = tab.panes.first().cloned().unwrap_or_default();
                            }
                        }
                    }
                    tabs.retain(|t| !t.panes.is_empty());
                    !tabs.is_empty()
                });
                if !emptied.is_empty() {
                    self.snapshot
                        .entries
                        .retain(|e| !(e.section == "session" && emptied.contains(&e.session)));
                }
                true
            }
            "rm" => {
                let Some(sess) = payload
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                self.snapshot.entries.retain(|e| e.session != sess);
                self.snapshot.session_panes.remove(sess);
                self.snapshot.session_tabs.remove(sess);
                true
            }
            "rm_machine" => {
                let Some(m) = payload
                    .get("machine")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                self.snapshot.machines.retain(|(name, _)| name != m);
                self.snapshot.entries.retain(|e| {
                    split_session_display(&e.session).0 != Some(m)
                        && addr_machine(&e.hc_id) != Some(m)
                });
                self.snapshot
                    .session_panes
                    .retain(|sess, _| split_session_display(sess).0 != Some(m));
                self.snapshot
                    .session_tabs
                    .retain(|sess, _| split_session_display(sess).0 != Some(m));
                true
            }
            "create" => {
                let Some(sess) = payload
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                if !self
                    .snapshot
                    .entries
                    .iter()
                    .any(|e| e.section == "session" && e.session == sess)
                {
                    self.snapshot.entries.push(StatusEntry {
                        key: format!("session:{sess}"),
                        section: "session".to_owned(),
                        state: "idle".to_owned(),
                        title: "starting…".to_owned(),
                        session: sess.to_owned(),
                        ..StatusEntry::default()
                    });
                }
                self.snapshot
                    .session_panes
                    .entry(sess.to_owned())
                    .or_default();
                self.pending_select_key = format!("session:{sess}");
                true
            }
            "rename" => {
                let Some(old_sess) = payload
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                let Some(short_new) = payload
                    .get("new_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                let new_sess = format_session_key(split_session_display(old_sess).0, short_new);
                if new_sess == old_sess {
                    return false;
                }
                for e in &mut self.snapshot.entries {
                    if e.session == old_sess {
                        e.session = new_sess.clone();
                        if e.section == "session" {
                            e.key = format!("session:{new_sess}");
                        }
                    }
                }
                if let Some(mut panes) = self.snapshot.session_panes.remove(old_sess) {
                    for p in &mut panes {
                        p.session = new_sess.clone();
                    }
                    self.snapshot.session_panes.insert(new_sess.clone(), panes);
                }
                if let Some(tabs) = self.snapshot.session_tabs.remove(old_sess) {
                    self.snapshot.session_tabs.insert(new_sess.clone(), tabs);
                }
                self.pending_select_key = format!("session:{new_sess}");
                true
            }
            "rename_machine" => {
                let Some(old_m) = payload
                    .get("machine")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                let Some(new_m) = payload
                    .get("new_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return false;
                };
                if old_m == new_m {
                    return false;
                }
                let old_sess_p = format!("{old_m}:");
                let new_sess_p = format!("{new_m}:");
                let old_hc_p = format!("{old_m}/");
                let new_hc_p = format!("{new_m}/");
                let rewrite_sess = |s: &str| {
                    s.strip_prefix(&old_sess_p)
                        .map(|rest| format!("{new_sess_p}{rest}"))
                        .unwrap_or_else(|| s.to_owned())
                };
                let rewrite_hc = |s: &str| {
                    s.strip_prefix(&old_hc_p)
                        .map(|rest| format!("{new_hc_p}{rest}"))
                        .unwrap_or_else(|| s.to_owned())
                };
                for (name, _) in &mut self.snapshot.machines {
                    if name == old_m {
                        *name = new_m.to_owned();
                    }
                }
                for e in &mut self.snapshot.entries {
                    let next_s = rewrite_sess(&e.session);
                    if next_s != e.session {
                        e.session = next_s.clone();
                        if e.section == "session" {
                            e.key = format!("session:{next_s}");
                        }
                    }
                    let next_hc = rewrite_hc(&e.hc_id);
                    if next_hc != e.hc_id {
                        e.hc_id = next_hc;
                    }
                }
                self.snapshot.session_panes = self
                    .snapshot
                    .session_panes
                    .drain()
                    .map(|(sess, mut panes)| {
                        let next_s = rewrite_sess(&sess);
                        for p in &mut panes {
                            p.session = next_s.clone();
                            p.hc_id = rewrite_hc(&p.hc_id);
                        }
                        (next_s, panes)
                    })
                    .collect();
                self.snapshot.session_tabs = self
                    .snapshot
                    .session_tabs
                    .drain()
                    .map(|(sess, mut tabs)| {
                        let next_s = rewrite_sess(&sess);
                        for t in &mut tabs {
                            t.active_hc_id = rewrite_hc(&t.active_hc_id);
                            for id in &mut t.panes {
                                *id = rewrite_hc(id);
                            }
                        }
                        (next_s, tabs)
                    })
                    .collect();
                self.pending_machine = new_m.to_owned();
                true
            }
            _ => false,
        }
    }

    fn default_row(&self, pane: &'static str) -> Option<&LeftRow> {
        self.rows
            .iter()
            .find(|r| r.pane == pane)
            .or_else(|| self.rows.first())
    }

    pub fn exit_rail(&mut self) -> bool {
        if self.focus_col != FocusCol::Rail {
            return false;
        }
        self.focus_col = FocusCol::Middle;
        self.hover_btn = "";
        self.status_note.clear();
        self.sync_focused_pane();
        self.push_fx(HubFxEvent::FocusCol {
            col: FocusCol::Middle,
            dir: 1,
        });
        true
    }

    fn select_machine_with_dir(
        &mut self,
        machine_key: &str,
        keep_rail_focus: bool,
        explicit_dir: Option<i8>,
    ) -> bool {
        let Some(new_idx) = self.machines.iter().position(|m| m.key == machine_key) else {
            return false;
        };
        let old_idx = self
            .machines
            .iter()
            .position(|m| m.key == self.active_machine)
            .unwrap_or(0);
        let old_col = self.focus_col;
        let target_col = if keep_rail_focus {
            FocusCol::Rail
        } else {
            FocusCol::Middle
        };
        let machine_changed = self.active_machine != machine_key;
        let col_changed = old_col != target_col;
        let changed = machine_changed || col_changed;
        self.active_machine = machine_key.to_owned();
        self.focus_col = target_col;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        self.tree_scroll = 0;
        self.agent_scroll = 0;
        self.hover_left.clear();
        self.hover_detail.clear();
        self.hover_btn = "";
        self.status_note.clear();
        self.rows = build_left_rows(&self.snapshot, &self.active_machine);
        self.selected_key = self
            .default_row(self.focused_pane)
            .map(|r| r.key.clone())
            .unwrap_or_default();
        if !keep_rail_focus {
            self.sync_focused_pane();
        }
        if machine_changed {
            let dir = explicit_dir.unwrap_or(if new_idx >= old_idx { 1 } else { -1 });
            self.push_fx(HubFxEvent::MachineSwitch { dir });
        }
        if col_changed {
            let dir = if target_col == FocusCol::Rail { -1 } else { 1 };
            self.push_fx(HubFxEvent::FocusCol {
                col: target_col,
                dir,
            });
        }
        changed
    }

    pub fn select_machine(&mut self, machine_key: &str, keep_rail_focus: bool) -> bool {
        self.select_machine_with_dir(machine_key, keep_rail_focus, None)
    }

    pub fn move_machine(&mut self, delta: isize, keep_rail_focus: bool, wrap: bool) -> bool {
        let len = self.machines.len();
        if len <= 1 {
            return false;
        }
        let idx = self
            .machines
            .iter()
            .position(|m| m.key == self.active_machine)
            .unwrap_or(0);
        let nxt = if wrap {
            (idx as isize + delta).rem_euclid(len as isize) as usize
        } else {
            (idx as isize + delta).clamp(0, len as isize - 1) as usize
        };
        let target_col = if keep_rail_focus {
            FocusCol::Rail
        } else {
            FocusCol::Middle
        };
        if nxt != idx || self.focus_col != target_col {
            let key = self.machines[nxt].key.clone();
            let dir = if delta >= 0 { 1 } else { -1 };
            return self.select_machine_with_dir(&key, keep_rail_focus, Some(dir));
        }
        false
    }

    pub fn select_row_key(&mut self, key: &str) -> bool {
        let old_idx = self.rows.iter().position(|r| r.key == self.selected_key);
        let new_idx = self.rows.iter().position(|r| r.key == key);
        let old_col = self.focus_col;
        let old_pane = self.focused_pane;
        let row_changed = self.selected_key != key;
        let col_changed = old_col != FocusCol::Middle;
        let changed = row_changed || col_changed;
        self.selected_key = key.to_owned();
        self.focus_col = FocusCol::Middle;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        self.hover_rail = None;
        self.hover_detail.clear();
        self.hover_btn = "";
        self.status_note.clear();
        self.sync_focused_pane();
        if self.focused_pane != old_pane {
            self.push_fx(HubFxEvent::SectionSwitch {
                to_inbox: self.focused_pane == HUB_VIEW_INBOX,
            });
        }
        if col_changed {
            let dir = if old_col == FocusCol::Rail { 1 } else { -1 };
            self.push_fx(HubFxEvent::FocusCol {
                col: FocusCol::Middle,
                dir,
            });
        }
        if row_changed {
            let dir = match (old_idx, new_idx) {
                (Some(a), Some(b)) if b > a => 1,
                (Some(a), Some(b)) if b < a => -1,
                _ => 0,
            };
            self.push_fx(HubFxEvent::RowSelect { dir });
        }
        changed
    }

    fn select_tile_with_dir(&mut self, idx: usize, update_nav_x: bool, dir: i8) -> bool {
        let Some(tile) = self.hit_map.tiles.get(idx) else {
            return false;
        };
        let old_col = self.focus_col;
        let old_idx = self.detail_sel_idx;
        self.focus_col = FocusCol::Right;
        self.detail_sel_idx = idx;
        if update_nav_x {
            self.nav_x = (tile.rect.x as f64 + tile.rect.right() as f64) / 2.0;
        }
        self.hover_rail = None;
        self.hover_btn = "";
        self.status_note.clear();
        if old_col != FocusCol::Right {
            self.push_fx(HubFxEvent::FocusCol {
                col: FocusCol::Right,
                dir: 1,
            });
            self.push_fx(HubFxEvent::TileSelect { dir: 1 });
        } else if idx != old_idx {
            self.push_fx(HubFxEvent::TileSelect { dir });
        }
        true
    }

    pub fn select_tile(&mut self, idx: usize, update_nav_x: bool) -> bool {
        let dir = if idx >= self.detail_sel_idx { 1 } else { -1 };
        self.select_tile_with_dir(idx, update_nav_x, dir)
    }

    pub fn focus_section(&mut self, target_pane: &str) -> bool {
        let norm = normalize_hub_view(target_pane);
        let pane_rows: Vec<&LeftRow> = self.rows.iter().filter(|r| r.pane == norm).collect();
        if pane_rows.is_empty() {
            let old_col = self.focus_col;
            if old_col != FocusCol::Middle {
                self.focus_col = FocusCol::Middle;
                self.hover_btn = "";
                self.status_note.clear();
                self.push_fx(HubFxEvent::FocusCol {
                    col: FocusCol::Middle,
                    dir: if old_col == FocusCol::Rail { 1 } else { -1 },
                });
                return true;
            }
            return false;
        }
        let saved = self
            .pane_last_key
            .get(norm)
            .map(String::as_str)
            .unwrap_or("");
        let target_key = pane_rows
            .iter()
            .find(|r| r.key == saved)
            .unwrap_or(&pane_rows[0])
            .key
            .clone();
        self.select_row_key(&target_key)
    }

    pub fn move_left(&mut self, delta: isize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let idx = self
            .rows
            .iter()
            .position(|r| r.key == self.selected_key)
            .unwrap_or(0);
        let nxt = (idx as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize;
        if nxt != idx {
            let key = self.rows[nxt].key.clone();
            return self.select_row_key(&key);
        }
        false
    }

    pub fn move_tile(&mut self, dir: Dir) -> bool {
        let Some(nxt) = spatial_move(&self.hit_map.tiles, self.detail_sel_idx, dir, self.nav_x)
        else {
            return false;
        };
        let sweep = match dir {
            Dir::Left | Dir::Up => -1,
            Dir::Right | Dir::Down => 1,
        };
        self.select_tile_with_dir(nxt, matches!(dir, Dir::Left | Dir::Right), sweep)
    }

    pub fn toggle_section(&mut self) -> bool {
        if self.focus_col == FocusCol::Rail {
            return self.exit_rail();
        }
        let next = if self.focused_pane == HUB_VIEW_TREE {
            HUB_VIEW_INBOX
        } else {
            HUB_VIEW_TREE
        };
        self.focus_section(next)
    }

    fn rebuild_rows(&mut self, shown: bool, pane_changed: bool) {
        let prev_key = self.selected_key.clone();
        let prev_tile = self
            .current_tile()
            .map(|t| t.key.clone())
            .unwrap_or_default();
        self.machines = build_machine_items(&self.snapshot);
        let has_machine = |k: &str| self.machines.iter().any(|m| m.key == k);

        if shown {
            self.focus_col = FocusCol::Middle;
            self.detail_sel_idx = 0;
            self.nav_x = 0.0;
            if !self.snapshot.current_session.is_empty() {
                let cur_m = split_session_display(&self.snapshot.current_session)
                    .0
                    .unwrap_or(MACHINE_LOCAL);
                self.active_machine = if has_machine(cur_m) {
                    cur_m.to_owned()
                } else {
                    MACHINE_LOCAL.to_owned()
                };
            } else if !has_machine(&self.active_machine) {
                self.active_machine = MACHINE_LOCAL.to_owned();
            }
        } else if !self.pending_machine.is_empty() && has_machine(&self.pending_machine) {
            self.active_machine = std::mem::take(&mut self.pending_machine);
        } else if !has_machine(&self.active_machine) {
            self.active_machine = MACHINE_LOCAL.to_owned();
        }

        self.rows = build_left_rows(&self.snapshot, &self.active_machine);
        if self.rows.is_empty() {
            self.selected_key.clear();
            self.detail_sel_idx = 0;
            if self.focus_col == FocusCol::Right {
                self.focus_col = FocusCol::Middle;
            }
            return;
        }

        if shown || pane_changed {
            if self.focus_col == FocusCol::Right {
                self.focus_col = FocusCol::Middle;
            }
            self.detail_sel_idx = 0;
            self.nav_x = 0.0;
            let mut chosen: Option<&LeftRow> = None;
            if shown && !self.snapshot.current_session.is_empty() {
                let cur_sess = &self.snapshot.current_session;
                chosen = if self.focused_pane == HUB_VIEW_TREE {
                    self.rows
                        .iter()
                        .find(|r| r.kind == "session" && &r.entry.session == cur_sess)
                } else {
                    self.rows
                        .iter()
                        .find(|r| r.pane == HUB_VIEW_INBOX && &r.entry.session == cur_sess)
                };
            }
            if chosen.is_none() && !pane_changed && !prev_key.is_empty() {
                chosen = self
                    .rows
                    .iter()
                    .find(|r| r.key == prev_key && r.pane == self.focused_pane);
            }
            if chosen.is_none() {
                chosen = self.default_row(self.focused_pane);
            }
            self.selected_key = chosen.map(|r| r.key.clone()).unwrap_or_default();
            self.sync_focused_pane();
            return;
        }

        if !self.pending_select_key.is_empty()
            && self.rows.iter().any(|r| r.key == self.pending_select_key)
        {
            self.selected_key = std::mem::take(&mut self.pending_select_key);
            self.focus_col = FocusCol::Middle;
            self.detail_sel_idx = 0;
        } else if !self.rows.iter().any(|r| r.key == prev_key) {
            self.selected_key = self
                .default_row(self.focused_pane)
                .map(|r| r.key.clone())
                .unwrap_or_default();
            if self.focus_col == FocusCol::Right {
                self.focus_col = FocusCol::Middle;
            }
            self.detail_sel_idx = 0;
        }
        if self.focus_col != FocusCol::Rail {
            self.sync_focused_pane();
        }
        if self.focus_col == FocusCol::Right && !prev_tile.is_empty() {
            self.pending_tile_key = prev_tile;
        }
    }

    pub fn apply_snapshot(&mut self, msg: SnapshotMessage) -> bool {
        if self.closing {
            return false;
        }
        let shown = msg.shown;
        let view = msg.view.clone();
        let prev_err = self.snapshot.error.clone();
        self.has_snapshot = true;
        self.snapshot = StatusSnapshot::from(msg);

        let mut pane_changed = false;
        if let Some(raw_view) = view {
            let target = normalize_hub_view(&raw_view);
            pane_changed = target != self.focused_pane;
            self.focused_pane = target;
        }
        if shown || pane_changed {
            if self.peek.take().is_some() || self.mode == Mode::Peek {
                self.emit_action(json!({ "action": "peek_stop" }));
            }
            self.hiding = false;
            self.pending_select_key.clear();
            self.pending_machine.clear();
            self.optimistic_backup = None;
            self.optimistic_payload = None;
            self.anim_frame = 0;
            self.rail_scroll = 0;
            self.tree_scroll = 0;
            self.agent_scroll = 0;
            self.mode = Mode::Normal;
            self.prompt = None;
            self.confirm = None;
            self.status_note.clear();
            self.clear_hover();
            if shown {
                self.fx_events.clear();
                self.push_fx(HubFxEvent::Open);
            } else if pane_changed {
                self.push_fx(HubFxEvent::SectionSwitch {
                    to_inbox: self.focused_pane == HUB_VIEW_INBOX,
                });
            }
        } else if self.pending_action.is_some()
            && let Some(pending_payload) = self.optimistic_payload.clone()
        {
            // Keep the authoritative snapshot as rollback base and re-apply our
            // in-flight optimistic mutation so unrelated `ui_dirty` pushes don't flicker.
            self.optimistic_backup = Some(self.snapshot.clone());
            self.apply_optimistic_patch(&pending_payload);
        } else {
            self.optimistic_backup = None;
            self.optimistic_payload = None;
        }
        if !shown && !self.snapshot.error.is_empty() && self.snapshot.error != prev_err {
            self.push_fx(HubFxEvent::StatusNote { is_error: true });
        }
        if let Some(peek) = self.peek.as_mut() {
            let hc_id = peek.entry.hc_id.as_str();
            if let Some(updated) = self
                .snapshot
                .entries
                .iter()
                .find(|e| e.hc_id == hc_id && e.section != "session")
                .or_else(|| {
                    self.snapshot
                        .session_panes
                        .values()
                        .flatten()
                        .find(|p| p.hc_id == hc_id)
                })
            {
                peek.entry.state = updated.state.clone();
                if updated.window_id.is_some() {
                    peek.entry.window_id = updated.window_id;
                }
            }
        }
        self.rebuild_rows(shown, pane_changed);
        !self.hiding
    }

    pub fn apply_peek(&mut self, msg: PeekMessage) -> bool {
        if self.closing || self.mode != Mode::Peek {
            return false;
        }
        let Some(peek) = self.peek.as_mut() else {
            return false;
        };
        if !msg.hc_id.is_empty() && msg.hc_id != peek.entry.hc_id {
            return false;
        }
        match msg.op.as_str() {
            "reset" => {
                peek.reset(msg.cols, msg.rows, msg.interactive);
            }
            "data" => {
                if let Ok(bytes) = B64.decode(msg.data_b64.as_bytes()) {
                    peek.feed_bytes(&bytes);
                }
            }
            "resize" => {
                if msg.cols > 0 && msg.rows > 0 {
                    peek.resize(msg.cols, msg.rows);
                }
            }
            "closed" => {
                peek.connected = true;
                peek.closed = true;
                peek.finished = msg.finished;
                peek.typing = false;
                peek.close_reason = msg.reason;
            }
            "error" => {
                peek.connected = true;
                peek.typing = false;
                peek.error = if msg.message.is_empty() {
                    "peek stream failed".to_owned()
                } else {
                    msg.message
                };
            }
            _ => return false,
        }
        !self.hiding
    }

    pub fn apply_reply(&mut self, msg: ReplyMessage) -> bool {
        let err = msg.error.filter(|s| !s.is_empty());
        let added_m = msg.machine.unwrap_or_default();
        if let Some((pending_id, mut ok_note)) = self.pending_action.clone()
            && msg.id == Some(pending_id)
        {
            self.pending_action = None;
            self.optimistic_payload = None;
            let is_err = err.is_some();
            if is_err {
                self.pending_select_key.clear();
                self.pending_machine.clear();
                if let Some(backup) = self.optimistic_backup.take() {
                    self.snapshot = backup;
                    self.rebuild_rows(false, false);
                }
            } else {
                self.optimistic_backup = None;
                if !added_m.is_empty() {
                    self.pending_machine = added_m.clone();
                    if ok_note.starts_with("added ") {
                        ok_note = format!("added {added_m}");
                    }
                }
            }
            if !self.closing {
                if !is_err
                    && !added_m.is_empty()
                    && self.machines.iter().any(|m| m.key == added_m)
                {
                    self.pending_machine.clear();
                    self.select_machine(&added_m, self.focus_col == FocusCol::Rail);
                }
                self.status_note = err.unwrap_or(ok_note);
                if !self.status_note.is_empty() {
                    self.push_fx(HubFxEvent::StatusNote { is_error: is_err });
                }
                return !self.hiding;
            }
            return false;
        }
        if let Some(err) = err
            && !self.closing
        {
            self.pending_select_key.clear();
            self.pending_machine.clear();
            self.optimistic_payload = None;
            if let Some(backup) = self.optimistic_backup.take() {
                self.snapshot = backup;
                self.rebuild_rows(false, false);
            }
            self.status_note = err;
            self.push_fx(HubFxEvent::StatusNote { is_error: true });
            return !self.hiding;
        }
        false
    }

    pub fn cancel_mode(&mut self) -> bool {
        let prev = self.mode;
        if self.peek.take().is_some() || prev == Mode::Peek {
            self.emit_action(json!({ "action": "peek_stop" }));
        }
        self.mode = Mode::Normal;
        self.prompt = None;
        self.confirm = None;
        self.hover_btn = "";
        if prev == Mode::Peek {
            self.push_fx(HubFxEvent::PeekExit);
        } else if matches!(prev, Mode::Prompt | Mode::ConfirmRm) {
            self.push_fx(HubFxEvent::BarClose);
        }
        true
    }

    pub fn open_prompt(&mut self, prompt: PromptState, initial_text: &str) -> bool {
        let accent = match prompt.kind {
            PromptKind::New | PromptKind::AddMachine => T::GREEN,
            PromptKind::Rename | PromptKind::RenameMachine => T::MAUVE,
        };
        self.mode = Mode::Prompt;
        self.prompt = Some(prompt);
        self.confirm = None;
        if self.focus_col == FocusCol::Right {
            self.focus_col = FocusCol::Middle;
        }
        self.status_note.clear();
        self.prompt_input = Input::new(initial_text.to_owned());
        self.clear_hover();
        self.push_fx(HubFxEvent::BarOpen { accent });
        true
    }

    pub fn prompt_edited(&mut self) -> bool {
        let Some(pr) = self.prompt.as_mut() else {
            return false;
        };
        pr.error.clear();
        true
    }

    fn session_exists(&self, full: &str) -> bool {
        self.snapshot
            .entries
            .iter()
            .any(|e| e.section == "session" && e.session == full)
    }

    fn unique_random_name(&self, machine: Option<&str>) -> String {
        for _ in 0..32 {
            let cand = random_session_name();
            if !self.session_exists(&format_session_key(machine, &cand)) {
                return cand;
            }
        }
        random_session_name()
    }

    fn is_machine_offline(&self, machine: Option<&str>) -> bool {
        let Some(m) = machine else {
            return false;
        };
        self.snapshot
            .machines
            .iter()
            .find(|(name, _)| name == m)
            .is_some_and(|(_, st)| st != "connected")
    }

    pub fn submit_prompt(&mut self) -> bool {
        let Some(pr) = self.prompt.clone() else {
            return false;
        };
        let raw = self.prompt_input.value().trim().to_owned();
        let set_err = |this: &mut Self, msg: String| {
            if let Some(p) = this.prompt.as_mut() {
                p.error = msg;
            }
            this.push_fx(HubFxEvent::BarError);
            true
        };

        match pr.kind {
            PromptKind::AddMachine => {
                let parts: Vec<&str> = raw.split_whitespace().collect();
                if parts.is_empty() {
                    return set_err(self, "SSH target required".to_owned());
                }
                if parts.len() > 2 {
                    return set_err(self, "Use: <ssh-target> [name]".to_owned());
                }
                let target = parts[0].to_owned();
                let mut name: Option<String> = None;
                if parts.len() == 2 {
                    let Ok(valid) = validate_machine_name(parts[1]) else {
                        return set_err(self, "Invalid machine name".to_owned());
                    };
                    if self.machines.iter().any(|m| m.key == valid) {
                        return set_err(self, format!("{valid} already exists"));
                    }
                    name = Some(valid);
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_machine = name.clone().unwrap_or_default();
                let label = name.as_deref().unwrap_or(&target).to_owned();
                self.status_note = format!("adding {label}…");
                let mut payload = json!({ "action": "add_machine", "target": target });
                if let Some(n) = name {
                    payload["name"] = json!(n);
                }
                self.push_fx(HubFxEvent::BarClose);
                self.push_fx(HubFxEvent::StatusNote { is_error: false });
                self.run_action(payload, format!("added {label}"));
                true
            }
            PromptKind::RenameMachine => {
                let old_m = pr.machine.unwrap_or_default();
                let Ok(new_m) = validate_machine_name(&raw) else {
                    return set_err(self, "Invalid machine name".to_owned());
                };
                if new_m == old_m {
                    return self.cancel_mode();
                }
                if self.machines.iter().any(|m| m.key == new_m) {
                    return set_err(self, format!("{new_m} already exists"));
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_machine = new_m.clone();
                self.push_fx(HubFxEvent::BarClose);
                self.run_action(
                    json!({ "action": "rename_machine", "machine": old_m, "new_name": new_m }),
                    format!("renamed to {new_m}"),
                );
                true
            }
            PromptKind::New => {
                let machine = pr.machine.as_deref();
                if self.is_machine_offline(machine) {
                    return set_err(self, format!("{} is offline", machine.unwrap_or("")));
                }
                let raw_name = if raw.is_empty() {
                    self.unique_random_name(machine)
                } else {
                    raw
                };
                let Ok(short) = validate_session_name(&raw_name) else {
                    return set_err(self, "Invalid session name".to_owned());
                };
                let full = format_session_key(machine, &short);
                if self.session_exists(&full) {
                    return set_err(self, format!("{full} already exists"));
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_select_key = format!("session:{full}");
                self.push_fx(HubFxEvent::BarClose);
                self.run_action(
                    json!({ "action": "create", "session": full }),
                    format!("created {full}"),
                );
                true
            }
            PromptKind::Rename => {
                let Ok(short) = validate_session_name(&raw) else {
                    return set_err(self, "Invalid session name".to_owned());
                };
                let full = format_session_key(pr.machine.as_deref(), &short);
                if full == pr.session_key {
                    return self.cancel_mode();
                }
                if self.session_exists(&full) {
                    return set_err(self, format!("{full} already exists"));
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_select_key = format!("session:{full}");
                self.push_fx(HubFxEvent::BarClose);
                self.run_action(
                    json!({ "action": "rename", "session": pr.session_key, "new_name": short }),
                    format!("renamed to {full}"),
                );
                true
            }
        }
    }

    pub fn confirm_delete(&mut self, yes: bool) -> bool {
        let cf = self.confirm.take();
        self.mode = Mode::Normal;
        self.hover_btn = "";
        self.push_fx(HubFxEvent::BarClose);
        if yes && let Some(cf) = cf {
            self.run_action(cf.payload, cf.ok_note);
        }
        true
    }

    fn open_confirm(&mut self, cf: ConfirmState) -> bool {
        self.mode = Mode::ConfirmRm;
        self.confirm = Some(cf);
        self.clear_hover();
        self.push_fx(HubFxEvent::BarOpen { accent: T::RED });
        true
    }

    fn delete_machine(&mut self, machine: &str) -> bool {
        if machine == MACHINE_LOCAL {
            return false;
        }
        self.open_confirm(ConfirmState {
            label: "delete".to_owned(),
            target_name: machine.to_owned(),
            payload: json!({ "action": "rm_machine", "machine": machine }),
            ok_note: format!("removed {machine}"),
        })
    }

    fn delete_tile(&mut self, tile: &Tile) -> bool {
        if tile.entry.hc_id.is_empty() {
            return false;
        }
        let name = if !tile.entry.title.is_empty() {
            tile.entry.title.clone()
        } else {
            tile.entry.hc_id.clone()
        };
        self.open_confirm(ConfirmState {
            label: "close pane".to_owned(),
            target_name: name.clone(),
            payload: json!({ "action": "rm_terminal", "hc_id": tile.entry.hc_id }),
            ok_note: format!("closed {name}"),
        })
    }

    fn delete_row(&mut self, row: &LeftRow) -> bool {
        if row.kind == "task" && row.entry.state != "running" {
            self.run_action(
                json!({ "action": "rm_terminal", "hc_id": row.entry.hc_id }),
                format!("removed {}", row.entry.title),
            );
            return true;
        }
        if row.kind == "session" {
            let s = row.entry.session.clone();
            return self.open_confirm(ConfirmState {
                label: "delete".to_owned(),
                target_name: s.clone(),
                payload: json!({ "action": "rm", "session": s }),
                ok_note: format!("deleted {s}"),
            });
        }
        if row.entry.hc_id.is_empty() {
            return false;
        }
        let name = if !row.entry.app.is_empty() {
            row.entry.app.clone()
        } else if !row.entry.title.is_empty() {
            row.entry.title.clone()
        } else {
            row.entry.hc_id.clone()
        };
        self.open_confirm(ConfirmState {
            label: "delete".to_owned(),
            target_name: name.clone(),
            payload: json!({ "action": "rm_terminal", "hc_id": row.entry.hc_id }),
            ok_note: format!("killed {name}"),
        })
    }

    fn trigger_delete_target(&mut self, target: DeleteTarget) -> bool {
        match target {
            DeleteTarget::Machine(m) => {
                if m == MACHINE_LOCAL || !self.machines.iter().any(|item| item.key == m) {
                    return false;
                }
                self.select_machine(&m, true);
                self.delete_machine(&m)
            }
            DeleteTarget::LeftRow(row_key) => {
                let Some(row) = self.rows.iter().find(|r| r.key == row_key).cloned() else {
                    return false;
                };
                self.select_row_key(&row_key);
                self.delete_row(&row)
            }
            DeleteTarget::Tile(tile_key) => {
                let Some(ti) = self.hit_map.tiles.iter().position(|t| t.key == tile_key) else {
                    return false;
                };
                let tile = self.hit_map.tiles[ti].clone();
                self.select_tile(ti, true);
                self.delete_tile(&tile)
            }
        }
    }

    fn peek_entry(&mut self, e: &StatusEntry, session: &str) -> bool {
        if e.hc_id.is_empty() {
            return false;
        }
        let sess = if session.is_empty() {
            e.session.as_str()
        } else {
            session
        };
        let label = if e.section == "task" {
            e.title.as_str()
        } else if !e.app.is_empty() {
            e.app.as_str()
        } else if !e.title.is_empty() {
            e.title.as_str()
        } else {
            e.hc_id.as_str()
        };
        let title = if sess.is_empty() {
            label.to_owned()
        } else {
            format!("{sess} · {label}")
        };
        self.peek = Some(PeekState::new(e.clone(), sess.to_owned(), title));
        self.mode = Mode::Peek;
        self.prompt = None;
        self.confirm = None;
        self.status_note.clear();
        self.clear_hover();
        self.push_fx(HubFxEvent::PeekEnter);
        self.emit_action(json!({
            "action": "peek_start",
            "hc_id": e.hc_id,
        }));
        true
    }

    pub fn close_peek(&mut self) -> bool {
        if self.peek.take().is_none() && self.mode != Mode::Peek {
            return false;
        }
        self.mode = Mode::Normal;
        self.clear_hover();
        self.push_fx(HubFxEvent::PeekExit);
        self.emit_action(json!({ "action": "peek_stop" }));
        true
    }

    fn jump_from_peek(&mut self) -> bool {
        let Some(peek) = self.peek.take() else {
            self.mode = Mode::Normal;
            return true;
        };
        self.mode = Mode::Normal;
        self.clear_hover();
        self.emit_action(json!({ "action": "peek_stop" }));
        self.activate_pane(&peek.entry, &peek.session);
        false
    }

    fn enter_peek_typing(&mut self) -> bool {
        let Some(peek) = self.peek.as_mut() else {
            return false;
        };
        if !peek.interactive || peek.closed || !peek.error.is_empty() {
            return false;
        }
        peek.typing = true;
        peek.scrollback = 0;
        peek.sync_scrollback();
        self.push_fx(HubFxEvent::PeekTyping { entering: true });
        true
    }

    fn exit_peek_typing(&mut self) -> bool {
        let Some(peek) = self.peek.as_mut() else {
            return false;
        };
        if !peek.typing {
            return false;
        }
        peek.typing = false;
        peek.sync_scrollback();
        self.push_fx(HubFxEvent::PeekTyping { entering: false });
        true
    }

    fn send_peek_input(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let Some(peek) = self.peek.as_mut() else {
            return false;
        };
        if !peek.typing || !peek.interactive || peek.closed || !peek.error.is_empty() {
            return false;
        }
        let snapped = peek.scroll_to_bottom();
        self.emit_action(json!({
            "action": "peek_input",
            "data_b64": B64.encode(bytes),
        }));
        snapped
    }

    fn activate_pane(&mut self, e: &StatusEntry, session: &str) {
        if let Some(wid) = e.window_id {
            self.run_action(json!({ "action": "focus", "window_id": wid }), "");
        } else if !e.hc_id.is_empty() {
            let sess = if session.is_empty() {
                e.session.as_str()
            } else {
                session
            };
            let title = if !e.title.is_empty() {
                e.title.as_str()
            } else {
                e.app.as_str()
            };
            self.run_action(
                json!({
                    "action": "attach",
                    "hc_id": e.hc_id,
                    "session": sess,
                    "is_task": e.section == "task" || e.kind.as_deref() == Some("task"),
                    "cwd": e.cwd,
                    "title": title,
                }),
                "",
            );
        }
    }

    pub fn trigger_action(&mut self, key: &str) -> bool {
        let row = self.current_row().cloned();
        if key != "↵"
            && !actions_for(
                row.as_ref(),
                self.focus_col,
                &self.snapshot,
                &self.active_machine,
            )
            .iter()
            .any(|a| a.key == key)
        {
            return false;
        }

        if self.focus_col == FocusCol::Rail {
            return match key {
                "↵" => self.exit_rail(),
                "a" => self.open_prompt(
                    PromptState {
                        kind: PromptKind::AddMachine,
                        machine: None,
                        session_key: String::new(),
                        error: String::new(),
                    },
                    "",
                ),
                "r" if self.active_machine != MACHINE_LOCAL => {
                    let m = self.active_machine.clone();
                    self.open_prompt(
                        PromptState {
                            kind: PromptKind::RenameMachine,
                            machine: Some(m.clone()),
                            session_key: String::new(),
                            error: String::new(),
                        },
                        &m,
                    )
                }
                "x" if self.active_machine != MACHINE_LOCAL => {
                    let m = self.active_machine.clone();
                    self.delete_machine(&m)
                }
                _ => false,
            };
        }

        if key == "a" {
            let machine = (!self.active_machine.is_empty()).then(|| self.active_machine.clone());
            if self.is_machine_offline(machine.as_deref()) {
                self.status_note = format!("{} is offline", machine.as_deref().unwrap_or(""));
                return true;
            }
            return self.open_prompt(
                PromptState {
                    kind: PromptKind::New,
                    machine,
                    session_key: String::new(),
                    error: String::new(),
                },
                "",
            );
        }

        let Some(row) = row else {
            return false;
        };
        let tile = self.current_tile().cloned();

        match key {
            "↵" => {
                if let Some(t) = tile {
                    self.activate_pane(&t.entry, &t.session);
                } else if row.kind == "session" {
                    self.run_action(
                        json!({ "action": "open", "session": row.entry.session }),
                        "",
                    );
                } else {
                    self.activate_pane(&row.entry, "");
                }
                false
            }
            "p" => {
                if let Some(t) = tile {
                    self.peek_entry(&t.entry, &t.session)
                } else if row.pane == HUB_VIEW_INBOX {
                    self.peek_entry(&row.entry, "")
                } else {
                    false
                }
            }
            "t" | "|" | "-" => {
                let Some(t) = tile else {
                    return false;
                };
                let (loc, note) = match key {
                    "t" => ("tab", "created tab"),
                    "|" => ("vsplit", "split right"),
                    _ => ("hsplit", "split down"),
                };
                let mut payload = json!({
                    "action": "new_pane",
                    "session": t.session,
                    "location": loc,
                });
                if let Some(wid) = t.entry.window_id {
                    payload["window_id"] = json!(wid);
                }
                if !t.entry.cwd.is_empty() {
                    payload["cwd"] = json!(t.entry.cwd);
                }
                self.run_action(payload, note);
                true
            }
            "r" => {
                if row.kind == "session" {
                    let (sess_m, short) = split_session_display(&row.entry.session);
                    return self.open_prompt(
                        PromptState {
                            kind: PromptKind::Rename,
                            machine: sess_m.map(str::to_owned),
                            session_key: row.entry.session.clone(),
                            error: String::new(),
                        },
                        short,
                    );
                }
                if row.kind == "task" && row.entry.state != "running" {
                    let e = &row.entry;
                    self.run_action(
                        json!({
                            "action": "rerun_task",
                            "hc_id": e.hc_id,
                            "line": e.title,
                            "session": e.session,
                            "cwd": e.cwd,
                        }),
                        format!("reran {}", e.title),
                    );
                    return true;
                }
                false
            }
            "x" => {
                if let Some(t) = tile {
                    return self.delete_tile(&t);
                }
                self.delete_row(&row)
            }
            "X" => {
                let Some(t) = tile else {
                    return false;
                };
                let hc_ids: Vec<String> = if !t.tab_panes.is_empty() {
                    t.tab_panes
                } else if !t.entry.hc_id.is_empty() {
                    vec![t.entry.hc_id]
                } else {
                    Vec::new()
                };
                if hc_ids.is_empty() {
                    return false;
                }
                self.open_confirm(ConfirmState {
                    label: "close tab".to_owned(),
                    target_name: t.tab_title.clone(),
                    payload: json!({ "action": "rm_terminals", "hc_ids": hc_ids }),
                    ok_note: format!("closed tab {}", t.tab_title),
                })
            }
            _ => false,
        }
    }

    pub fn handle_interrupt(&mut self) -> bool {
        if self.mode == Mode::Peek {
            if self.peek.as_ref().is_some_and(|p| p.typing) {
                return self.send_peek_input(&[0x03]);
            }
            return self.close_peek();
        }
        if self.mode != Mode::Normal {
            return self.cancel_mode();
        }
        self.run_action(json!({ "action": "back" }), "");
        false
    }

    pub fn handle_eot(&mut self) -> bool {
        if self.mode == Mode::Peek {
            if let Some(peek) = self.peek.as_mut() {
                if peek.typing {
                    return self.send_peek_input(&[0x04]);
                }
                let step = (peek.view_h as isize / 2).max(1);
                return peek.scroll_by(-step);
            }
            return false;
        }
        if self.mode == Mode::Prompt && self.prompt.is_some() {
            self.prompt_input.handle(InputRequest::DeleteNextChar);
            return self.prompt_edited();
        }
        self.run_action(json!({ "action": "back" }), "");
        false
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.closing || self.hiding {
            return false;
        }
        if self.mode == Mode::Peek {
            return self.handle_peek_key(ev);
        }
        if self.mode == Mode::Prompt {
            return self.handle_prompt_key(ev);
        }
        if self.mode == Mode::ConfirmRm {
            let yes = matches!(ev.code, KeyCode::Char('y' | 'Y')) && !ev.mods.has_non_shift();
            return self.confirm_delete(yes);
        }

        match ev.code {
            KeyCode::Escape => {
                self.run_action(json!({ "action": "back" }), "");
                false
            }
            KeyCode::Tab | KeyCode::BackTab => self.toggle_section(),
            _ if !self.has_snapshot => false,
            KeyCode::Enter => self.trigger_action("↵"),
            KeyCode::Left => self.handle_char('h'),
            KeyCode::Down => self.handle_char('j'),
            KeyCode::Up => self.handle_char('k'),
            KeyCode::Right => self.handle_char('l'),
            KeyCode::Char(c) if !ev.mods.has_non_shift() => self.handle_char(c),
            _ => false,
        }
    }

    fn handle_peek_key(&mut self, ev: KeyEvent) -> bool {
        let Some((typing, app_cursor, view_h)) = self
            .peek
            .as_ref()
            .map(|p| (p.typing, p.parser.screen().application_cursor(), p.view_h))
        else {
            return self.close_peek();
        };

        if typing {
            if ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key && ev.code == KeyCode::Char(']') {
                return self.exit_peek_typing();
            }
            let bytes = encode_peek_key(ev, app_cursor);
            return self.send_peek_input(&bytes);
        }

        let page = (view_h.saturating_sub(2).max(1)) as isize;
        let half = (view_h / 2).max(1) as isize;
        match ev.code {
            KeyCode::Escape => self.close_peek(),
            KeyCode::Enter => self.jump_from_peek(),
            KeyCode::Up => self.peek.as_mut().is_some_and(|p| p.scroll_by(1)),
            KeyCode::Down => self.peek.as_mut().is_some_and(|p| p.scroll_by(-1)),
            KeyCode::PageUp => self.peek.as_mut().is_some_and(|p| p.scroll_by(page)),
            KeyCode::PageDown => self.peek.as_mut().is_some_and(|p| p.scroll_by(-page)),
            KeyCode::Home => self.peek.as_mut().is_some_and(PeekState::scroll_to_top),
            KeyCode::End => self.peek.as_mut().is_some_and(PeekState::scroll_to_bottom),
            KeyCode::Char('u' | 'U') if ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key => {
                self.peek.as_mut().is_some_and(|p| p.scroll_by(half))
            }
            KeyCode::Char('d' | 'D') if ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key => {
                self.peek.as_mut().is_some_and(|p| p.scroll_by(-half))
            }
            KeyCode::Char(ch) if !ev.mods.has_non_shift() => self.handle_peek_char(ch),
            _ => false,
        }
    }

    fn handle_peek_char(&mut self, ch: char) -> bool {
        match ch {
            'q' | 'p' => self.close_peek(),
            'i' => self.enter_peek_typing(),
            'k' => self.peek.as_mut().is_some_and(|p| p.scroll_by(1)),
            'j' => self.peek.as_mut().is_some_and(|p| p.scroll_by(-1)),
            'g' => self.peek.as_mut().is_some_and(PeekState::scroll_to_top),
            'G' => self.peek.as_mut().is_some_and(PeekState::scroll_to_bottom),
            _ => false,
        }
    }

    fn handle_prompt_key(&mut self, ev: KeyEvent) -> bool {
        let req = match ev.code {
            KeyCode::Escape => return self.cancel_mode(),
            KeyCode::Enter => return self.submit_prompt(),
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
            KeyCode::Char('k' | 'K') if ev.mods.ctrl => Some(InputRequest::DeleteTillEnd),
            KeyCode::Char(c) if !ev.mods.has_non_shift() && (c as u32) >= 0x20 && c != '\x7f' => {
                Some(InputRequest::InsertChar(c))
            }
            _ => None,
        };
        if let Some(r) = req
            && self.prompt_input.handle(r).is_some()
        {
            return self.prompt_edited();
        }
        false
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if self.mode == Mode::ConfirmRm {
            return self.confirm_delete(ch.eq_ignore_ascii_case(&'y'));
        }
        if ch == 'q' {
            self.run_action(json!({ "action": "back" }), "");
            return false;
        }
        if !self.has_snapshot {
            return false;
        }
        if ch == '[' {
            return self.move_machine(-1, self.focus_col == FocusCol::Rail, true);
        }
        if ch == ']' {
            return self.move_machine(1, self.focus_col == FocusCol::Rail, true);
        }

        match self.focus_col {
            FocusCol::Rail => match ch {
                'j' => self.move_machine(1, true, false),
                'k' => self.move_machine(-1, true, false),
                'l' => self.exit_rail(),
                '1'..='9' => {
                    let mi = (ch as usize) - ('1' as usize);
                    if let Some(m) = self.machines.get(mi) {
                        let target = m.key.clone();
                        if target == self.active_machine {
                            return self.exit_rail();
                        }
                        return self.select_machine(&target, true);
                    }
                    false
                }
                'a' => self.trigger_action("a"),
                'r' => self.trigger_action("r"),
                'x' => self.trigger_action("x"),
                _ => false,
            },
            FocusCol::Right => match ch {
                'h' => {
                    if self.move_tile(Dir::Left) {
                        return true;
                    }
                    self.focus_col = FocusCol::Middle;
                    self.hover_btn = "";
                    self.push_fx(HubFxEvent::FocusCol {
                        col: FocusCol::Middle,
                        dir: -1,
                    });
                    true
                }
                'j' => self.move_tile(Dir::Down),
                'k' => self.move_tile(Dir::Up),
                'l' => self.move_tile(Dir::Right),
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
                't' => self.trigger_action("t"),
                '-' => self.trigger_action("-"),
                'x' => self.trigger_action("x"),
                'X' => self.trigger_action("X"),
                _ => false,
            },
            FocusCol::Middle => match ch {
                'h' => {
                    if self.hit_map.rail_x1 > self.hit_map.rail_x0 {
                        self.focus_col = FocusCol::Rail;
                        self.hover_btn = "";
                        self.push_fx(HubFxEvent::FocusCol {
                            col: FocusCol::Rail,
                            dir: -1,
                        });
                        return true;
                    }
                    false
                }
                'l' => {
                    if !self.hit_map.tiles.is_empty() {
                        let cur_hc = self
                            .current_row()
                            .map(|r| r.entry.hc_id.as_str())
                            .unwrap_or("");
                        let idx = if cur_hc.is_empty() {
                            0
                        } else {
                            self.hit_map
                                .tiles
                                .iter()
                                .position(|t| t.entry.hc_id == cur_hc)
                                .unwrap_or(0)
                        };
                        return self.select_tile(idx, true);
                    }
                    false
                }
                'j' => self.move_left(1),
                'k' => self.move_left(-1),
                '1'..='9' => {
                    let digit = (ch as usize) - ('0' as usize);
                    if let Some(m) = self
                        .rows
                        .iter()
                        .find(|r| r.pane == self.focused_pane && r.digit == Some(digit))
                        .cloned()
                    {
                        if m.key == self.selected_key {
                            return self.trigger_action("↵");
                        }
                        return self.select_row_key(&m.key);
                    }
                    false
                }
                'a' => self.trigger_action("a"),
                'p' => self.trigger_action("p"),
                'r' => self.trigger_action("r"),
                'x' => self.trigger_action("x"),
                _ => false,
            },
        }
    }

    pub fn handle_text(&mut self, text: &str, bracketed_paste: bool) -> bool {
        if self.closing || self.hiding || text.is_empty() {
            return false;
        }
        if self.mode == Mode::Peek {
            let Some((typing, target_bp)) = self
                .peek
                .as_ref()
                .map(|p| (p.typing, p.parser.screen().bracketed_paste()))
            else {
                return self.close_peek();
            };
            if typing {
                if bracketed_paste && target_bp {
                    let mut wrapped = Vec::with_capacity(text.len() + 12);
                    wrapped.extend_from_slice(b"\x1b[200~");
                    wrapped.extend_from_slice(text.as_bytes());
                    wrapped.extend_from_slice(b"\x1b[201~");
                    return self.send_peek_input(&wrapped);
                }
                return self.send_peek_input(text.as_bytes());
            }
            let mut dirty = false;
            for ch in text.chars() {
                if self.mode != Mode::Peek || self.closing || self.hiding {
                    break;
                }
                if self.peek.as_ref().is_some_and(|p| p.typing) {
                    let mut buf = [0u8; 4];
                    let bytes = ch.encode_utf8(&mut buf).as_bytes();
                    dirty = self.send_peek_input(bytes) || dirty;
                } else {
                    dirty = self.handle_peek_char(ch) || dirty;
                }
            }
            return dirty && !self.hiding;
        }
        if self.mode == Mode::Prompt {
            if !bracketed_paste && text.contains('\x1b') {
                return self.cancel_mode();
            }
            let submit = !bracketed_paste && (text.contains('\r') || text.contains('\n'));
            let clean = printable_text(text);
            let mut dirty = false;
            if !clean.is_empty() && self.prompt.is_some() {
                for ch in clean.chars() {
                    self.prompt_input.handle(InputRequest::InsertChar(ch));
                }
                dirty = self.prompt_edited();
            }
            if submit {
                dirty = self.submit_prompt() || dirty;
            }
            return dirty;
        }

        let chars: Vec<char> = text.chars().collect();
        let mut dirty = false;
        let mut i = 0;
        while i < chars.len() {
            if self.closing || self.hiding {
                break;
            }
            let ch = chars[i];
            if self.mode == Mode::Normal
                && self.has_snapshot
                && self.focus_col == FocusCol::Middle
                && matches!(ch, 'j' | 'k')
            {
                let mut j = i + 1;
                while j < chars.len() && chars[j] == ch {
                    j += 1;
                }
                let count = (j - i) as isize;
                dirty = self.move_left(if ch == 'j' { count } else { -count }) || dirty;
                i = j;
                continue;
            }
            i += 1;
            if self.mode == Mode::Prompt {
                if (ch as u32) >= 0x20 && ch != '\x7f' && self.prompt.is_some() {
                    self.prompt_input.handle(InputRequest::InsertChar(ch));
                    dirty = self.prompt_edited() || dirty;
                } else if matches!(ch, '\r' | '\n') {
                    dirty = self.submit_prompt() || dirty;
                } else if ch == '\x1b' {
                    dirty = self.cancel_mode() || dirty;
                }
            } else {
                dirty = self.handle_char(ch) || dirty;
            }
        }
        dirty && !self.hiding
    }

    fn hit_button(&self, cx: u16, cy: u16) -> &'static str {
        self.hit_map
            .buttons
            .iter()
            .find(|&&(by, x0, x1, _)| cy == by && cx >= x0 && cx < x1)
            .map_or("", |&(_, _, _, k)| k)
    }

    fn hit_tile(&self, cx: u16, cy: u16) -> Option<usize> {
        self.hit_map.tiles.iter().position(|t| {
            cx >= t.rect.x && cx < t.rect.right() && cy >= t.rect.y && cy < t.rect.bottom()
        })
    }

    pub fn handle_mouse_wheel(&mut self, cx: u16, up: bool) -> bool {
        if self.closing || self.hiding {
            return false;
        }
        if self.mode == Mode::Peek {
            let delta = if up { 3 } else { -3 };
            return self.peek.as_mut().is_some_and(|p| p.scroll_by(delta));
        }
        if self.mode != Mode::Normal {
            return false;
        }
        let delta = if up { -1 } else { 1 };
        if self.focus_col == FocusCol::Rail
            || (cx >= self.hit_map.rail_x0 && cx < self.hit_map.rail_x1)
        {
            return self.move_machine(delta, self.focus_col == FocusCol::Rail, false);
        }
        if self.focus_col == FocusCol::Right {
            return self.move_tile(if up { Dir::Up } else { Dir::Down });
        }
        self.move_left(delta)
    }

    pub fn handle_mouse_move(&mut self, cx: u16, cy: u16) -> bool {
        if self.closing || self.hiding || !self.has_snapshot {
            return false;
        }
        if self.last_hover_cell == Some((cx, cy)) {
            return false;
        }
        self.last_hover_cell = Some((cx, cy));
        let mut n_rail: Option<String> = None;
        let mut n_left = String::new();
        let mut n_detail = String::new();
        let mut n_delete: Option<DeleteTarget> = None;
        let n_btn = self.hit_button(cx, cy);
        if self.mode == Mode::Normal && n_btn.is_empty() {
            n_delete = self.hit_map.hit_delete(cx, cy).cloned();
            if cx >= self.hit_map.rail_x0
                && cx < self.hit_map.rail_x1
                && let Some(mkey) = self.hit_map.rail_rows.get(&cy)
            {
                n_rail = Some(mkey.clone());
            } else if cx >= self.hit_map.left_x0
                && cx < self.hit_map.left_x1
                && let Some(&ri) = self.hit_map.left_rows.get(&cy)
                && let Some(row) = self.rows.get(ri)
            {
                n_left = row.key.clone();
            } else if let Some(ti) = self.hit_tile(cx, cy) {
                n_detail = self.hit_map.tiles[ti].key.clone();
            }
        }
        if n_rail == self.hover_rail
            && n_left == self.hover_left
            && n_detail == self.hover_detail
            && n_btn == self.hover_btn
            && n_delete == self.hover_delete
        {
            return false;
        }
        self.hover_rail = n_rail;
        self.hover_left = n_left;
        self.hover_detail = n_detail;
        self.hover_btn = n_btn;
        self.hover_delete = n_delete;
        true
    }

    pub fn handle_click(&mut self, cx: u16, cy: u16, right: bool) -> bool {
        if self.closing || self.hiding || !self.has_snapshot {
            return false;
        }
        if self.mode == Mode::Peek {
            if !right {
                match self.hit_button(cx, cy) {
                    "i" => return self.enter_peek_typing(),
                    "exit_type" => return self.exit_peek_typing(),
                    "↵" | "jump" => return self.jump_from_peek(),
                    "esc" | "close" => return self.close_peek(),
                    _ => {}
                }
            }
            return false;
        }
        if self.mode == Mode::Prompt {
            if !right {
                match self.hit_button(cx, cy) {
                    "↵" => return self.submit_prompt(),
                    "esc" => return self.cancel_mode(),
                    _ => {}
                }
            }
            return false;
        }
        if self.mode == Mode::ConfirmRm {
            if !right {
                return self.confirm_delete(self.hit_button(cx, cy) == "y");
            }
            return false;
        }

        if !right {
            let btn = self.hit_button(cx, cy);
            if !btn.is_empty() {
                return self.trigger_action(btn);
            }
        }

        if !right && let Some(target) = self.hit_map.hit_delete(cx, cy).cloned() {
            return self.trigger_delete_target(target);
        }

        if !right
            && cx >= self.hit_map.rail_x0
            && cx < self.hit_map.rail_x1
            && let Some(mkey) = self.hit_map.rail_rows.get(&cy).cloned()
        {
            return self.select_machine(&mkey, true);
        }

        if !right
            && let Some((sy, sx0, sx1, sess)) = self.hit_map.session_chip.clone()
            && cy == sy
            && cx >= sx0
            && cx < sx1
        {
            if let Some(key) = self
                .rows
                .iter()
                .find(|r| r.kind == "session" && r.entry.session == sess)
                .map(|r| r.key.clone())
            {
                return self.select_row_key(&key);
            }
            return false;
        }

        if cx >= self.hit_map.left_x0
            && cx < self.hit_map.left_x1
            && let Some(&ri) = self.hit_map.left_rows.get(&cy)
            && let Some(row) = self.rows.get(ri).cloned()
        {
            if right {
                return self.peek_entry(&row.entry, "");
            }
            if self.selected_key == row.key && self.focus_col == FocusCol::Middle {
                return self.trigger_action("↵");
            }
            return self.select_row_key(&row.key);
        }

        if let Some(ti) = self.hit_tile(cx, cy) {
            let tile = self.hit_map.tiles[ti].clone();
            if right {
                return self.peek_entry(&tile.entry, &tile.session);
            }
            if self.focus_col == FocusCol::Right && self.detail_sel_idx == ti {
                self.activate_pane(&tile.entry, &tile.session);
                return false;
            }
            return self.select_tile(ti, true);
        }

        if !right && cy < self.hit_map.body_y1 {
            if cx >= self.hit_map.rail_x0 && cx < self.hit_map.rail_x1 {
                if self.focus_col != FocusCol::Rail {
                    self.focus_col = FocusCol::Rail;
                    self.hover_btn = "";
                    self.status_note.clear();
                    self.push_fx(HubFxEvent::FocusCol {
                        col: FocusCol::Rail,
                        dir: -1,
                    });
                    return true;
                }
                return false;
            }
            if cx >= self.hit_map.left_x0 && cx < self.hit_map.left_x1 {
                let target = match self.hit_map.inbox_div_y {
                    Some(div_y) if cy >= div_y => HUB_VIEW_INBOX,
                    _ => HUB_VIEW_TREE,
                };
                return self.focus_section(target);
            }
            if cx >= self.hit_map.right_x0 && cx < self.hit_map.right_x1 {
                if !self.hit_map.tiles.is_empty() {
                    if self.focus_col != FocusCol::Right {
                        let idx = self.detail_sel_idx.min(self.hit_map.tiles.len() - 1);
                        return self.select_tile(idx, true);
                    }
                    return false;
                }
                if self.focus_col != FocusCol::Middle {
                    return self.exit_rail();
                }
            }
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::ui::{render_frame, render_loading_frame};
    use crate::protocol::{SplitNode, TabInfo};
    use crate::terminal::Modifiers;
    use ratatui::{buffer::Buffer, layout::Rect};

    fn sample_snapshot(shown: bool, view: Option<&str>) -> SnapshotMessage {
        let mut session_panes = HashMap::new();
        session_panes.insert(
            "dev".to_owned(),
            vec![
                StatusEntry {
                    key: "pane:t1".into(),
                    section: "pane".into(),
                    state: "working".into(),
                    kind: Some("terminal".into()),
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "dev".into(),
                    tab_title: "code".into(),
                    cwd: "/tmp/proj".into(),
                    window_id: Some(10),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    kind: Some("terminal".into()),
                    app: "nvim".into(),
                    title: "nvim".into(),
                    session: "dev".into(),
                    tab_title: "code".into(),
                    cwd: "/tmp/proj".into(),
                    window_id: Some(11),
                    hc_id: "t2".into(),
                    ..Default::default()
                },
            ],
        );

        let mut session_tabs = HashMap::new();
        session_tabs.insert(
            "dev".to_owned(),
            vec![TabInfo {
                title: "code".into(),
                panes: vec!["t1".into(), "t2".into()],
                active_hc_id: "t1".into(),
                splits: Some(SplitNode::Branch {
                    h: true,
                    bias: 0.5,
                    one: Box::new(SplitNode::Leaf("t1".into())),
                    two: Box::new(SplitNode::Leaf("t2".into())),
                }),
            }],
        );

        SnapshotMessage {
            entries: vec![
                StatusEntry {
                    key: "osc:10:".into(),
                    section: "osc".into(),
                    state: "blocked".into(),
                    kind: Some("permission".into()),
                    progress: Some(60),
                    app: "claude".into(),
                    title: "Claude".into(),
                    msg: "Run cargo test?".into(),
                    session: "dev".into(),
                    tab_title: "code".into(),
                    cwd: "/tmp/proj".into(),
                    window_id: Some(10),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "dev".into(),
                    cwd: "/tmp/proj".into(),
                    status_counts: vec![("blocked".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:prod".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:prod".into(),
                    cwd: "/srv/app".into(),
                    ..Default::default()
                },
            ],
            session_panes,
            session_tabs,
            machines: vec![("vps".into(), "connected".into())],
            error: String::new(),
            shown,
            view: view.map(str::to_owned),
            current_session: "dev".into(),
        }
    }

    fn render_and_commit(ctrl: &mut HubController, cols: u16, rows: u16) -> Option<(u16, u16)> {
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        let layout = if ctrl.has_snapshot {
            render_frame(&mut buf, area, ctrl)
        } else {
            render_loading_frame(&mut buf, area, ctrl.focused_pane, ctrl.anim_frame)
        };
        let cursor = layout.cursor_xy;
        ctrl.commit_render(
            layout.hit_map,
            layout.rail_scroll,
            layout.tree_scroll,
            layout.agent_scroll,
        );
        cursor
    }

    #[test]
    fn renders_all_widths_and_navigates_three_columns() {
        let mut ctrl = HubController::new("inbox");
        render_and_commit(&mut ctrl, 100, 24);
        assert!(ctrl.needs_animation());

        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("tree"))));
        assert_eq!(ctrl.selected_key, "session:dev");
        assert_eq!(ctrl.machines.len(), 2);

        // Wide (3 cols), medium (2 cols), narrow (1 col), and short (1-row cards) must not panic.
        for (cols, rows) in [(110, 26), (70, 18), (50, 14), (90, 6)] {
            render_and_commit(&mut ctrl, cols, rows);
        }
        render_and_commit(&mut ctrl, 110, 26);
        assert_eq!(ctrl.hit_map.tiles.len(), 2);

        // Move right into pane tiles, move to second tile, split right -> emits new_pane vsplit.
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Right);
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.detail_sel_idx, 1);
        ctrl.take_actions();
        ctrl.handle_char('|');
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["action"], "new_pane");
        assert_eq!(acts[0]["location"], "vsplit");
        assert_eq!(acts[0]["window_id"], 11);

        // Move back left twice -> Rail, switch to remote machine `vps`.
        assert!(ctrl.handle_char('h'));
        assert!(ctrl.handle_char('h'));
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert!(ctrl.handle_char('h'));
        assert_eq!(ctrl.focus_col, FocusCol::Rail);
        assert!(ctrl.handle_char('j'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.rows.len(), 1);
        assert_eq!(ctrl.rows[0].entry.session, "vps:prod");
    }

    #[test]
    fn prompt_editing_validation_and_confirm_flow() {
        let mut ctrl = HubController::new("tree");
        ctrl.apply_snapshot(sample_snapshot(true, Some("tree")));
        render_and_commit(&mut ctrl, 100, 24);
        ctrl.take_actions();

        // Open new-session prompt and attempt duplicate name "dev" -> inline error.
        assert!(ctrl.handle_char('a'));
        assert_eq!(ctrl.mode, Mode::Prompt);
        assert!(ctrl.handle_text("dev", false));
        let cursor = render_and_commit(&mut ctrl, 100, 24);
        assert!(cursor.is_some());
        assert!(ctrl.submit_prompt());
        assert_eq!(ctrl.mode, Mode::Prompt);
        assert!(
            ctrl.prompt
                .as_ref()
                .unwrap()
                .error
                .contains("already exists")
        );

        // Backspace deletes last char; Ctrl+H deletes another; Ctrl+Backspace deletes word.
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Backspace,
            mods: Modifiers::default(),
        }));
        assert_eq!(ctrl.prompt_input.value(), "de");
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Char('h'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert_eq!(ctrl.prompt_input.value(), "d");
        assert!(ctrl.handle_text("raft-old", false));
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Backspace,
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert_eq!(ctrl.prompt_input.value(), "draft-");

        // Ctrl+U clears line, type valid name, submit -> emits `create`.
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Char('u'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert!(ctrl.handle_text("feature-x", false));
        assert!(ctrl.submit_prompt());
        assert_eq!(ctrl.mode, Mode::Normal);
        let acts = ctrl.take_actions();
        assert_eq!(acts[0]["action"], "create");
        assert_eq!(acts[0]["session"], "feature-x");
        let req_id = acts[0]["id"].as_u64().unwrap();

        // Boss reply updates status_note.
        assert!(ctrl.apply_reply(ReplyMessage {
            id: Some(req_id),
            error: None,
            machine: None,
        }));
        assert_eq!(ctrl.status_note, "created feature-x");

        // Delete confirm flow (`x` -> `y`) targets the optimistically selected `feature-x`.
        assert_eq!(ctrl.selected_key, "session:feature-x");
        assert!(ctrl.handle_char('x'));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        render_and_commit(&mut ctrl, 100, 24);
        assert!(ctrl.handle_char('y'));
        assert_eq!(ctrl.mode, Mode::Normal);
        let acts = ctrl.take_actions();
        assert_eq!(acts[0]["action"], "rm");
        assert_eq!(acts[0]["session"], "feature-x");
    }

    #[test]
    fn hover_and_click_delete_buttons_across_machine_session_inbox_and_pane() {
        use crate::theme as T;
        use ratatui::style::Modifier;

        let mut ctrl = HubController::new("tree");
        ctrl.apply_snapshot(sample_snapshot(true, Some("tree")));
        let area = Rect::new(0, 0, 120, 26);

        let render_buf = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let layout = render_frame(&mut buf, area, ctrl);
            ctrl.commit_render(
                layout.hit_map,
                layout.rail_scroll,
                layout.tree_scroll,
                layout.agent_scroll,
            );
            buf
        };

        let buf = render_buf(&mut ctrl);
        // `local` machine is never deletable; remote `vps`, session `dev`, inbox `osc:10:`, and pane tiles are.
        assert!(
            !ctrl
                .hit_map
                .delete_hits
                .iter()
                .any(|h| h.target == DeleteTarget::Machine(MACHINE_LOCAL.to_owned()))
        );
        let machine_hit = ctrl
            .hit_map
            .delete_hits
            .iter()
            .find(|h| h.target == DeleteTarget::Machine("vps".to_owned()))
            .cloned()
            .expect("expected delete hit on remote machine vps");
        let sess_hit = ctrl
            .hit_map
            .delete_hits
            .iter()
            .find(|h| h.target == DeleteTarget::LeftRow("session:dev".to_owned()))
            .cloned()
            .expect("expected delete hit on session dev");
        let inbox_hit = ctrl
            .hit_map
            .delete_hits
            .iter()
            .find(|h| h.target == DeleteTarget::LeftRow("osc:10:".to_owned()))
            .cloned()
            .expect("expected delete hit on inbox agent");
        let tile_hit = ctrl
            .hit_map
            .delete_hits
            .iter()
            .find(|h| h.target == DeleteTarget::Tile("pane:t2".to_owned()))
            .cloned()
            .expect("expected delete hit on pane tile t2");

        // Unhovered cards do not render the '×' glyph.
        for h in [&machine_hit, &sess_hit, &inbox_hit, &tile_hit] {
            assert_ne!(buf[(h.x0 + 1, h.y)].symbol(), "\u{00d7}");
        }

        // Hovering a tile body reveals muted '×'; hovering directly on '×' turns it bold red.
        assert!(ctrl.handle_mouse_move(tile_hit.x0 - 2, tile_hit.y));
        let buf_row_hov = render_buf(&mut ctrl);
        let cell_muted = &buf_row_hov[(tile_hit.x0 + 1, tile_hit.y)];
        assert_eq!(cell_muted.symbol(), "\u{00d7}");
        assert_eq!(cell_muted.fg, T::OV1);

        assert!(ctrl.handle_mouse_move(tile_hit.x0 + 1, tile_hit.y));
        assert_eq!(
            ctrl.hover_delete,
            Some(DeleteTarget::Tile("pane:t2".to_owned()))
        );
        let buf_del_hov = render_buf(&mut ctrl);
        let cell_red = &buf_del_hov[(tile_hit.x0 + 1, tile_hit.y)];
        assert_eq!(cell_red.symbol(), "\u{00d7}");
        assert_eq!(cell_red.fg, T::RED);
        assert!(cell_red.modifier.contains(Modifier::BOLD));

        // 1. Clicking '×' on pane tile t2 opens close-pane confirmation.
        assert!(ctrl.handle_click(tile_hit.x0 + 1, tile_hit.y, false));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(
            ctrl.confirm.as_ref().unwrap().payload["action"],
            "rm_terminal"
        );
        assert_eq!(ctrl.confirm.as_ref().unwrap().payload["hc_id"], "t2");
        assert!(ctrl.confirm_delete(false));

        // 2. Clicking '×' on session dev opens delete-session confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(sess_hit.x0 + 1, sess_hit.y, false));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(ctrl.confirm.as_ref().unwrap().payload["action"], "rm");
        assert_eq!(ctrl.confirm.as_ref().unwrap().payload["session"], "dev");
        assert!(ctrl.confirm_delete(false));

        // 3. Clicking '×' on inbox entry opens delete-terminal confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(inbox_hit.x0 + 1, inbox_hit.y, false));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(
            ctrl.confirm.as_ref().unwrap().payload["action"],
            "rm_terminal"
        );
        assert_eq!(ctrl.confirm.as_ref().unwrap().payload["hc_id"], "t1");
        assert!(ctrl.confirm_delete(false));

        // 4. Clicking '×' on remote machine vps selects it and opens rm_machine confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(machine_hit.x0 + 1, machine_hit.y, false));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(
            ctrl.confirm.as_ref().unwrap().payload["action"],
            "rm_machine"
        );
        assert_eq!(ctrl.confirm.as_ref().unwrap().payload["machine"], "vps");
    }

    #[test]
    fn optimistic_create_delete_rename_and_error_rollback() {
        let mut ctrl = HubController::new("tree");
        let base_snap = sample_snapshot(true, Some("tree"));
        assert!(ctrl.apply_snapshot(base_snap.clone()));

        // 1. Optimistic create inserts and selects the new session immediately on frame 0.
        ctrl.run_action(
            json!({ "action": "create", "session": "fresh" }),
            "created fresh",
        );
        let acts = ctrl.take_actions();
        let req_id = acts.last().unwrap()["id"].as_u64();
        assert!(ctrl.rows.iter().any(|r| r.key == "session:fresh"));
        assert_eq!(ctrl.selected_key, "session:fresh");
        assert_eq!(ctrl.status_note, "creating fresh…");

        // Error reply rolls back the optimistic session cleanly.
        assert!(ctrl.apply_reply(ReplyMessage {
            id: req_id,
            error: Some("backend error".to_owned()),
            machine: None,
        }));
        assert!(!ctrl.rows.iter().any(|r| r.key == "session:fresh"));
        assert_eq!(ctrl.status_note, "backend error");

        // 2. Optimistic delete removes session immediately AND survives a stale mid-flight snapshot.
        ctrl.run_action(json!({ "action": "rm", "session": "dev" }), "deleted dev");
        let acts2 = ctrl.take_actions();
        let del_id = acts2.last().unwrap()["id"].as_u64();
        assert!(!ctrl.rows.iter().any(|r| r.key == "session:dev"));
        assert_eq!(ctrl.status_note, "deleting dev…");

        let mut mid_flight = base_snap.clone();
        mid_flight.shown = false;
        mid_flight.view = None;
        assert!(ctrl.apply_snapshot(mid_flight));
        assert!(
            !ctrl.rows.iter().any(|r| r.key == "session:dev"),
            "mid-flight ui_dirty snapshot must not resurrect optimistically deleted session"
        );

        assert!(ctrl.apply_reply(ReplyMessage {
            id: del_id,
            error: None,
            machine: None,
        }));
        assert_eq!(ctrl.status_note, "deleted dev");

        // 3. Optimistic pane delete prunes pane from session_panes and session_tabs on frame 0.
        assert!(ctrl.apply_snapshot(base_snap));
        ctrl.run_action(
            json!({ "action": "rm_terminal", "hc_id": "t2" }),
            "closed t2",
        );
        let dev_panes = ctrl.snapshot.session_panes.get("dev").unwrap();
        assert!(dev_panes.iter().all(|p| p.hc_id != "t2"));
        assert!(dev_panes.iter().any(|p| p.hc_id == "t1"));

        // 4. Optimistic machine delete drops vps immediately on frame 0.
        ctrl.run_action(
            json!({ "action": "rm_machine", "machine": "vps" }),
            "removed vps",
        );
        assert!(ctrl.machines.iter().all(|m| m.key != "vps"));
    }

    #[test]
    fn in_hub_vt100_peek_scrollback_typing_jump_and_close() {
        let mut ctrl = HubController::new("inbox");
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("inbox"))));
        render_and_commit(&mut ctrl, 100, 20);
        ctrl.take_actions();

        // Press `p` on inbox entry `osc:10:` (hc_id = "t1") -> opens Peek in-Hub without hiding!
        assert!(ctrl.handle_char('p'));
        assert_eq!(ctrl.mode, Mode::Peek);
        assert!(!ctrl.hiding);
        assert!(ctrl.needs_animation()); // spinner active until reset arrives
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0]["action"], "peek_start");
        assert_eq!(acts[0]["hc_id"], "t1");

        // Render connecting state (must not panic) and clamp peek_view_h = 16.
        let area = Rect::new(0, 0, 100, 20);
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, &ctrl);
        assert_eq!(layout.hit_map.peek_view_h, 16);
        ctrl.clamp_after_render(&layout.hit_map);
        ctrl.commit_render(
            layout.hit_map,
            layout.rail_scroll,
            layout.tree_scroll,
            layout.agent_scroll,
        );

        // Daemon pushes `reset` with real target dims 120x30 (larger than modal 98x16 -> 0 resize!).
        assert!(ctrl.apply_peek(PeekMessage {
            hc_id: "t1".into(),
            op: "reset".into(),
            cols: 120,
            rows: 30,
            interactive: true,
            ..Default::default()
        }));
        assert!(!ctrl.needs_animation());

        // Feed 40 ANSI-colored lines so both active-screen scrolling and vt100 scrollback engage.
        let mut payload = String::new();
        for i in 1..=40 {
            payload.push_str(&format!("\x1b[32mline-{i:02}\x1b[0m\r\n"));
        }
        payload.push_str("prompt> ");
        assert!(ctrl.apply_peek(PeekMessage {
            hc_id: "t1".into(),
            op: "data".into(),
            data_b64: B64.encode(payload.as_bytes()),
            ..Default::default()
        }));

        // Live bottom shows prompt and latest line (`line-40`), not `line-01`.
        let render_text = |ctrl: &HubController| -> (String, Option<(u16, u16)>) {
            let mut b = Buffer::empty(area);
            let l = render_frame(&mut b, area, ctrl);
            let mut out = String::new();
            for y in 0..area.height {
                for x in 0..area.width {
                    out.push_str(b[(x, y)].symbol());
                }
                out.push('\n');
            }
            (out, l.cursor_xy)
        };
        let (live_txt, live_cur) = render_text(&ctrl);
        assert!(live_cur.is_none(), "view mode hides cursor");
        assert!(
            live_txt.contains("prompt>"),
            "live bottom shows prompt:\n{live_txt}"
        );
        assert!(
            live_txt.contains("line-40"),
            "live bottom shows line-40:\n{live_txt}"
        );
        assert!(
            live_txt.contains("120×30"),
            "header displays target real size:\n{live_txt}"
        );

        // Scroll to top with `g` -> reveals `line-01` and scroll indicator.
        assert!(ctrl.handle_text("g", false));
        let (top_txt, _) = render_text(&ctrl);
        assert!(
            top_txt.contains("line-01"),
            "top scroll shows line-01:\n{top_txt}"
        );
        assert!(
            top_txt.contains("↑"),
            "header shows scrollback offset:\n{top_txt}"
        );

        // Scroll back to live bottom with `G`, enter interactive typing with `i`.
        assert!(ctrl.handle_text("G", false));
        assert!(ctrl.handle_text("i", false));
        assert!(ctrl.peek.as_ref().unwrap().typing);
        let (typing_txt, typing_cur) = render_text(&ctrl);
        assert!(
            typing_txt.contains("TYPING"),
            "typing badge visible:\n{typing_txt}"
        );
        assert!(typing_cur.is_some(), "typing mode exposes cursor position");

        // Type text + Enter + Ctrl+C -> forwarded as `peek_input` base64 without closing Peek.
        ctrl.take_actions();
        assert!(!ctrl.handle_text("ls", false));
        assert!(!ctrl.handle_key(KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers::default(),
        }));
        assert!(!ctrl.handle_interrupt());
        let in_acts = ctrl.take_actions();
        assert_eq!(in_acts.len(), 3);
        assert_eq!(in_acts[0]["action"], "peek_input");
        assert_eq!(
            B64.decode(in_acts[0]["data_b64"].as_str().unwrap())
                .unwrap(),
            b"ls"
        );
        assert_eq!(
            B64.decode(in_acts[1]["data_b64"].as_str().unwrap())
                .unwrap(),
            b"\r"
        );
        assert_eq!(
            B64.decode(in_acts[2]["data_b64"].as_str().unwrap())
                .unwrap(),
            b"\x03"
        );

        // Ctrl+] exits typing mode back to Peek view mode; Esc closes Peek in 0ms!
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Char(']'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert!(!ctrl.peek.as_ref().unwrap().typing);
        assert_eq!(ctrl.mode, Mode::Peek);
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Escape,
            mods: Modifiers::default(),
        }));
        assert_eq!(ctrl.mode, Mode::Normal);
        assert!(ctrl.peek.is_none());
        assert_eq!(ctrl.selected_key, "osc:10:"); // exact selection preserved
        let close_acts = ctrl.take_actions();
        assert_eq!(close_acts.len(), 1);
        assert_eq!(close_acts[0]["action"], "peek_stop");

        // Re-open Peek and press Enter -> emits `peek_stop` then `focus` window 10!
        assert!(ctrl.handle_char('p'));
        ctrl.take_actions();
        assert!(!ctrl.handle_key(KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers::default(),
        }));
        assert!(ctrl.hiding);
        let jump_acts = ctrl.take_actions();
        assert_eq!(jump_acts.len(), 2);
        assert_eq!(jump_acts[0]["action"], "peek_stop");
        assert_eq!(jump_acts[1]["action"], "focus");
        assert_eq!(jump_acts[1]["window_id"], 10);
    }

    #[test]
    fn clicking_anywhere_in_column_switches_focus_col() {
        let mut ctrl = HubController::new("tree");
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("tree"))));
        render_and_commit(&mut ctrl, 120, 28);
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_TREE);

        let rail_x = ctrl.hit_map.rail_x0 + 2;
        let left_x = ctrl.hit_map.left_x0 + 2;
        let right_x = ctrl.hit_map.right_x0 + 2;
        let empty_y = ctrl.hit_map.body_y1 - 2; // below cards/tiles, inside body
        let inbox_div_y = ctrl.hit_map.inbox_div_y.expect("expected inbox divider");

        // 1. Clicking empty space in Machines rail focuses Rail.
        assert!(!ctrl.hit_map.rail_rows.contains_key(&empty_y));
        assert!(ctrl.handle_click(rail_x, empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Rail);

        // 2. Clicking empty space in Details right column focuses Right.
        assert!(ctrl.handle_click(right_x, empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Right);

        // 3. Clicking empty space in Middle (below inbox divider) focuses Middle + Inbox.
        assert!(!ctrl.hit_map.left_rows.contains_key(&empty_y));
        assert!(ctrl.handle_click(left_x, empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);

        // 4. Clicking Middle header row switches back to Sessions (tree) in Middle.
        assert!(ctrl.handle_click(left_x, 0, false));
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_TREE);

        // 5. Clicking Programs divider switches to Inbox in Middle.
        assert!(ctrl.handle_click(left_x + 8, inbox_div_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);

        // 6. Clicking empty space on the bottom action bar does NOT change focus_col.
        let bar_y = ctrl.hit_map.body_y1 + 1;
        assert!(!ctrl.handle_click(right_x, bar_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
    }
}
