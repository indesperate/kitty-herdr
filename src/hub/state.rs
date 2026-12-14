use crate::hub::model::{
    ConfirmState, DeleteTarget, FocusCol, HitMap, LeftRow, MACHINE_LOCAL, MachineItem, Mode,
    PromptKind, PromptState, actions_for, build_left_rows, build_machine_items,
    has_animated_entries, other_left_pane,
};
use crate::hub::tiles::{Dir, Tile, spatial_move};
use crate::hub::ui::FrameLayout;
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_SESSIONS, HubAction, HubOutgoing, PreviewMessage, ReplyMessage,
    SnapshotMessage, StatusEntry, StatusSnapshot, normalize_hub_view,
};
use crate::session::{
    display_session, split_session_display, unused_session_name, validate_session_name,
};
use crate::terminal::{KeyCode, KeyEvent};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tui_input::{Input, InputRequest};

pub const TOAST_SLIDE_MS: u64 = 120;
pub const TOAST_SLIDE_STEP_MS: u64 = 30;
pub const TOAST_OK_TTL_MS: u64 = 2_600;
pub const TOAST_ERR_TTL_MS: u64 = 4_200;
pub const TOAST_PENDING_TTL_MS: u64 = 10_000;

#[derive(Debug, Clone)]
pub struct ToastState {
    pub text: String,
    pub is_error: bool,
    pub created_at: Instant,
    pub duration: Duration,
}

impl ToastState {
    pub fn slide_progress(&self, now: Instant) -> f64 {
        let elapsed_ms = now.saturating_duration_since(self.created_at).as_millis() as f64;
        (elapsed_ms / TOAST_SLIDE_MS as f64).clamp(0.0, 1.0)
    }
}

pub fn printable_text(text: &str) -> String {
    text.chars()
        .filter(|&c| (c as u32) >= 0x20 && c != '\x7f')
        .collect()
}

pub struct HubController {
    pub focused_pane: &'static str,
    pub top_pane: &'static str,
    pane_last_key: HashMap<&'static str, String>,
    pub snapshot: StatusSnapshot,
    pub machines: Vec<MachineItem>,
    pub active_machine: String,
    pub focus_col: FocusCol,
    pub tile_selected: bool,
    pub reveal_selection: bool,
    pub rows: Vec<LeftRow>,
    pub selected_key: String,
    pub detail_sel_idx: usize,
    pub nav_x: f64,
    pub sessions_scroll: usize,
    pub inbox_scroll: usize,
    pub panes_scroll: u16,
    pub peek_scroll: usize,
    pub hover_host: Option<String>,
    pub hover_left: String,
    pub hover_detail: String,
    pub hover_btn: &'static str,
    pub hover_delete: Option<DeleteTarget>,
    last_hover_cell: Option<(u16, u16)>,
    pub hit_map: HitMap,
    pending_tile_key: String,
    pending_select_key: String,
    pub preview: Option<PreviewMessage>,
    inspected_window_id: Option<i64>,

    pub mode: Mode,
    pub prompt: Option<PromptState>,
    pub prompt_input: Input,
    pub confirm: Option<ConfirmState>,

    pub toast: Option<ToastState>,
    pub anim_frame: usize,
    pub has_snapshot: bool,
    pub closing: bool,
    pub hiding: bool,
    next_req_id: u64,
    pending_action: Option<(u64, String)>,
    optimistic_backup: Option<StatusSnapshot>,
    optimistic_action: Option<HubAction>,
    outgoing: Vec<HubOutgoing>,
}

impl HubController {
    pub fn new(initial_view: &str) -> Self {
        let view = normalize_hub_view(initial_view);
        Self {
            focused_pane: view,
            top_pane: view,
            pane_last_key: HashMap::new(),
            snapshot: StatusSnapshot::default(),
            machines: Vec::new(),
            active_machine: MACHINE_LOCAL.to_owned(),
            focus_col: FocusCol::Left,
            tile_selected: false,
            reveal_selection: true,
            rows: Vec::new(),
            selected_key: String::new(),
            detail_sel_idx: 0,
            nav_x: 0.0,
            sessions_scroll: 0,
            inbox_scroll: 0,
            panes_scroll: 0,
            peek_scroll: 0,
            hover_host: None,
            hover_left: String::new(),
            hover_detail: String::new(),
            hover_btn: "",
            hover_delete: None,
            last_hover_cell: None,
            hit_map: HitMap::default(),
            pending_tile_key: String::new(),
            pending_select_key: String::new(),
            preview: None,
            inspected_window_id: None,
            mode: Mode::Normal,
            prompt: None,
            prompt_input: Input::default(),
            confirm: None,
            toast: None,
            anim_frame: 0,
            has_snapshot: false,
            closing: false,
            hiding: false,
            next_req_id: 0,
            pending_action: None,
            optimistic_backup: None,
            optimistic_action: None,
            outgoing: Vec::new(),
        }
    }

    pub fn take_actions(&mut self) -> Vec<HubOutgoing> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn preview_lines(&self, window_id: i64) -> Option<&[String]> {
        self.preview
            .as_ref()
            .filter(|p| p.window_id == window_id)
            .map(|p| p.lines.as_slice())
    }

    pub fn apply_preview(&mut self, msg: PreviewMessage) -> bool {
        if self.closing || self.hiding || self.inspected_window_id != Some(msg.window_id) {
            return false;
        }
        if self.preview.as_ref() == Some(&msg) {
            return false;
        }
        if self.peek_scroll > 0
            && self.hit_map.peek_bottom_anchored
            && let Some(old) = self.preview.as_ref().filter(|p| p.window_id == msg.window_id)
            && old.lines.len() > self.peek_scroll
        {
            let anchor_idx = old.lines.len() - 1 - self.peek_scroll;
            let anchor = &old.lines[anchor_idx];
            let prev = anchor_idx.checked_sub(1).map(|i| old.lines[i].as_str());
            let mut best: Option<usize> = None;
            if let Some(prev_line) = prev {
                for i in 1..msg.lines.len() {
                    if msg.lines[i] == *anchor
                        && msg.lines[i - 1] == prev_line
                        && best.is_none_or(|b| i.abs_diff(anchor_idx) < b.abs_diff(anchor_idx))
                    {
                        best = Some(i);
                    }
                }
            }
            if best.is_none() && !anchor.is_empty() {
                for (i, line) in msg.lines.iter().enumerate() {
                    if line == anchor
                        && best.is_none_or(|b| i.abs_diff(anchor_idx) < b.abs_diff(anchor_idx))
                    {
                        best = Some(i);
                    }
                }
            }
            if let Some(new_idx) = best {
                self.peek_scroll = msg.lines.len().saturating_sub(1 + new_idx);
            }
        }
        self.preview = Some(msg);
        true
    }

    #[cfg(test)]
    fn toast_text(&self) -> &str {
        self.toast.as_ref().map_or("", |t| t.text.as_str())
    }

    pub fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        let text = text.into();
        if text.is_empty() {
            self.toast = None;
            return;
        }
        let ttl_ms = if is_error {
            TOAST_ERR_TTL_MS
        } else if text.ends_with('…') {
            TOAST_PENDING_TTL_MS
        } else {
            TOAST_OK_TTL_MS
        };
        self.toast = Some(ToastState {
            text,
            is_error,
            created_at: Instant::now(),
            duration: Duration::from_millis(ttl_ms),
        });
    }

    pub fn clear_toast(&mut self) {
        self.toast = None;
    }

    pub fn tick_toast(&mut self, now: Instant) -> bool {
        let Some(t) = self.toast.as_ref() else {
            return false;
        };
        if now.saturating_duration_since(t.created_at) >= t.duration {
            self.clear_toast();
            return true;
        }
        false
    }

    pub fn toast_next_deadline(&self, now: Instant) -> Option<Instant> {
        let t = self.toast.as_ref()?;
        let elapsed = now.saturating_duration_since(t.created_at);
        if elapsed >= t.duration {
            return Some(now);
        }
        if elapsed < Duration::from_millis(TOAST_SLIDE_MS) {
            return Some(now + Duration::from_millis(TOAST_SLIDE_STEP_MS));
        }
        Some(t.created_at + t.duration)
    }

    fn emit_action(&mut self, action: HubAction) {
        self.outgoing.push(HubOutgoing::from(action));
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
        if self.focus_col == FocusCol::Panes
            || (self.focus_col == FocusCol::Peek && self.tile_selected)
        {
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
        self.mode == Mode::Normal && has_animated_entries(&self.snapshot)
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % 1260;
    }

    pub fn clamp_after_render(&mut self, hit_map: &HitMap) -> bool {
        let mut dirty = false;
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
        if self.focus_col == FocusCol::Panes {
            if tiles.is_empty() {
                self.focus_col = FocusCol::Left;
                self.tile_selected = false;
                self.detail_sel_idx = 0;
                dirty = true;
            } else if self.detail_sel_idx >= tiles.len() {
                self.detail_sel_idx = tiles.len() - 1;
                dirty = true;
            }
        } else if self.focus_col == FocusCol::Peek {
            if self.rows.is_empty() {
                self.focus_col = FocusCol::Left;
                self.tile_selected = false;
                dirty = true;
            } else if self.tile_selected {
                if tiles.is_empty() {
                    self.tile_selected = false;
                    self.detail_sel_idx = 0;
                    dirty = true;
                } else if self.detail_sel_idx >= tiles.len() {
                    self.detail_sel_idx = tiles.len() - 1;
                    dirty = true;
                }
            }
        }
        dirty
    }

    pub fn commit_render(&mut self, layout: FrameLayout) -> Option<(u16, u16)> {
        self.hit_map = layout.hit_map;
        self.sessions_scroll = layout.sessions_scroll;
        self.inbox_scroll = layout.inbox_scroll;
        self.panes_scroll = layout.panes_scroll;
        self.peek_scroll = layout.peek_scroll;
        self.reveal_selection = false;
        if !self.hiding && self.inspected_window_id != layout.inspected_window_id {
            self.inspected_window_id = layout.inspected_window_id;
            self.peek_scroll = 0;
            if self
                .preview
                .as_ref()
                .is_some_and(|p| Some(p.window_id) != layout.inspected_window_id)
            {
                self.preview = None;
            }
            self.emit_action(HubAction::Inspect {
                window_id: layout.inspected_window_id,
            });
        }
        layout.cursor_xy
    }

    fn sync_focused_pane(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        self.pane_last_key.insert(row.pane, row.key);
        if row.pane != self.focused_pane {
            self.focused_pane = row.pane;
            self.emit_action(HubAction::SetView {
                view: self.focused_pane,
            });
        }
    }

    pub fn clear_hover(&mut self) {
        self.hover_host = None;
        self.hover_left.clear();
        self.hover_detail.clear();
        self.hover_btn = "";
        self.hover_delete = None;
        self.last_hover_cell = None;
    }

    pub fn begin_hide(&mut self) {
        self.hiding = true;
        self.preview = None;
        if self.inspected_window_id.take().is_some() {
            self.emit_action(HubAction::Inspect { window_id: None });
        }
        self.clear_toast();
        self.clear_hover();
    }

    pub fn run_action(&mut self, action: HubAction, ok_note: impl Into<String>) {
        if matches!(action, HubAction::Peek { .. }) {
            self.clear_hover();
            self.emit_action(action);
            return;
        }
        if matches!(
            action,
            HubAction::Back
                | HubAction::Focus { .. }
                | HubAction::Open { .. }
                | HubAction::Attach { .. }
        ) {
            self.begin_hide();
            self.emit_action(action);
            return;
        }
        self.next_req_id += 1;
        let id = self.next_req_id;
        self.pending_action = Some((id, ok_note.into()));
        if self.has_snapshot && Self::is_optimistic_action(&action) {
            if self.optimistic_backup.is_none() {
                self.optimistic_backup = Some(self.snapshot.clone());
            }
            self.optimistic_action = Some(action.clone());
            if let Some(note) = Self::optimistic_status_note(&action) {
                self.set_toast(note, false);
            }
            if self.apply_optimistic_patch(&action) {
                self.rebuild_rows(false, false);
            }
        } else if let Some(note) = Self::optimistic_status_note(&action) {
            self.set_toast(note, false);
        }
        self.outgoing.push(HubOutgoing {
            id: Some(id),
            action,
        });
    }

    fn is_optimistic_action(action: &HubAction) -> bool {
        matches!(
            action,
            HubAction::RmTerminal { .. }
                | HubAction::Rm { .. }
                | HubAction::Create { .. }
                | HubAction::Rename { .. }
        )
    }

    fn optimistic_status_note(action: &HubAction) -> Option<String> {
        match action {
            HubAction::RmTerminal { .. } => Some("deleting…".to_owned()),
            HubAction::Rm { session } => Some(format!("deleting {session}…")),
            HubAction::Create { session } => Some(format!("creating {session}…")),
            HubAction::Rename { new_name, .. } => Some(format!("renaming to {new_name}…")),
            HubAction::NewPane { location, .. } => match *location {
                "vsplit" => Some("splitting right…".to_owned()),
                "hsplit" => Some("splitting down…".to_owned()),
                _ => Some("creating tab…".to_owned()),
            },
            _ => None,
        }
    }

    fn apply_optimistic_patch(&mut self, action: &HubAction) -> bool {
        match action {
            HubAction::RmTerminal { hc_id } => self.prune_optimistic_terminal(hc_id),
            HubAction::Rm { session } if !session.is_empty() => {
                self.snapshot.entries.retain(|e| e.session != *session);
                self.snapshot.session_panes.remove(session);
                self.snapshot.session_tabs.remove(session);
                true
            }
            HubAction::Create { session } if !session.is_empty() => {
                if !self
                    .snapshot
                    .entries
                    .iter()
                    .any(|e| e.section == "session" && e.session == *session)
                {
                    self.snapshot.entries.push(StatusEntry {
                        key: format!("session:{session}"),
                        section: "session".to_owned(),
                        state: "detached".to_owned(),
                        session: session.clone(),
                        ..StatusEntry::default()
                    });
                }
                self.snapshot
                    .session_panes
                    .entry(session.clone())
                    .or_default();
                self.pending_select_key = format!("session:{session}");
                true
            }
            HubAction::Rename { session, new_name }
                if !session.is_empty() && !new_name.is_empty() =>
            {
                let new_sess = display_session(split_session_display(session).0, new_name);
                if new_sess == *session {
                    return false;
                }
                for e in &mut self.snapshot.entries {
                    if e.session == *session {
                        e.session = new_sess.clone();
                        if e.section == "session" {
                            e.key = format!("session:{new_sess}");
                        }
                    }
                }
                if let Some(mut panes) = self.snapshot.session_panes.remove(session) {
                    for p in &mut panes {
                        p.session = new_sess.clone();
                    }
                    self.snapshot.session_panes.insert(new_sess.clone(), panes);
                }
                if let Some(tabs) = self.snapshot.session_tabs.remove(session) {
                    self.snapshot.session_tabs.insert(new_sess.clone(), tabs);
                }
                self.pending_select_key = format!("session:{new_sess}");
                true
            }
            _ => false,
        }
    }

    fn prune_optimistic_terminal(&mut self, target: &str) -> bool {
        if target.is_empty() {
            return false;
        }
        self.snapshot
            .entries
            .retain(|e| e.section == "session" || e.hc_id != target);
        let mut emptied: HashSet<String> = HashSet::new();
        self.snapshot.session_panes.retain(|sess, panes| {
            let had = !panes.is_empty();
            panes.retain(|p| p.hc_id != target);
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
                tab.panes.retain(|id| id != target);
                if tab.panes.len() != before {
                    tab.splits = None;
                    if tab.active_hc_id == target {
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

    fn default_row(&self, pane: &'static str) -> Option<&LeftRow> {
        self.rows
            .iter()
            .find(|r| r.pane == pane)
            .or_else(|| self.rows.first())
    }

    pub fn select_machine(&mut self, machine_key: &str) -> bool {
        if !self.machines.iter().any(|m| m.key == machine_key) {
            return false;
        }
        let changed = self.active_machine != machine_key || self.focus_col != FocusCol::Left;
        self.active_machine = machine_key.to_owned();
        self.focus_col = FocusCol::Left;
        self.tile_selected = false;
        self.reveal_selection = true;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        self.sessions_scroll = 0;
        self.inbox_scroll = 0;
        self.panes_scroll = 0;
        self.peek_scroll = 0;
        self.hover_host = None;
        self.hover_left.clear();
        self.hover_detail.clear();
        self.hover_btn = "";
        self.rows = build_left_rows(&self.snapshot, &self.active_machine, self.top_pane);
        if self.rows.is_empty() {
            self.selected_key.clear();
            let pane_switched = self.focused_pane != HUB_VIEW_SESSIONS;
            if pane_switched {
                self.focused_pane = HUB_VIEW_SESSIONS;
                self.emit_action(HubAction::SetView {
                    view: HUB_VIEW_SESSIONS,
                });
            }
            return changed || pane_switched;
        }
        self.selected_key = self
            .default_row(self.focused_pane)
            .map(|r| r.key.clone())
            .unwrap_or_default();
        self.sync_focused_pane();
        changed
    }

    pub fn move_machine(&mut self, delta: isize) -> bool {
        let len = self.machines.len();
        if len <= 1 {
            return false;
        }
        let idx = self
            .machines
            .iter()
            .position(|m| m.key == self.active_machine)
            .unwrap_or(0);
        let nxt = (idx as isize + delta).rem_euclid(len as isize) as usize;
        if nxt != idx || self.focus_col != FocusCol::Left {
            let key = self.machines[nxt].key.clone();
            return self.select_machine(&key);
        }
        false
    }

    pub fn select_row_key(&mut self, key: &str) -> bool {
        let row_changed = self.selected_key != key;
        let changed = row_changed || self.focus_col != FocusCol::Left;
        self.selected_key = key.to_owned();
        self.focus_col = FocusCol::Left;
        self.tile_selected = false;
        self.reveal_selection = true;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        if row_changed {
            self.panes_scroll = 0;
            self.peek_scroll = 0;
        }
        self.hover_host = None;
        self.hover_detail.clear();
        self.hover_btn = "";
        self.sync_focused_pane();
        changed
    }

    pub fn select_tile(&mut self, idx: usize, update_nav_x: bool) -> bool {
        let Some(tile) = self.hit_map.tiles.get(idx) else {
            return false;
        };
        let tile_changed = self.detail_sel_idx != idx || !self.tile_selected;
        self.focus_col = FocusCol::Panes;
        self.tile_selected = true;
        self.reveal_selection = true;
        self.detail_sel_idx = idx;
        if tile_changed {
            self.peek_scroll = 0;
        }
        if update_nav_x {
            let r = tile.layout_rect;
            self.nav_x = (r.x as f64 + r.right() as f64) / 2.0;
        }
        self.hover_host = None;
        self.hover_btn = "";
        true
    }

    pub fn focus_section(&mut self, target_pane: &str) -> bool {
        let norm = normalize_hub_view(target_pane);
        let pane_rows: Vec<&LeftRow> = self.rows.iter().filter(|r| r.pane == norm).collect();
        if pane_rows.is_empty() {
            if self.focus_col != FocusCol::Left {
                self.focus_col = FocusCol::Left;
                self.tile_selected = false;
                self.hover_btn = "";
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
        self.select_tile(nxt, matches!(dir, Dir::Left | Dir::Right))
    }

    pub fn toggle_section(&mut self) -> bool {
        let next = if self.focused_pane == HUB_VIEW_SESSIONS {
            HUB_VIEW_INBOX
        } else {
            HUB_VIEW_SESSIONS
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
            self.focus_col = FocusCol::Left;
            self.tile_selected = false;
            self.reveal_selection = true;
            self.detail_sel_idx = 0;
            self.nav_x = 0.0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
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
        } else if !has_machine(&self.active_machine) {
            self.active_machine = MACHINE_LOCAL.to_owned();
        }

        self.rows = build_left_rows(&self.snapshot, &self.active_machine, self.top_pane);
        if self.rows.is_empty() {
            self.selected_key.clear();
            self.tile_selected = false;
            self.detail_sel_idx = 0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
            if self.focus_col != FocusCol::Left {
                self.focus_col = FocusCol::Left;
            }
            if self.focused_pane != HUB_VIEW_SESSIONS {
                self.focused_pane = HUB_VIEW_SESSIONS;
                self.emit_action(HubAction::SetView {
                    view: HUB_VIEW_SESSIONS,
                });
            }
            return;
        }

        if shown || pane_changed {
            if self.focus_col != FocusCol::Left {
                self.focus_col = FocusCol::Left;
            }
            self.tile_selected = false;
            self.reveal_selection = true;
            self.detail_sel_idx = 0;
            self.nav_x = 0.0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
            let mut chosen: Option<&LeftRow> = None;
            if shown && !self.snapshot.current_session.is_empty() {
                let cur_sess = &self.snapshot.current_session;
                chosen = if self.focused_pane == HUB_VIEW_SESSIONS {
                    self.rows
                        .iter()
                        .find(|r| r.is_session() && &r.entry.session == cur_sess)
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
            self.focus_col = FocusCol::Left;
            self.tile_selected = false;
            self.reveal_selection = true;
            self.detail_sel_idx = 0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
        } else if !self.rows.iter().any(|r| r.key == prev_key) {
            self.selected_key = self
                .default_row(self.focused_pane)
                .map(|r| r.key.clone())
                .unwrap_or_default();
            if self.focus_col != FocusCol::Left {
                self.focus_col = FocusCol::Left;
            }
            self.tile_selected = false;
            self.reveal_selection = true;
            self.detail_sel_idx = 0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
        }
        self.sync_focused_pane();
        if (self.focus_col == FocusCol::Panes
            || (self.focus_col == FocusCol::Peek && self.tile_selected))
            && !prev_tile.is_empty()
        {
            self.pending_tile_key = prev_tile;
        }
    }

    pub fn apply_snapshot(&mut self, msg: SnapshotMessage) -> bool {
        if self.closing {
            return false;
        }
        let SnapshotMessage {
            mut snapshot,
            shown,
            view,
        } = msg;
        snapshot.machines.retain(|(name, _)| !name.is_empty());
        let prev_err = std::mem::take(&mut self.snapshot.error);
        self.has_snapshot = true;
        self.snapshot = snapshot;

        let mut pane_changed = false;
        if let Some(raw_view) = view {
            let target = normalize_hub_view(&raw_view);
            pane_changed = target != self.focused_pane || target != self.top_pane;
            self.focused_pane = target;
            self.top_pane = target;
        } else if shown {
            self.top_pane = self.focused_pane;
        }
        if shown || pane_changed {
            self.hiding = false;
            self.pending_select_key.clear();
            self.optimistic_backup = None;
            self.optimistic_action = None;
            self.anim_frame = 0;
            self.sessions_scroll = 0;
            self.inbox_scroll = 0;
            self.panes_scroll = 0;
            self.peek_scroll = 0;
            self.reveal_selection = true;
            self.mode = Mode::Normal;
            self.prompt = None;
            self.confirm = None;
            self.clear_toast();
            self.clear_hover();
        } else if self.pending_action.is_some()
            && let Some(pending_action) = self.optimistic_action.clone()
        {
            // Keep the authoritative snapshot as rollback base and re-apply our
            // in-flight optimistic mutation so unrelated `ui_dirty` pushes don't flicker.
            self.optimistic_backup = Some(self.snapshot.clone());
            self.apply_optimistic_patch(&pending_action);
        } else {
            self.optimistic_backup = None;
            self.optimistic_action = None;
        }
        if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
            let err = self.snapshot.error.clone();
            self.set_toast(err, true);
        }
        self.rebuild_rows(shown, pane_changed);
        !self.hiding
    }

    pub fn apply_reply(&mut self, msg: ReplyMessage) -> bool {
        let err = msg.error.filter(|s| !s.is_empty());
        if let Some((pending_id, ok_note)) = self.pending_action.clone()
            && msg.id == Some(pending_id)
        {
            self.pending_action = None;
            self.optimistic_action = None;
            let is_err = err.is_some();
            if is_err {
                self.pending_select_key.clear();
                if let Some(backup) = self.optimistic_backup.take() {
                    self.snapshot = backup;
                    self.rebuild_rows(false, false);
                }
            } else {
                self.optimistic_backup = None;
            }
            if !self.closing {
                self.set_toast(err.unwrap_or(ok_note), is_err);
                return !self.hiding;
            }
            return false;
        }
        if let Some(err) = err
            && !self.closing
        {
            self.pending_select_key.clear();
            self.optimistic_action = None;
            if let Some(backup) = self.optimistic_backup.take() {
                self.snapshot = backup;
                self.rebuild_rows(false, false);
            }
            self.set_toast(err, true);
            return !self.hiding;
        }
        false
    }

    pub fn cancel_mode(&mut self) -> bool {
        self.mode = Mode::Normal;
        self.prompt = None;
        self.confirm = None;
        self.hover_btn = "";
        true
    }

    pub fn open_prompt(&mut self, prompt: PromptState, initial_text: &str) -> bool {
        self.mode = Mode::Prompt;
        self.prompt = Some(prompt);
        self.confirm = None;
        if self.focus_col == FocusCol::Panes {
            self.focus_col = FocusCol::Left;
        }
        self.clear_toast();
        self.prompt_input = Input::new(initial_text.to_owned());
        self.clear_hover();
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
            true
        };

        match pr.kind {
            PromptKind::New => {
                let machine = pr.machine.as_deref();
                if self.is_machine_offline(machine) {
                    return set_err(self, format!("{} is offline", machine.unwrap_or("")));
                }
                let raw_name = if raw.is_empty() {
                    unused_session_name(|name| self.session_exists(&display_session(machine, name)))
                } else {
                    raw
                };
                let Ok(short) = validate_session_name(&raw_name) else {
                    return set_err(self, "Invalid session name".to_owned());
                };
                let full = display_session(machine, &short);
                if self.session_exists(&full) {
                    return set_err(self, format!("{full} already exists"));
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_select_key = format!("session:{full}");
                self.run_action(
                    HubAction::Create {
                        session: full.clone(),
                    },
                    format!("created {full}"),
                );
                true
            }
            PromptKind::Rename => {
                let Ok(short) = validate_session_name(&raw) else {
                    return set_err(self, "Invalid session name".to_owned());
                };
                let full = display_session(pr.machine.as_deref(), &short);
                if full == pr.session_key {
                    return self.cancel_mode();
                }
                if self.session_exists(&full) {
                    return set_err(self, format!("{full} already exists"));
                }
                self.mode = Mode::Normal;
                self.prompt = None;
                self.pending_select_key = format!("session:{full}");
                self.run_action(
                    HubAction::Rename {
                        session: pr.session_key,
                        new_name: short,
                    },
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
        if yes && let Some(cf) = cf {
            self.run_action(cf.action, cf.ok_note);
        }
        true
    }

    fn open_confirm(&mut self, cf: ConfirmState) -> bool {
        self.mode = Mode::ConfirmRm;
        self.confirm = Some(cf);
        self.clear_toast();
        self.clear_hover();
        true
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
            target_name: name.clone(),
            action: HubAction::RmTerminal {
                hc_id: tile.entry.hc_id.clone(),
            },
            ok_note: format!("deleted {name}"),
        })
    }

    fn delete_row(&mut self, row: &LeftRow) -> bool {
        if row.is_session() {
            let s = row.entry.session.clone();
            return self.open_confirm(ConfirmState {
                target_name: s.clone(),
                action: HubAction::Rm { session: s.clone() },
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
            target_name: name.clone(),
            action: HubAction::RmTerminal {
                hc_id: row.entry.hc_id.clone(),
            },
            ok_note: format!("deleted {name}"),
        })
    }

    fn trigger_delete_target(&mut self, target: DeleteTarget) -> bool {
        match target {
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

    fn peek_entry(&mut self, e: &StatusEntry) -> bool {
        if e.hc_id.is_empty() {
            return false;
        }
        self.run_action(
            HubAction::Peek {
                hc_id: e.hc_id.clone(),
            },
            "",
        );
        false
    }

    fn activate_pane(&mut self, e: &StatusEntry, session: &str) {
        if let Some(wid) = e.window_id {
            self.run_action(HubAction::Focus { window_id: wid }, "");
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
                HubAction::Attach {
                    hc_id: e.hc_id.clone(),
                    session: sess.to_owned(),
                    cwd: e.cwd.clone(),
                    title: title.to_owned(),
                },
                "",
            );
        }
    }

    pub fn trigger_action(&mut self, key: &str) -> bool {
        let row = self.current_row().cloned();
        if key != "↵"
            && !actions_for(row.as_ref(), self.focus_col, &self.snapshot)
                .iter()
                .any(|a| a.key == key)
        {
            return false;
        }

        if key == "a" && self.focus_col != FocusCol::Panes {
            let machine = (!self.active_machine.is_empty()).then(|| self.active_machine.clone());
            if self.is_machine_offline(machine.as_deref()) {
                self.set_toast(
                    format!("{} is offline", machine.as_deref().unwrap_or("")),
                    true,
                );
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
                } else if self.focus_col == FocusCol::Peek
                    && let Some(entry) = self.hit_map.inspected_entry.clone()
                {
                    let sess = self.hit_map.inspected_session.clone();
                    self.activate_pane(&entry, &sess);
                } else if row.is_session() {
                    self.run_action(
                        HubAction::Open {
                            session: row.entry.session,
                        },
                        "",
                    );
                } else {
                    self.activate_pane(&row.entry, "");
                }
                false
            }
            "p" => {
                if let Some(t) = tile {
                    self.peek_entry(&t.entry)
                } else if self.focus_col == FocusCol::Peek
                    && let Some(entry) = self.hit_map.inspected_entry.clone()
                {
                    self.peek_entry(&entry)
                } else if row.pane == HUB_VIEW_INBOX {
                    self.peek_entry(&row.entry)
                } else {
                    false
                }
            }
            "a" | "|" | "-" => {
                let Some(t) = tile else {
                    return false;
                };
                let (location, note) = match key {
                    "a" => ("tab", "created tab"),
                    "|" => ("vsplit", "split right"),
                    _ => ("hsplit", "split down"),
                };
                self.run_action(
                    HubAction::NewPane {
                        session: t.session,
                        location,
                        window_id: t.entry.window_id,
                        cwd: (!t.entry.cwd.is_empty()).then_some(t.entry.cwd),
                    },
                    note,
                );
                true
            }
            "r" => {
                if row.is_session() {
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
                false
            }
            "x" => {
                if let Some(t) = tile {
                    return self.delete_tile(&t);
                }
                self.delete_row(&row)
            }
            _ => false,
        }
    }

    pub fn handle_interrupt(&mut self) -> bool {
        if self.mode != Mode::Normal {
            return self.cancel_mode();
        }
        self.run_action(HubAction::Back, "");
        false
    }

    pub fn handle_eot(&mut self) -> bool {
        if self.mode == Mode::Prompt && self.prompt.is_some() {
            self.prompt_input.handle(InputRequest::DeleteNextChar);
            return self.prompt_edited();
        }
        self.run_action(HubAction::Back, "");
        false
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.closing || self.hiding {
            return false;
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
                self.run_action(HubAction::Back, "");
                false
            }
            KeyCode::Tab | KeyCode::BackTab => self.toggle_section(),
            _ if !self.has_snapshot => false,
            KeyCode::Enter => self.trigger_action("↵"),
            KeyCode::Left => self.handle_char('h'),
            KeyCode::Down => self.handle_char('j'),
            KeyCode::Up => self.handle_char('k'),
            KeyCode::Right => self.handle_char('l'),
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
                        if !self.tile_selected {
                            let target_hc = self
                                .hit_map
                                .inspected_entry
                                .as_ref()
                                .map(|e| e.hc_id.as_str())
                                .unwrap_or("");
                            let idx = if target_hc.is_empty() {
                                self.first_visible_tile_idx()
                            } else {
                                self.hit_map
                                    .tiles
                                    .iter()
                                    .position(|t| t.entry.hc_id == target_hc)
                                    .unwrap_or_else(|| self.first_visible_tile_idx())
                            };
                            return self.select_tile(idx, true);
                        }
                        self.focus_col = FocusCol::Panes;
                        self.hover_btn = "";
                        return true;
                    }
                    self.focus_col = FocusCol::Left;
                    self.tile_selected = false;
                    self.hover_btn = "";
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
                    self.hover_btn = "";
                    true
                }
                'j' => self.move_tile(Dir::Down),
                'k' => self.move_tile(Dir::Up),
                'l' => {
                    if self.move_tile(Dir::Right) {
                        return true;
                    }
                    self.focus_col = FocusCol::Peek;
                    self.hover_btn = "";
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
                        let cur_hc = self
                            .current_row()
                            .map(|r| r.entry.hc_id.as_str())
                            .unwrap_or("");
                        let idx = if cur_hc.is_empty() {
                            self.first_visible_tile_idx()
                        } else {
                            self.hit_map
                                .tiles
                                .iter()
                                .position(|t| t.entry.hc_id == cur_hc)
                                .unwrap_or_else(|| self.first_visible_tile_idx())
                        };
                        return self.select_tile(idx, true);
                    }
                    if self.current_row().is_some() {
                        self.focus_col = FocusCol::Peek;
                        self.hover_btn = "";
                        return true;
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
                && matches!(self.focus_col, FocusCol::Left | FocusCol::Peek)
                && matches!(ch, 'j' | 'k')
            {
                let mut j = i + 1;
                while j < chars.len() && chars[j] == ch {
                    j += 1;
                }
                let count = j - i;
                let stepped = if self.focus_col == FocusCol::Left {
                    let signed = count as isize;
                    self.move_left(if ch == 'j' { signed } else { -signed })
                } else {
                    self.step_peek_scroll(ch == 'k', count)
                };
                dirty = stepped || dirty;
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
            t.is_visible()
                && cx >= t.rect.x
                && cx < t.rect.right()
                && cy >= t.rect.y
                && cy < t.rect.bottom()
        })
    }

    fn first_visible_tile_idx(&self) -> usize {
        self.hit_map
            .tiles
            .iter()
            .position(Tile::is_visible)
            .unwrap_or(0)
    }

    fn left_pane_at_y(&self, cy: u16) -> &'static str {
        match self.hit_map.left_div_y {
            Some(div_y) if cy >= div_y => other_left_pane(self.top_pane),
            _ => self.top_pane,
        }
    }

    fn step_panes_scroll(&mut self, up: bool) -> bool {
        let snaps = &self.hit_map.panes_snap_ys;
        if snaps.len() <= 1 {
            return false;
        }
        let pos = snaps
            .iter()
            .rposition(|&s| s <= self.panes_scroll)
            .unwrap_or(0);
        let next_pos = if up {
            pos.saturating_sub(1)
        } else {
            (pos + 1).min(snaps.len() - 1)
        };
        let next_scroll = snaps[next_pos];
        if next_scroll != self.panes_scroll {
            self.panes_scroll = next_scroll;
            return true;
        }
        false
    }

    fn step_left_pane_scroll(&mut self, pane: &str, up: bool) -> bool {
        let (scroll, max_s) = if pane == HUB_VIEW_SESSIONS {
            (&mut self.sessions_scroll, self.hit_map.sessions_max_scroll)
        } else {
            (&mut self.inbox_scroll, self.hit_map.inbox_max_scroll)
        };
        let next = if up {
            scroll.saturating_sub(1)
        } else {
            scroll.saturating_add(1).min(max_s)
        };
        if next != *scroll {
            *scroll = next;
            return true;
        }
        false
    }

    fn step_peek_scroll(&mut self, up: bool, step: usize) -> bool {
        let max_s = self.hit_map.peek_max_scroll;
        if max_s == 0 || step == 0 {
            return false;
        }
        let cur = self.peek_scroll.min(max_s);
        let increase = if self.hit_map.peek_bottom_anchored {
            up
        } else {
            !up
        };
        let next = if increase {
            cur.saturating_add(step).min(max_s)
        } else {
            cur.saturating_sub(step)
        };
        if next != self.peek_scroll {
            self.peek_scroll = next;
            return true;
        }
        false
    }

    fn jump_peek_edge(&mut self, top: bool) -> bool {
        let max_s = self.hit_map.peek_max_scroll;
        if max_s == 0 {
            return false;
        }
        let target = if self.hit_map.peek_bottom_anchored {
            if top { max_s } else { 0 }
        } else if top {
            0
        } else {
            max_s
        };
        if target != self.peek_scroll {
            self.peek_scroll = target;
            return true;
        }
        false
    }

    pub fn handle_mouse_wheel(&mut self, cx: u16, cy: u16, up: bool) -> bool {
        if self.closing || self.hiding || self.mode != Mode::Normal || !self.has_snapshot {
            return false;
        }
        if cy >= self.hit_map.body_y0.saturating_sub(1) && cy <= self.hit_map.body_y1 {
            if cx >= self.hit_map.left_x0 && cx < self.hit_map.left_x1 {
                let hovered = self.left_pane_at_y(cy);
                return self.step_left_pane_scroll(hovered, up);
            }
            if cx >= self.hit_map.panes_x0 && cx < self.hit_map.panes_x1 {
                return self.step_panes_scroll(up);
            }
            if cx >= self.hit_map.peek_x0 && cx < self.hit_map.peek_x1 {
                return self.step_peek_scroll(up, 3);
            }
        }
        false
    }

    pub fn handle_mouse_move(&mut self, cx: u16, cy: u16) -> bool {
        if self.closing || self.hiding || !self.has_snapshot {
            return false;
        }
        if self.last_hover_cell == Some((cx, cy)) {
            return false;
        }
        self.last_hover_cell = Some((cx, cy));
        let mut n_host: Option<String> = None;
        let mut n_left = String::new();
        let mut n_detail = String::new();
        let mut n_delete: Option<DeleteTarget> = None;
        let n_btn = self.hit_button(cx, cy);
        if self.mode == Mode::Normal && n_btn.is_empty() {
            n_delete = self.hit_map.hit_delete(cx, cy).cloned();
            if let Some(mkey) = self.hit_map.hit_host_pill(cx, cy) {
                n_host = Some(mkey.to_owned());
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
        if n_host == self.hover_host
            && n_left == self.hover_left
            && n_detail == self.hover_detail
            && n_btn == self.hover_btn
            && n_delete == self.hover_delete
        {
            return false;
        }
        self.hover_host = n_host;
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
        if self.mode == Mode::Prompt {
            if !right {
                match self.hit_button(cx, cy) {
                    "↵" => return self.submit_prompt(),
                    "esc" => return self.cancel_mode(),
                    _ => {}
                }
                if self.hit_map.modal_rect.is_some() && !self.hit_map.in_modal(cx, cy) {
                    return self.cancel_mode();
                }
            }
            return false;
        }
        if self.mode == Mode::ConfirmRm {
            if !right {
                match self.hit_button(cx, cy) {
                    "y" => return self.confirm_delete(true),
                    "n" => return self.confirm_delete(false),
                    _ => {}
                }
                if self.hit_map.modal_rect.is_some() && !self.hit_map.in_modal(cx, cy) {
                    return self.confirm_delete(false);
                }
            }
            return false;
        }

        if !right && self.hit_map.hit_toast(cx, cy) {
            self.clear_toast();
            return true;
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

        if !right && let Some(mkey) = self.hit_map.hit_host_pill(cx, cy).map(str::to_owned) {
            return self.select_machine(&mkey);
        }

        if cx >= self.hit_map.left_x0
            && cx < self.hit_map.left_x1
            && let Some(&ri) = self.hit_map.left_rows.get(&cy)
            && let Some(row) = self.rows.get(ri).cloned()
        {
            if right {
                return self.peek_entry(&row.entry);
            }
            if self.selected_key == row.key && self.focus_col == FocusCol::Left {
                return self.trigger_action("↵");
            }
            return self.select_row_key(&row.key);
        }

        if let Some(ti) = self.hit_tile(cx, cy) {
            let tile = self.hit_map.tiles[ti].clone();
            if right {
                return self.peek_entry(&tile.entry);
            }
            if self.focus_col == FocusCol::Panes && self.detail_sel_idx == ti {
                self.activate_pane(&tile.entry, &tile.session);
                return false;
            }
            return self.select_tile(ti, true);
        }

        if cy >= self.hit_map.body_y0.saturating_sub(1) && cy < self.hit_map.body_y1 {
            if right && cx >= self.hit_map.peek_x0 && cx < self.hit_map.peek_x1 {
                if let Some(entry) = self.hit_map.inspected_entry.clone() {
                    return self.peek_entry(&entry);
                }
                return false;
            }
            if !right {
                if cx >= self.hit_map.left_x0 && cx < self.hit_map.left_x1 {
                    let target = self.left_pane_at_y(cy);
                    return self.focus_section(target);
                }
                if cx >= self.hit_map.panes_x0
                    && cx < self.hit_map.panes_x1
                    && !self.hit_map.tiles.is_empty()
                    && self.focus_col != FocusCol::Panes
                {
                    let cur_vis = self
                        .hit_map
                        .tiles
                        .get(self.detail_sel_idx)
                        .is_some_and(Tile::is_visible);
                    let idx = if cur_vis {
                        self.detail_sel_idx
                    } else {
                        self.first_visible_tile_idx()
                    };
                    return self.select_tile(idx, true);
                }
                if cx >= self.hit_map.peek_x0
                    && cx < self.hit_map.peek_x1
                    && self.current_row().is_some()
                    && self.focus_col != FocusCol::Peek
                {
                    self.focus_col = FocusCol::Peek;
                    self.hover_host = None;
                    self.hover_btn = "";
                    return true;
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
                    app: "claude".into(),
                    title: "claude".into(),
                    session: "dev".into(),
                    cwd: "/tmp/proj".into(),
                    window_id: Some(10),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    app: "nvim".into(),
                    title: "nvim".into(),
                    session: "dev".into(),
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

        let snapshot = StatusSnapshot {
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
            current_session: "dev".into(),
        };
        SnapshotMessage {
            snapshot,
            shown,
            view: view.map(str::to_owned),
        }
    }

    fn render_and_commit(ctrl: &mut HubController, cols: u16, rows: u16) -> Option<(u16, u16)> {
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        let layout = if ctrl.has_snapshot {
            render_frame(&mut buf, area, ctrl)
        } else {
            render_loading_frame(&mut buf, area, ctrl.anim_frame)
        };
        ctrl.commit_render(layout)
    }

    #[test]
    fn renders_all_widths_and_navigates_columns_and_hosts() {
        let mut ctrl = HubController::new("inbox");
        render_and_commit(&mut ctrl, 100, 24);
        assert!(ctrl.needs_animation());

        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
        assert_eq!(ctrl.selected_key, "session:dev");
        assert_eq!(ctrl.machines.len(), 2);

        // Wide, narrow, and short 3-column layouts must not panic.
        for (cols, rows) in [(136, 28), (104, 24), (70, 18), (50, 14), (90, 6)] {
            render_and_commit(&mut ctrl, cols, rows);
        }
        render_and_commit(&mut ctrl, 136, 28);
        assert_eq!(ctrl.hit_map.tiles.len(), 2);
        assert_eq!(ctrl.hit_map.host_pills.len(), 2);

        // Move right into pane tiles, move to second tile, split right -> emits new_pane vsplit.
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.detail_sel_idx, 1);
        ctrl.take_actions();
        ctrl.handle_char('|');
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        assert_eq!(
            acts[0].action,
            HubAction::NewPane {
                session: "dev".into(),
                location: "vsplit",
                window_id: Some(11),
                cwd: Some("/tmp/proj".into()),
            }
        );

        // Move back left twice -> Left, then `]` switches to remote machine `vps`.
        assert!(ctrl.handle_char('h'));
        assert!(ctrl.handle_char('h'));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_char(']'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.rows.len(), 1);
        assert_eq!(ctrl.rows[0].entry.session, "vps:prod");
    }

    #[test]
    fn prompt_editing_validation_and_confirm_flow() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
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
        assert_eq!(
            acts[0].action,
            HubAction::Create {
                session: "feature-x".into(),
            }
        );
        let req_id = acts[0].id.unwrap();

        // Boss reply updates status_note.
        assert!(ctrl.apply_reply(ReplyMessage {
            id: Some(req_id),
            error: None,
        }));
        assert_eq!(ctrl.toast_text(), "created feature-x");

        // Delete confirm flow (`x` -> `y`) targets the optimistically selected `feature-x`.
        assert_eq!(ctrl.selected_key, "session:feature-x");
        assert!(ctrl.handle_char('x'));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        render_and_commit(&mut ctrl, 100, 24);
        ctrl.take_actions();
        assert!(ctrl.handle_char('y'));
        assert_eq!(ctrl.mode, Mode::Normal);
        let acts = ctrl.take_actions();
        assert_eq!(
            acts[0].action,
            HubAction::Rm {
                session: "feature-x".into(),
            }
        );
    }

    #[test]
    fn hover_and_click_delete_buttons_across_session_inbox_and_pane() {
        use crate::theme as T;
        use ratatui::style::Modifier;

        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        let area = Rect::new(0, 0, 120, 26);

        let render_buf = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let layout = render_frame(&mut buf, area, ctrl);
            ctrl.commit_render(layout);
            buf
        };

        let buf = render_buf(&mut ctrl);
        // Session `dev`, inbox `osc:10:`, and pane tiles expose hover delete targets.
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
        for h in [&sess_hit, &inbox_hit, &tile_hit] {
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
            ctrl.confirm.as_ref().unwrap().action,
            HubAction::RmTerminal { hc_id: "t2".into() }
        );
        assert!(ctrl.confirm_delete(false));

        // 2. Clicking '×' on session dev opens delete-session confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(sess_hit.x0 + 1, sess_hit.y, false));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(
            ctrl.confirm.as_ref().unwrap().action,
            HubAction::Rm {
                session: "dev".into()
            }
        );
        assert!(ctrl.confirm_delete(false));

        // 3. Clicking '×' on inbox entry opens delete-terminal confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(inbox_hit.x0 + 1, inbox_hit.y, false));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        assert_eq!(
            ctrl.confirm.as_ref().unwrap().action,
            HubAction::RmTerminal { hc_id: "t1".into() }
        );
        assert!(ctrl.confirm_delete(false));
    }

    #[test]
    fn optimistic_create_delete_rename_and_error_rollback() {
        let mut ctrl = HubController::new("sessions");
        let base_snap = sample_snapshot(true, Some("sessions"));
        assert!(ctrl.apply_snapshot(base_snap.clone()));

        // 1. Optimistic create inserts and selects the new session immediately on frame 0.
        ctrl.run_action(
            HubAction::Create {
                session: "fresh".into(),
            },
            "created fresh",
        );
        let acts = ctrl.take_actions();
        let req_id = acts.last().unwrap().id;
        assert!(ctrl.rows.iter().any(|r| r.key == "session:fresh"));
        assert_eq!(ctrl.selected_key, "session:fresh");
        assert_eq!(ctrl.toast_text(), "creating fresh…");

        // Error reply rolls back the optimistic session cleanly.
        assert!(ctrl.apply_reply(ReplyMessage {
            id: req_id,
            error: Some("backend error".to_owned()),
        }));
        assert!(!ctrl.rows.iter().any(|r| r.key == "session:fresh"));
        assert_eq!(ctrl.toast_text(), "backend error");

        // 2. Optimistic delete removes session immediately AND survives a stale mid-flight snapshot.
        ctrl.run_action(
            HubAction::Rm {
                session: "dev".into(),
            },
            "deleted dev",
        );
        let acts2 = ctrl.take_actions();
        let del_id = acts2.last().unwrap().id;
        assert!(!ctrl.rows.iter().any(|r| r.key == "session:dev"));
        assert_eq!(ctrl.toast_text(), "deleting dev…");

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
        }));
        assert_eq!(ctrl.toast_text(), "deleted dev");

        // 3. Optimistic pane delete prunes pane from session_panes and session_tabs on frame 0.
        assert!(ctrl.apply_snapshot(base_snap));
        ctrl.run_action(HubAction::RmTerminal { hc_id: "t2".into() }, "closed t2");
        let dev_panes = ctrl.snapshot.session_panes.get("dev").unwrap();
        assert!(dev_panes.iter().all(|p| p.hc_id != "t2"));
        assert!(dev_panes.iter().any(|p| p.hc_id == "t1"));
    }

    #[test]
    fn peek_preserves_hub_state_and_emits_peek_action() {
        let mut ctrl = HubController::new("inbox");
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("inbox"))));
        render_and_commit(&mut ctrl, 100, 20);
        let init_acts = ctrl.take_actions();
        assert!(init_acts.iter().any(|a| {
            a.action
                == HubAction::Inspect {
                    window_id: Some(10),
                }
        }));

        // Press `p` on inbox entry `osc:10:` (hc_id = "t1") -> emits `peek` while keeping Hub state.
        let prev_sel = ctrl.selected_key.clone();
        assert!(!ctrl.handle_char('p'));
        assert!(!ctrl.hiding);
        assert_eq!(ctrl.selected_key, prev_sel);
        assert_eq!(ctrl.mode, Mode::Normal);
        let acts = ctrl.take_actions();
        assert_eq!(
            acts.iter().map(|a| &a.action).collect::<Vec<_>>(),
            vec![&HubAction::Peek { hc_id: "t1".into() }]
        );

        // In sessions view, right-clicking a pane tile emits `peek` without hiding or moving selection.
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
        render_and_commit(&mut ctrl, 100, 20);
        assert!(ctrl.handle_char('l'));
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);
        ctrl.take_actions();
        let tile = ctrl.hit_map.tiles[1].clone();
        assert!(!ctrl.handle_click(tile.rect.x, tile.rect.y, true));
        assert!(!ctrl.hiding);
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);
        let acts = ctrl.take_actions();
        assert_eq!(
            acts.last().unwrap().action,
            HubAction::Peek {
                hc_id: tile.entry.hc_id
            }
        );

        // In Panes column, `a` creates a new tab and `t` is unused.
        assert!(!ctrl.handle_char('t'));
        assert!(ctrl.handle_char('a'));
        assert_eq!(ctrl.mode, Mode::Normal);
        let tab_acts = ctrl.take_actions();
        assert!(matches!(
            tab_acts.last().map(|a| &a.action),
            Some(HubAction::NewPane {
                location: "tab",
                ..
            })
        ));
    }

    #[test]
    fn floating_modals_slide_in_toasts_and_top_host_bar() {
        use ratatui::style::Color;

        let mut ctrl = HubController::new("sessions");
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
        render_and_commit(&mut ctrl, 120, 26);

        // 1. Attached 2-row top host bar renders machine tabs on rows 0..2 without `[` / `]` buttons;
        //    `[` / `]` keys still cycle machines from any column and both cap/body rows are clickable.
        assert_eq!(ctrl.hit_map.host_pills.len(), 2);
        assert_eq!(ctrl.hit_map.host_bar_h, 2);
        assert_eq!(ctrl.active_machine, "");
        assert!(ctrl.handle_char(']'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_char('['));
        assert_eq!(ctrl.active_machine, "");

        assert!(
            !ctrl.hit_map.buttons.iter().any(|b| b.3 == "[" || b.3 == "]"),
            "Host Bar must not render clickable `[` or `]` buttons"
        );
        let (py, px0, _px1, _) = ctrl
            .hit_map
            .host_pills
            .iter()
            .find(|p| p.3 == "vps")
            .cloned()
            .expect("vps host pill hitbox");
        assert_eq!(py, 0);

        let mut ibuf = Buffer::empty(Rect::new(0, 0, 120, 26));
        let _ = render_frame(&mut ibuf, Rect::new(0, 0, 120, 26), &ctrl);
        let host_cap_row: String = (0..120).map(|x| ibuf[(x, 0)].symbol()).collect();
        let host_body_row: String = (0..120).map(|x| ibuf[(x, 1)].symbol()).collect();
        assert!(
            !host_body_row.contains('[') && !host_body_row.contains(']'),
            "Host Bar row must not contain `[` or `]` chrome:\n{host_body_row}"
        );
        // Active machine (`local`) carries glowing CYAN top cap; inactive (`vps`) uses standard cap; Row 1 has hairline rule.
        assert!(
            host_cap_row.contains(crate::theme::VG_TAB_TL_CYAN)
                && host_cap_row.contains(crate::theme::VG_TAB_TOP_CYAN),
            "expected CYAN top accent cap on active machine:\n{host_cap_row:?}"
        );
        assert!(
            host_cap_row.contains(crate::theme::VG_TAB_TL),
            "expected standard top cap on inactive machine:\n{host_cap_row:?}"
        );
        assert!(
            host_body_row.contains(crate::theme::VG_TAB_RULE),
            "expected bottom hairline rule on Row 1:\n{host_body_row:?}"
        );
        // Three independent precision glass boxes sit directly below the 2-row Host Bar (row 2).
        let top_boxes: String = (0..120).map(|x| ibuf[(x, 2)].symbol()).collect();
        assert_eq!(top_boxes.matches(crate::theme::VG_FRAME_TL).count(), 3);
        assert_eq!(top_boxes.matches(crate::theme::VG_FRAME_TR).count(), 3);
        assert_eq!(ibuf[(0, 2)].fg, crate::theme::CYAN);

        let pills_local = ctrl.hit_map.host_pills.clone();
        // Clicking Row 1 (body) selects vps; clicking Row 0 (top cap) selects local; wheel on Row 1 cycles.
        assert!(ctrl.handle_click(px0 + 1, py + 1, false));
        assert_eq!(ctrl.active_machine, "vps");
        render_and_commit(&mut ctrl, 120, 26);
        assert_eq!(
            ctrl.hit_map.host_pills, pills_local,
            "selecting another machine must not shift host pill widths or positions"
        );
        let (ly, lx0, _, _) = ctrl
            .hit_map
            .host_pills
            .iter()
            .find(|p| p.3.is_empty())
            .cloned()
            .expect("local host pill hitbox");
        assert!(ctrl.handle_click(lx0 + 1, ly, false));
        assert_eq!(ctrl.active_machine, "");
        // Mouse wheel over Host Bar must not switch active host.
        assert!(!ctrl.handle_mouse_wheel(lx0 + 1, 1, false));
        assert_eq!(ctrl.active_machine, "");
        assert!(!ctrl.handle_mouse_wheel(lx0 + 1, 0, true));
        assert_eq!(ctrl.active_machine, "");

        ctrl.focus_col = FocusCol::Panes;
        render_and_commit(&mut ctrl, 120, 26);
        assert!(ctrl.handle_char(']'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_char('['));
        assert_eq!(ctrl.active_machine, "");

        // 2. Prompt opens as a floating centered modal preserving Reset backdrop; outside click cancels.
        assert!(ctrl.handle_char('a'));
        assert_eq!(ctrl.mode, Mode::Prompt);
        let area = Rect::new(0, 0, 120, 26);
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, &ctrl);
        let modal = layout.hit_map.modal_rect.expect("prompt modal_rect");
        assert!(modal.x > 10 && modal.y > 4);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
        assert_eq!(buf[(modal.x, modal.y)].bg, Color::Reset);
        assert_eq!(buf[(modal.x + 1, modal.y + 1)].bg, Color::Reset);
        let cur = layout.cursor_xy.expect("prompt cursor");
        assert!(cur.0 > modal.x && cur.0 < modal.right() && cur.1 > modal.y && cur.1 < modal.bottom());
        assert_eq!(buf[(cur.0, cur.1)].bg, crate::theme::TILE_BG);
        ctrl.commit_render(layout);
        assert!(ctrl.handle_click(0, 0, false));
        assert_eq!(ctrl.mode, Mode::Normal);

        // 3. Confirm opens as a floating centered modal on Color::Reset; outside click cancels.
        assert!(ctrl.handle_char('x'));
        assert_eq!(ctrl.mode, Mode::ConfirmRm);
        let mut cf_buf = Buffer::empty(area);
        let cf_layout = render_frame(&mut cf_buf, area, &ctrl);
        let cf_modal = cf_layout.hit_map.modal_rect.expect("confirm modal_rect");
        assert_eq!(cf_buf[(cf_modal.x, cf_modal.y)].bg, Color::Reset);
        assert_eq!(cf_buf[(cf_modal.x + 2, cf_modal.y + 2)].bg, Color::Reset);
        ctrl.commit_render(cf_layout);
        assert!(ctrl.handle_click(0, 0, false));
        assert_eq!(ctrl.mode, Mode::Normal);

        // 4. Floating top-right slide-in toast renders at body_y0 inside right border, click & TTL dismiss.
        ctrl.set_toast("created fresh", false);
        assert!(ctrl.toast.is_some());
        if let Some(t) = ctrl.toast.as_mut() {
            t.created_at = Instant::now() - Duration::from_millis(TOAST_SLIDE_MS + 50);
        }
        let mut toast_buf = Buffer::empty(area);
        let t_layout = render_frame(&mut toast_buf, area, &ctrl);
        let tr = t_layout.hit_map.toast_rect.expect("floating toast_rect");
        assert_eq!(tr.y, t_layout.hit_map.body_y0);
        assert!(tr.right() < area.width);
        assert_eq!(
            toast_buf[(area.width - 1, tr.y)].symbol(),
            crate::theme::VG_FRAME_V.to_string()
        );
        ctrl.commit_render(t_layout);
        assert!(ctrl.handle_click(tr.x + 1, tr.y, false));
        assert!(ctrl.toast.is_none());
        assert!(ctrl.toast_text().is_empty());

        ctrl.set_toast("renamed to dev2", false);
        let expired = ctrl.toast.as_ref().unwrap().created_at
            + Duration::from_millis(TOAST_OK_TTL_MS + 10);
        assert!(ctrl.tick_toast(expired));
        assert!(ctrl.toast.is_none());
    }

    #[test]
    fn clicking_anywhere_in_column_switches_focus_col() {
        let mut ctrl = HubController::new("sessions");
        assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
        render_and_commit(&mut ctrl, 130, 28);
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

        let left_x = ctrl.hit_map.left_x0 + 2;
        let panes_x = ctrl.hit_map.panes_x0 + 2;
        let peek_x = ctrl.hit_map.panes_x1 + 4;
        let panes_empty_y = ctrl.hit_map.body_y1 - 2;
        let left_div_y = ctrl.hit_map.left_div_y.expect("expected left divider");
        let top_empty_y = left_div_y - 2;
        let header_y = ctrl.hit_map.body_y0 - 1;

        // 1. Clicking empty space inside the Panes box focuses Panes.
        assert!(ctrl.handle_click(panes_x, panes_empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);

        // 2. Clicking empty space inside the spacious Top box (Sessions) focuses Left + Sessions.
        assert!(!ctrl.hit_map.left_rows.contains_key(&top_empty_y));
        assert!(ctrl.handle_click(left_x, top_empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

        // 3. Clicking the Bottom box header/divider switches to Inbox in Left.
        assert!(ctrl.handle_click(left_x + 8, left_div_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);

        // 4. Clicking Left column top header row switches back to Sessions.
        assert!(ctrl.handle_click(left_x, header_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

        // 5. Clicking inside the 3rd Peek box focuses FocusCol::Peek.
        assert!(ctrl.handle_click(peek_x, panes_empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Peek);
        assert!(!ctrl.handle_click(peek_x, panes_empty_y, false));

        // 6. Clicking empty space on the bottom action bar does NOT change focus_col.
        let bar_y = ctrl.hit_map.body_y1 + 1;
        let bar_empty_x = ctrl.hit_map.panes_x1.saturating_sub(4);
        assert!(!ctrl.handle_click(bar_empty_x, bar_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Peek);
    }

    #[test]
    fn empty_host_focuses_sessions_and_skips_empty_inbox_and_panes() {
        let mut snap = sample_snapshot(true, Some("inbox"));
        snap.snapshot
            .machines
            .push(("empty".into(), "connected".into()));

        let mut ctrl = HubController::new("inbox");
        assert!(ctrl.apply_snapshot(snap));
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
        render_and_commit(&mut ctrl, 120, 24);

        // Switching to a remote machine with 0 sessions and 0 inbox items focuses Sessions
        // (`a  new session`) instead of leaving focus on empty Inbox.
        assert!(ctrl.select_machine("empty"));
        assert_eq!(ctrl.active_machine, "empty");
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.selected_key.is_empty());
        render_and_commit(&mut ctrl, 120, 24);

        // Empty Inbox and empty Panes remain unfocusable; `a` creates a session on `empty`.
        assert!(!ctrl.toggle_section());
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(!ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_char('a'));
        assert_eq!(ctrl.mode, Mode::Prompt);
        assert_eq!(
            ctrl.prompt.as_ref().and_then(|p| p.machine.as_deref()),
            Some("empty")
        );
    }
}
