use crate::hub::model::{
    ConfirmState, DeleteTarget, FocusCol, FrameLayout, HitMap, Hover, LeftRow, MACHINE_LOCAL,
    MachineItem, Mode, PromptKind, PromptState, SearchState, actions_for, build_left_rows,
    build_machine_items, has_animated_entries, other_left_pane, right_actions_for,
    tucked_hidden_count,
};
use crate::hub::pending::{PendingChanges, resulting_session};
use crate::hub::search::{SearchEngine, SearchTarget};
use crate::hub::tiles::{Dir, Tile, spatial_move};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS, HubAction, HubOutgoing, PreviewMessage,
    ReplyMessage, SnapshotMessage, StatusEntry, StatusSnapshot, normalize_hub_view,
    normalize_left_pane,
};
use crate::session::{
    display_session, split_session_display, unused_session_name, validate_session_name,
};
use crate::terminal::{KeyCode, KeyEvent};
use ratatui::layout::Position;
use std::cell::RefCell;
use std::collections::HashMap;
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

pub struct HubController {
    pub focused_pane: &'static str,
    pub top_pane: &'static str,
    preferred_pane: &'static str,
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
    pub hover: Hover,
    pub peek_tile_key: String,
    pub hit_map: HitMap,
    pending_tile_key: String,
    preview_cache: HashMap<i64, Vec<String>>,
    inspected_window_id: Option<i64>,
    pub(crate) search_engine: RefCell<SearchEngine>,

    pub mode: Mode,
    pub toast: Option<ToastState>,
    pub anim_frame: usize,
    pub has_snapshot: bool,
    pub hiding: bool,
    next_req_id: u64,
    pending: PendingChanges,
    outgoing: Vec<HubOutgoing>,
}

impl HubController {
    pub fn new(initial_view: &str) -> Self {
        let view = normalize_hub_view(initial_view);
        let left_pane = normalize_left_pane(initial_view);
        let mode = if view == HUB_VIEW_SEARCH {
            Mode::Search(SearchState::new(false))
        } else {
            Mode::Normal
        };
        Self {
            focused_pane: left_pane,
            top_pane: left_pane,
            preferred_pane: left_pane,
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
            hover: Hover::default(),
            peek_tile_key: String::new(),
            hit_map: HitMap::default(),
            pending_tile_key: String::new(),
            preview_cache: HashMap::new(),
            inspected_window_id: None,
            search_engine: RefCell::new(SearchEngine::default()),
            mode,
            toast: None,
            anim_frame: 0,
            has_snapshot: false,
            hiding: false,
            next_req_id: 0,
            pending: PendingChanges::default(),
            outgoing: Vec::new(),
        }
    }

    pub fn take_actions(&mut self) -> Vec<HubOutgoing> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn inspected_window_id(&self) -> Option<i64> {
        self.inspected_window_id
    }

    pub fn preview_lines(&self, window_id: i64) -> Option<&[String]> {
        self.preview_cache.get(&window_id).map(Vec::as_slice)
    }

    fn prune_preview_cache(&mut self) {
        self.preview_cache.retain(|&wid, _| {
            self.snapshot
                .entries
                .iter()
                .any(|e| e.window_id == Some(wid))
                || self
                    .snapshot
                    .session_panes
                    .values()
                    .flatten()
                    .any(|p| p.window_id == Some(wid))
        });
    }

    pub fn apply_preview(&mut self, msg: PreviewMessage) -> bool {
        if self.hiding || self.inspected_window_id != Some(msg.window_id) {
            return false;
        }
        if self.preview_cache.get(&msg.window_id) == Some(&msg.lines) {
            return false;
        }
        if self.peek_scroll > 0
            && self.hit_map.peek_bottom_anchored
            && let Some(old_lines) = self.preview_cache.get(&msg.window_id)
            && old_lines.len() > self.peek_scroll
        {
            let anchor_idx = old_lines.len() - 1 - self.peek_scroll;
            let anchor = &old_lines[anchor_idx];
            let prev = anchor_idx.checked_sub(1).map(|i| old_lines[i].as_str());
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
        self.preview_cache.insert(msg.window_id, msg.lines);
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
        if self.hiding {
            return None;
        }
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

    pub fn current_row(&self) -> Option<&LeftRow> {
        self.rows.iter().find(|r| r.key == self.selected_key)
    }

    pub fn has_tile_selection(&self) -> bool {
        self.focus_col == FocusCol::Panes
            || (self.focus_col == FocusCol::Peek && self.tile_selected)
    }

    pub fn current_tile(&self) -> Option<&Tile> {
        if self.has_tile_selection() {
            self.hit_map.tiles.get(self.detail_sel_idx)
        } else {
            None
        }
    }

    pub fn needs_animation(&self) -> bool {
        if self.hiding {
            return false;
        }
        if !self.has_snapshot {
            return true;
        }
        matches!(self.mode, Mode::Normal | Mode::Search(_)) && has_animated_entries(&self.snapshot)
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % crate::theme::ANIM_CYCLE;
    }

    pub fn clamp_after_render(&mut self, hit_map: &HitMap) -> bool {
        let key = std::mem::take(&mut self.pending_tile_key);
        if matches!(self.mode, Mode::Search(_)) || !self.has_tile_selection() {
            return false;
        }
        if hit_map.tiles.is_empty() {
            if self.focus_col == FocusCol::Panes {
                self.focus_col = FocusCol::Left;
            }
            self.tile_selected = false;
            self.detail_sel_idx = 0;
            return true;
        }
        let index = if key.is_empty() {
            None
        } else {
            hit_map.tiles.iter().position(|t| t.key == key)
        }
        .unwrap_or_else(|| self.detail_sel_idx.min(hit_map.tiles.len() - 1));
        let changed = index != self.detail_sel_idx;
        self.detail_sel_idx = index;
        changed
    }

    pub fn commit_render(&mut self, layout: FrameLayout) -> Option<(u16, u16)> {
        self.hit_map = layout.hit_map;
        if !self.peek_tile_key.is_empty()
            && !self
                .hit_map
                .tiles
                .iter()
                .any(|t| t.key == self.peek_tile_key)
        {
            self.peek_tile_key.clear();
        }
        if let Mode::Search(s) = &mut self.mode {
            s.scroll = layout.search_scroll;
            s.reveal_selection = false;
        } else {
            self.sessions_scroll = layout.sessions_scroll;
            self.inbox_scroll = layout.inbox_scroll;
            self.panes_scroll = layout.panes_scroll;
            self.reveal_selection = false;
        }
        self.peek_scroll = layout.peek_scroll;
        if !self.hiding && self.inspected_window_id != layout.inspected_window_id {
            self.inspected_window_id = layout.inspected_window_id;
            self.peek_scroll = 0;
            self.emit_action(HubAction::Inspect {
                window_id: layout.inspected_window_id,
            });
        }
        layout.cursor_xy
    }

    fn sync_focused_pane(&mut self) {
        let Some(row) = self.current_row() else {
            return;
        };
        let pane = row.pane;
        self.pane_last_key.insert(pane, row.key.clone());
        if pane != self.focused_pane {
            self.focused_pane = pane;
            if !matches!(self.mode, Mode::Search(_)) {
                self.emit_action(HubAction::SetView {
                    view: self.focused_pane,
                });
            }
        }
    }

    pub fn clear_hover(&mut self) -> bool {
        std::mem::take(&mut self.hover) != Hover::default()
    }

    pub fn begin_hide(&mut self) {
        self.hiding = true;
        self.preview_cache.clear();
        self.peek_tile_key.clear();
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
        if let Some(note) = Self::optimistic_status_note(&action) {
            self.set_toast(note, false);
        }
        if self
            .pending
            .start(&mut self.snapshot, id, &action, ok_note.into())
        {
            let select = resulting_session(&action).map(|name| format!("session:{name}"));
            self.rebuild_rows(false, false, select);
        }
        self.outgoing.push(HubOutgoing {
            id: Some(id),
            action,
        });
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

    fn default_row(&self, pane: &'static str) -> Option<&LeftRow> {
        if let Some(found) = self.rows.iter().find(|r| r.pane == pane) {
            return Some(found);
        }
        if pane == HUB_VIEW_SESSIONS
            && tucked_hidden_count(&self.snapshot, &self.active_machine) > 0
        {
            return None;
        }
        self.rows.first()
    }

    fn reset_detail(&mut self) {
        self.focus_col = FocusCol::Left;
        self.tile_selected = false;
        self.reveal_selection = true;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        self.panes_scroll = 0;
        self.peek_scroll = 0;
        self.pending_tile_key.clear();
        self.peek_tile_key.clear();
    }

    pub fn select_machine(&mut self, machine_key: &str) -> bool {
        if !self.machines.iter().any(|m| m.key == machine_key)
            || (self.active_machine == machine_key && self.focus_col == FocusCol::Left)
        {
            return false;
        }
        self.active_machine = machine_key.to_owned();
        self.sessions_scroll = 0;
        self.inbox_scroll = 0;
        self.clear_hover();
        self.refresh_selection(false, true, None);
        true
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
        let changed =
            row_changed || self.focus_col != FocusCol::Left || !self.peek_tile_key.is_empty();
        self.selected_key = key.to_owned();
        self.focus_col = FocusCol::Left;
        self.tile_selected = false;
        self.reveal_selection = true;
        self.detail_sel_idx = 0;
        self.nav_x = 0.0;
        self.peek_tile_key.clear();
        if row_changed {
            self.panes_scroll = 0;
            self.peek_scroll = 0;
        }
        if self.hover.left != key {
            self.clear_hover();
        }
        if let Some(pane) = self.current_row().map(|r| r.pane)
            && pane != self.focused_pane
        {
            self.preferred_pane = pane;
        }
        self.sync_focused_pane();
        changed
    }

    pub fn select_tile(&mut self, idx: usize, update_nav_x: bool) -> bool {
        let Some(tile) = self.hit_map.tiles.get(idx) else {
            return false;
        };
        let rect = tile.layout_rect;
        let clear_hover = self.hover.tile != tile.key;
        let was_peeked = self.peek_tile_key == tile.key;
        let tile_changed = self.detail_sel_idx != idx || !self.tile_selected;
        self.focus_col = FocusCol::Panes;
        self.tile_selected = true;
        self.reveal_selection = true;
        self.detail_sel_idx = idx;
        self.pending_tile_key.clear();
        self.peek_tile_key.clear();
        if clear_hover {
            self.clear_hover();
        }
        if tile_changed && !was_peeked {
            self.peek_scroll = 0;
        }
        if update_nav_x {
            self.nav_x = (rect.x as f64 + rect.right() as f64) / 2.0;
        }
        true
    }

    pub fn focus_section(&mut self, target_pane: &str) -> bool {
        let norm = normalize_left_pane(target_pane);
        let mut rows = self.rows.iter().filter(|r| r.pane == norm);
        let Some(first) = rows.next() else {
            if norm == HUB_VIEW_SESSIONS
                && tucked_hidden_count(&self.snapshot, &self.active_machine) > 0
            {
                let changed = self.focused_pane != norm
                    || self.focus_col != FocusCol::Left
                    || !self.selected_key.is_empty()
                    || !self.peek_tile_key.is_empty();
                self.reset_detail();
                self.selected_key.clear();
                if self.focused_pane != norm {
                    self.focused_pane = norm;
                    self.emit_action(HubAction::SetView { view: norm });
                }
                self.clear_hover();
                return changed;
            }
            if self.focus_col == FocusCol::Left && self.peek_tile_key.is_empty() {
                return false;
            }
            self.focus_col = FocusCol::Left;
            self.tile_selected = false;
            self.peek_tile_key.clear();
            self.clear_hover();
            return true;
        };
        let target = self
            .pane_last_key
            .get(norm)
            .and_then(|saved| rows.find(|r| &r.key == saved))
            .unwrap_or(first)
            .key
            .clone();
        self.select_row_key(&target)
    }

    pub fn move_left(&mut self, delta: isize) -> bool {
        if self.rows.is_empty() || self.selected_key.is_empty() {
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
        self.focus_section(other_left_pane(self.focused_pane))
    }

    fn rebuild_rows(&mut self, shown: bool, pane_changed: bool, select: Option<String>) {
        self.machines = build_machine_items(&self.snapshot);
        if shown && !self.snapshot.current_session.is_empty() {
            self.active_machine = split_session_display(&self.snapshot.current_session)
                .0
                .unwrap_or(MACHINE_LOCAL)
                .to_owned();
        }
        if !self.machines.iter().any(|m| m.key == self.active_machine) {
            self.active_machine.clear();
        }
        self.refresh_selection(shown, pane_changed, select);
    }

    fn refresh_selection(&mut self, shown: bool, pane_changed: bool, select: Option<String>) {
        self.rows = build_left_rows(&self.snapshot, &self.active_machine, self.top_pane);
        if self.rows.is_empty() {
            self.reset_detail();
            self.selected_key.clear();
            if self.focused_pane != HUB_VIEW_SESSIONS {
                self.focused_pane = HUB_VIEW_SESSIONS;
                if !matches!(self.mode, Mode::Search(_)) {
                    self.emit_action(HubAction::SetView {
                        view: HUB_VIEW_SESSIONS,
                    });
                }
            }
            return;
        }

        // Background snapshots must not undo wheel scrolling or keyboard focus.
        if !shown && !pane_changed && select.is_none() && self.current_row().is_some() {
            if let Some(tile) = self.current_tile() {
                self.pending_tile_key = tile.key.clone();
            }
            return;
        }

        self.reset_detail();
        let target_pane = if shown || pane_changed {
            self.preferred_pane
        } else {
            self.focused_pane
        };
        let current = &self.snapshot.current_session;
        let chosen = if shown && !current.is_empty() {
            self.rows
                .iter()
                .find(|r| r.pane == target_pane && &r.entry.session == current)
        } else {
            select
                .as_ref()
                .and_then(|key| self.rows.iter().find(|r| &r.key == key))
        };
        let chosen = chosen
            .or_else(|| {
                self.current_row()
                    .filter(|r| !pane_changed && r.pane == target_pane)
            })
            .or_else(|| self.default_row(target_pane));
        self.selected_key = chosen.map(|r| r.key.clone()).unwrap_or_default();
        self.sync_focused_pane();
    }

    pub fn apply_snapshot(&mut self, msg: SnapshotMessage) -> bool {
        let SnapshotMessage {
            mut snapshot,
            shown,
            view,
        } = msg;
        snapshot.machines.retain(|(name, _)| !name.is_empty());
        let prev_err = std::mem::take(&mut self.snapshot.error);
        self.has_snapshot = true;
        self.snapshot = snapshot;

        let norm_view = view.as_deref().map(normalize_hub_view);
        if norm_view == Some(HUB_VIEW_SEARCH) {
            let enter_fresh = shown || !matches!(self.mode, Mode::Search(_));
            if enter_fresh {
                self.hiding = false;
                self.anim_frame = 0;
                self.peek_scroll = 0;
                self.mode = Mode::Search(SearchState::new(false));
                self.clear_toast();
                self.clear_hover();
            }
            self.pending.rebase(&mut self.snapshot);
            self.prune_preview_cache();
            if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
                let err = self.snapshot.error.clone();
                self.set_toast(err, true);
            }
            self.rebuild_rows(shown, false, None);
            self.refresh_search_results(enter_fresh);
            return !self.hiding;
        }

        if view.is_none() && matches!(self.mode, Mode::Search(_)) {
            if shown {
                self.hiding = false;
                self.anim_frame = 0;
                self.peek_scroll = 0;
                self.mode = Mode::Search(SearchState::new(false));
                self.clear_toast();
                self.clear_hover();
            }
            self.pending.rebase(&mut self.snapshot);
            self.prune_preview_cache();
            if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
                let err = self.snapshot.error.clone();
                self.set_toast(err, true);
            }
            self.rebuild_rows(shown, false, None);
            self.refresh_search_results(shown);
            return !self.hiding;
        }

        let mut pane_changed = false;
        if let Some(raw_view) = view {
            let target = normalize_left_pane(&raw_view);
            pane_changed = matches!(self.mode, Mode::Search(_))
                || target != self.focused_pane
                || target != self.top_pane
                || target != self.preferred_pane;
            self.focused_pane = target;
            self.top_pane = target;
            self.preferred_pane = target;
        } else if shown {
            self.top_pane = self.focused_pane;
            self.preferred_pane = self.focused_pane;
        }
        if shown || pane_changed {
            self.hiding = false;
            self.anim_frame = 0;
            self.sessions_scroll = 0;
            self.inbox_scroll = 0;
            self.cancel_mode();
            self.clear_toast();
        }
        self.pending.rebase(&mut self.snapshot);
        self.prune_preview_cache();
        if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
            let err = self.snapshot.error.clone();
            self.set_toast(err, true);
        }
        self.rebuild_rows(shown, pane_changed, None);
        !self.hiding
    }

    pub fn apply_reply(&mut self, msg: ReplyMessage) -> bool {
        let error = msg.error.filter(|s| !s.is_empty());
        let failed = error.is_some();
        let Some(id) = msg.id else { return false };
        let Some(note) = self.pending.finish(&mut self.snapshot, id, failed) else {
            return false;
        };
        if failed {
            self.rebuild_rows(false, false, None);
            if matches!(self.mode, Mode::Search(_)) {
                self.refresh_search_results(false);
            }
        }
        self.set_toast(error.unwrap_or(note), failed);
        !self.hiding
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

    fn edit_search(&mut self, request: InputRequest) -> bool {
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

    pub fn cancel_mode(&mut self) -> bool {
        self.mode = Mode::Normal;
        self.clear_hover();
        true
    }

    fn open_prompt(&mut self, prompt: PromptState) -> bool {
        self.mode = Mode::Prompt(prompt);
        if self.focus_col == FocusCol::Panes {
            self.focus_col = FocusCol::Left;
            self.tile_selected = false;
        }
        self.clear_toast();
        self.clear_hover();
        true
    }

    fn edit_prompt(&mut self, request: InputRequest) -> bool {
        let Mode::Prompt(prompt) = &mut self.mode else {
            return false;
        };
        if prompt.input.handle(request).is_none() {
            return false;
        }
        prompt.error.clear();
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

    fn open_confirm(&mut self, cf: ConfirmState) -> bool {
        self.mode = Mode::ConfirmRm(cf);
        self.clear_toast();
        self.clear_hover();
        true
    }

    fn delete_row(&mut self, row: &LeftRow) -> bool {
        if !row.is_session() {
            return self.delete_terminal(&row.entry);
        }
        let session = &row.entry.session;
        self.open_confirm(ConfirmState {
            target_name: session.clone(),
            action: HubAction::Rm {
                session: session.clone(),
            },
            ok_note: format!("deleted {session}"),
        })
    }

    fn delete_terminal(&mut self, entry: &StatusEntry) -> bool {
        if entry.hc_id.is_empty() {
            return false;
        }
        let name = if entry.section == "osc" && !entry.app.is_empty() {
            &entry.app
        } else if !entry.title.is_empty() {
            &entry.title
        } else {
            &entry.hc_id
        };
        self.open_confirm(ConfirmState {
            target_name: name.clone(),
            action: HubAction::RmTerminal {
                hc_id: entry.hc_id.clone(),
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
                self.delete_terminal(&tile.entry)
            }
        }
    }

    fn peek_terminal(&mut self, hc_id: String) -> bool {
        if !hc_id.is_empty() {
            self.run_action(HubAction::Peek { hc_id }, "");
        }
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
        let allowed = key == "↵"
            || actions_for(row.as_ref(), self.focus_col, &self.snapshot)
                .iter()
                .any(|a| a.key == key)
            || right_actions_for(self.focus_col, self.focused_pane, &self.snapshot)
                .iter()
                .any(|a| a.key == key);
        if !allowed {
            return false;
        }

        if key == "/" {
            return self.open_search(true);
        }

        if key == "." {
            let next = !self.snapshot.show_hidden;
            self.run_action(HubAction::SetShowHidden { show_hidden: next }, "");
            return true;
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
            return self.open_prompt(PromptState {
                kind: PromptKind::New,
                input: Input::default(),
                machine,
                session_key: String::new(),
                error: String::new(),
            });
        }

        let Some(row) = row else {
            return false;
        };
        let tile = self.current_tile().cloned();

        match key {
            "↵" => {
                if self.focus_col == FocusCol::Peek
                    && let Some(entry) = self.hit_map.inspected_entry.clone()
                {
                    let sess = self.hit_map.inspected_session.clone();
                    self.activate_pane(&entry, &sess);
                } else if let Some(t) = tile {
                    self.activate_pane(&t.entry, &t.session);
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
                if self.focus_col == FocusCol::Peek
                    && let Some(entry) = self.hit_map.inspected_entry.clone()
                {
                    self.peek_terminal(entry.hc_id)
                } else if let Some(t) = tile {
                    self.peek_terminal(t.entry.hc_id)
                } else if row.pane == HUB_VIEW_INBOX {
                    self.peek_terminal(row.entry.hc_id)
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
            "H" => {
                if row.is_session() {
                    let next = !row.entry.hidden;
                    let (_, short) = split_session_display(&row.entry.session);
                    let note = if next {
                        format!("hid {short}")
                    } else {
                        format!("unhid {short}")
                    };
                    self.run_action(
                        HubAction::SetHidden {
                            session: row.entry.session,
                            hidden: next,
                        },
                        note,
                    );
                    return true;
                }
                false
            }
            "r" => {
                if row.is_session() {
                    let (sess_m, short) = split_session_display(&row.entry.session);
                    return self.open_prompt(PromptState {
                        kind: PromptKind::Rename,
                        input: Input::new(short.to_owned()),
                        machine: sess_m.map(str::to_owned),
                        session_key: row.entry.session.clone(),
                        error: String::new(),
                    });
                }
                false
            }
            "x" => {
                if let Some(t) = tile {
                    return self.delete_terminal(&t.entry);
                }
                self.delete_row(&row)
            }
            _ => false,
        }
    }

    pub fn handle_interrupt(&mut self) -> bool {
        if matches!(self.mode, Mode::Search(_)) {
            return self.exit_search();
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
        self.run_action(HubAction::Back, "");
        false
    }

    pub fn handle_key(&mut self, ev: KeyEvent) -> bool {
        if self.hiding {
            return false;
        }
        if matches!(self.mode, Mode::Search(_)) {
            return self.handle_search_key(ev);
        }
        if matches!(self.mode, Mode::Prompt(_)) {
            return self.handle_prompt_key(ev);
        }
        if matches!(self.mode, Mode::ConfirmRm(_)) {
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

    fn handle_search_key(&mut self, ev: KeyEvent) -> bool {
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

        let req = match ev.code {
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
            KeyCode::Char(c) if !ev.mods.has_non_shift() && (c as u32) >= 0x20 && c != '\x7f' => {
                Some(InputRequest::InsertChar(c))
            }
            _ => None,
        };
        req.is_some_and(|r| self.edit_search(r))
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
        req.is_some_and(|r| self.edit_prompt(r))
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if matches!(self.mode, Mode::Search(_)) {
            return (ch as u32) >= 0x20
                && ch != '\x7f'
                && self.edit_search(InputRequest::InsertChar(ch));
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
        if ch == '/' {
            return self.open_search(true);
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
                'H' => self.trigger_action("H"),
                '.' => self.trigger_action("."),
                'p' => self.trigger_action("p"),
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
                    let cursor = prompt.input.cursor();
                    let mut value = prompt.input.value().to_owned();
                    let at = value
                        .char_indices()
                        .nth(cursor)
                        .map_or(value.len(), |(i, _)| i);
                    value.insert_str(at, &clean);
                    prompt.input = Input::new(value).with_cursor(cursor + clean.chars().count());
                    prompt.error.clear();
                    return true;
                }
                Mode::Search(search) => {
                    let cursor = search.input.cursor();
                    let mut value = search.input.value().to_owned();
                    let at = value
                        .char_indices()
                        .nth(cursor)
                        .map_or(value.len(), |(i, _)| i);
                    value.insert_str(at, &clean);
                    search.input = Input::new(value).with_cursor(cursor + clean.chars().count());
                    self.clear_hover();
                    self.refresh_search_results(true);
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
                    c if !c.is_control() => self.edit_search(InputRequest::InsertChar(c)),
                    _ => false,
                };
            } else if matches!(self.mode, Mode::Prompt(_)) {
                dirty |= match ch {
                    '\r' | '\n' => self.submit_prompt(),
                    '\x1b' => self.cancel_mode(),
                    c if !c.is_control() => self.edit_prompt(InputRequest::InsertChar(c)),
                    _ => false,
                };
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

    fn preferred_tile(&self, entry: Option<&StatusEntry>) -> usize {
        entry
            .filter(|entry| !entry.hc_id.is_empty())
            .and_then(|entry| {
                self.hit_map
                    .tiles
                    .iter()
                    .position(|t| t.entry.hc_id == entry.hc_id)
            })
            .unwrap_or_else(|| self.first_visible_tile_idx())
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

    fn step_search_scroll(&mut self, up: bool) -> bool {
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

    pub fn handle_mouse_wheel(&mut self, cx: u16, cy: u16, up: bool) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        if matches!(self.mode, Mode::Search(_)) {
            let peek = self.hit_map.peek;
            if (peek.x..peek.right()).contains(&cx)
                && (peek.y.saturating_sub(1)..=peek.bottom()).contains(&cy)
            {
                return self.step_peek_scroll(up, 3);
            }
            let sb = self.hit_map.search_box;
            if (sb.x..sb.right()).contains(&cx)
                && (sb.y.saturating_sub(1)..=sb.bottom()).contains(&cy)
                && self.step_search_scroll(up)
            {
                self.clear_hover();
                return true;
            }
            return false;
        }
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        match self.hit_map.column_at(Position::new(cx, cy)) {
            Some(FocusCol::Left) => {
                if self.step_left_pane_scroll(self.left_pane_at_y(cy), up) {
                    self.clear_hover();
                    return true;
                }
                false
            }
            Some(FocusCol::Panes) => {
                if self.step_panes_scroll(up) {
                    self.clear_hover();
                    return true;
                }
                false
            }
            Some(FocusCol::Peek) => self.step_peek_scroll(up, 3),
            None => false,
        }
    }

    fn update_hover_peek(&mut self) -> bool {
        if !matches!(self.mode, Mode::Normal) || self.hover.tile.is_empty() {
            return false;
        }
        // Keep hover-to-peek sticky once entered so crossing separators or
        // moving below the last tile never snaps Peek back.
        let next_key = if self
            .current_tile()
            .is_some_and(|t| t.key == self.hover.tile)
        {
            ""
        } else {
            self.hover.tile.as_str()
        };
        if self.peek_tile_key == next_key {
            return false;
        }
        let same_inspected = self
            .hit_map
            .tiles
            .iter()
            .find(|t| t.key == self.hover.tile)
            .is_some_and(|tile| {
                self.hit_map
                    .inspected_entry
                    .as_ref()
                    .is_some_and(|e| e.hc_id == tile.entry.hc_id)
            });
        if !same_inspected {
            self.peek_scroll = 0;
        }
        self.peek_tile_key = next_key.to_owned();
        true
    }

    pub fn handle_mouse_move(&mut self, cx: u16, cy: u16) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        let hover = self.hit_map.hover_at(Position::new(cx, cy));
        let hover_changed = self.hover != hover;
        self.hover = hover;
        let peek_changed = self.update_hover_peek();
        hover_changed || peek_changed
    }

    fn handle_search_click(&mut self, pos: Position, right: bool) -> bool {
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
        let peek = self.hit_map.peek;
        if right
            && (peek.x..peek.right()).contains(&pos.x)
            && (peek.y.saturating_sub(1)..=peek.bottom()).contains(&pos.y)
        {
            return self.peek_search_selection();
        }
        false
    }

    pub fn handle_click(&mut self, cx: u16, cy: u16, right: bool) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        let pos = Position::new(cx, cy);
        if matches!(self.mode, Mode::Search(_)) {
            return self.handle_search_click(pos, right);
        }
        if !matches!(self.mode, Mode::Normal) {
            // Ignore the previous frame's actions until the dialog is drawn.
            let Some(modal) = self.hit_map.modal_rect else {
                return false;
            };
            if right {
                return false;
            }
            return match self.hit_map.button_at(pos) {
                "↵" => self.submit_prompt(),
                "y" => self.confirm_delete(true),
                "esc" | "n" => self.cancel_mode(),
                _ if !modal.contains(pos) => self.cancel_mode(),
                _ => false,
            };
        }
        if self.hit_map.modal_rect.is_some() {
            return false;
        }

        let hit = self.hit_map.hover_at(pos);
        if !right {
            if self.hit_map.toast_rect.is_some_and(|r| r.contains(pos)) {
                self.clear_toast();
                return true;
            }
            if self.hit_map.hidden_toggle.is_some_and(|r| r.contains(pos)) {
                self.focus_col = FocusCol::Left;
                if self.focused_pane != HUB_VIEW_SESSIONS {
                    self.focused_pane = HUB_VIEW_SESSIONS;
                    self.emit_action(HubAction::SetView {
                        view: HUB_VIEW_SESSIONS,
                    });
                }
                let next = !self.snapshot.show_hidden;
                self.run_action(HubAction::SetShowHidden { show_hidden: next }, "");
                return true;
            }
            if !hit.button.is_empty() {
                return self.trigger_action(hit.button);
            }
            if let Some(target) = hit.delete {
                return self.trigger_delete_target(target);
            }
            if let Some(host) = hit.host {
                return self.select_machine(&host);
            }
        }
        if !hit.left.is_empty() {
            let Some(row) = self.rows.iter().find(|r| r.key == hit.left) else {
                return false;
            };
            if right {
                return self.peek_terminal(row.entry.hc_id.clone());
            }
            if self.selected_key == row.key && self.focus_col == FocusCol::Left {
                return self.trigger_action("↵");
            }
            return self.select_row_key(&hit.left);
        }
        if !hit.tile.is_empty()
            && let Some(ti) = self.hit_map.tiles.iter().position(|t| t.key == hit.tile)
        {
            if right {
                return self.peek_terminal(self.hit_map.tiles[ti].entry.hc_id.clone());
            }
            if self.focus_col == FocusCol::Panes && self.detail_sel_idx == ti {
                return self.trigger_action("↵");
            }
            return self.select_tile(ti, true);
        }

        match (self.hit_map.column_at(pos), right) {
            (Some(FocusCol::Left), false) => self.focus_section(self.left_pane_at_y(cy)),
            (Some(FocusCol::Panes), false) if self.focus_col != FocusCol::Panes => {
                let idx = if self
                    .hit_map
                    .tiles
                    .get(self.detail_sel_idx)
                    .is_some_and(Tile::is_visible)
                {
                    self.detail_sel_idx
                } else {
                    self.first_visible_tile_idx()
                };
                self.select_tile(idx, true)
            }
            (Some(FocusCol::Peek), true) => {
                let Some(entry) = &self.hit_map.inspected_entry else {
                    return false;
                };
                self.peek_terminal(entry.hc_id.clone())
            }
            (Some(FocusCol::Peek), false)
                if self.focus_col != FocusCol::Peek && self.current_row().is_some() =>
            {
                self.focus_col = FocusCol::Peek;
                self.clear_hover();
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::ui::{render_frame, render_loading_frame};
    use crate::protocol::{SplitNode, TabInfo};
    use crate::terminal::Modifiers;
    use ratatui::{buffer::Buffer, layout::Rect};

    fn prompt(ctrl: &HubController) -> &PromptState {
        let Mode::Prompt(state) = &ctrl.mode else {
            panic!("expected prompt")
        };
        state
    }

    fn confirmation(ctrl: &HubController) -> &ConfirmState {
        let Mode::ConfirmRm(state) = &ctrl.mode else {
            panic!("expected confirmation")
        };
        state
    }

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
            ..Default::default()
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
    fn paste_cannot_trigger_actions_or_confirm_deletion() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        ctrl.take_actions();
        assert!(!ctrl.handle_text("xyq", true));
        assert!(matches!(ctrl.mode, Mode::Normal));
        assert!(ctrl.handle_char('x'));
        assert!(!ctrl.handle_text("y", true));
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        assert!(ctrl.take_actions().is_empty());

        ctrl.cancel_mode();
        assert!(ctrl.handle_char('a'));
        assert!(ctrl.handle_text("draft\n", true));
        assert_eq!(prompt(&ctrl).input.value(), "draft");
        assert!(matches!(ctrl.mode, Mode::Prompt(_)));
    }

    #[test]
    fn stale_row_click_cannot_activate_a_replacement_session() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, None));
        render_and_commit(&mut ctrl, 120, 24);
        let rect = ctrl
            .hit_map
            .left_rows
            .iter()
            .find(|hit| hit.target == "session:dev")
            .unwrap()
            .rect;
        let mut update = sample_snapshot(false, None);
        let row = update
            .snapshot
            .entries
            .iter_mut()
            .find(|e| e.session == "dev" && e.section == "session")
            .unwrap();
        row.key = "session:other".into();
        row.session = "other".into();
        ctrl.apply_snapshot(update);
        ctrl.take_actions();
        assert!(!ctrl.handle_click(rect.x + 1, rect.y, false));
        assert!(!ctrl.hiding);
        assert!(ctrl.take_actions().is_empty());
    }

    #[test]
    fn sticky_tile_hover_peeks_without_snapback_or_duplicate_cyan_rail() {
        use crate::theme as T;

        let mut msg = sample_snapshot(true, Some("sessions"));
        msg.snapshot
            .session_panes
            .get_mut("dev")
            .unwrap()
            .push(StatusEntry {
                key: "pane:t3".into(),
                section: "pane".into(),
                state: "live".into(),
                app: "fish".into(),
                title: "fish".into(),
                session: "dev".into(),
                cwd: "/tmp/proj".into(),
                window_id: Some(12),
                hc_id: "t3".into(),
                ..Default::default()
            });
        msg.snapshot.session_tabs.insert(
            "dev".into(),
            vec![
                TabInfo {
                    panes: vec!["t1".into()],
                    active_hc_id: "t1".into(),
                    splits: None,
                },
                TabInfo {
                    panes: vec!["t2".into()],
                    active_hc_id: "t2".into(),
                    splits: None,
                },
                TabInfo {
                    panes: vec!["t3".into()],
                    active_hc_id: "t3".into(),
                    splits: None,
                },
            ],
        );

        let area = Rect::new(0, 0, 136, 28);
        let render = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let layout = render_frame(&mut buf, area, ctrl);
            ctrl.commit_render(layout);
            buf
        };

        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(msg);
        render(&mut ctrl);

        // Select the middle tile (`t2`, wid 11) and populate its preview.
        let mid_rect = ctrl.hit_map.tiles[1].rect;
        let last_rect = ctrl.hit_map.tiles[2].rect;
        assert!(ctrl.handle_click(mid_rect.x + 1, mid_rect.y + 1, false));
        render(&mut ctrl);
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert_eq!(ctrl.inspected_window_id, Some(11));
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 11,
            lines: vec!["mid-pane-live".into()],
        }));
        render(&mut ctrl);
        ctrl.take_actions();

        // Hover over the last tile (`t3`, wid 12): Peek switches to `t3`, middle tile keeps
        // exclusive CYAN rail, and `t3` shows calm OV1 rail + SURFACE0 (not a second CYAN rail).
        assert!(ctrl.handle_mouse_move(last_rect.x + 1, last_rect.y + 1));
        let buf_hov = render(&mut ctrl);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert_eq!(ctrl.inspected_window_id, Some(12));
        assert_eq!(
            buf_hov[(mid_rect.x, mid_rect.y + 1)].symbol(),
            T::VG_GUTTER_BAR.to_string()
        );
        assert_eq!(buf_hov[(mid_rect.x, mid_rect.y + 1)].fg, T::CYAN);
        assert_eq!(
            buf_hov[(mid_rect.x + 1, mid_rect.y + 1)].bg,
            T::blend(T::CYAN, 0.24)
        );
        assert_eq!(
            buf_hov[(last_rect.x, last_rect.y + 1)].symbol(),
            T::VG_GUTTER_BAR.to_string()
        );
        assert_eq!(buf_hov[(last_rect.x, last_rect.y + 1)].fg, T::OV1);
        assert_eq!(buf_hov[(last_rect.x + 1, last_rect.y + 1)].bg, T::SURFACE0);
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 12,
            lines: (0..60).map(|i| format!("last-line-{i:02}")).collect(),
        }));
        render(&mut ctrl);
        ctrl.take_actions();

        // Move mouse down below the last tile (empty space), onto a separator, and outside Hub:
        // Peek stays on `t3` with zero jump-back, zero Inspect actions, and identical tile surface.
        assert!(ctrl.handle_mouse_move(last_rect.x + 1, last_rect.bottom() + 2));
        let buf_down = render(&mut ctrl);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert_eq!(ctrl.inspected_window_id, Some(12));
        assert!(ctrl.take_actions().is_empty());
        assert_eq!(buf_down[(last_rect.x, last_rect.y + 1)].fg, T::OV1);
        assert_eq!(buf_down[(last_rect.x + 1, last_rect.y + 1)].bg, T::SURFACE0);

        // Moving onto the 1-row separator above `t3` or leaving Hub keeps Peek on `t3`.
        let _ = ctrl.handle_mouse_move(last_rect.x + 1, last_rect.y.saturating_sub(1));
        ctrl.clear_hover();
        render(&mut ctrl);
        assert_eq!(ctrl.inspected_window_id, Some(12));
        assert!(ctrl.take_actions().is_empty());

        // Moving into Peek, scrolling, clicking Peek, and pressing `p` all act on `t3`.
        let peek = ctrl.hit_map.peek;
        assert!(ctrl.handle_mouse_wheel(peek.x + 2, peek.y + 2, true));
        assert_eq!(ctrl.peek_scroll, 3);
        assert!(ctrl.handle_click(peek.x + 2, peek.y + 2, false));
        render(&mut ctrl);
        assert_eq!(ctrl.focus_col, FocusCol::Peek);
        assert_eq!(ctrl.inspected_window_id, Some(12));
        assert_eq!(ctrl.peek_scroll, 3);
        ctrl.take_actions();
        assert!(!ctrl.handle_char('p'));
        assert_eq!(
            ctrl.take_actions().last().unwrap().action,
            HubAction::Peek { hc_id: "t3".into() }
        );

        // Pressing `h` from Peek lands on `t3` without jumping back to `t2`.
        assert!(ctrl.handle_char('h'));
        render(&mut ctrl);
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert_eq!(ctrl.detail_sel_idx, 2);
        assert_eq!(ctrl.inspected_window_id, Some(12));
        assert!(ctrl.peek_tile_key.is_empty());

        // Hover back over `t2`, then press `k` (keyboard navigation overrides sticky hover-peek).
        assert!(ctrl.handle_mouse_move(mid_rect.x + 1, mid_rect.y + 1));
        render(&mut ctrl);
        assert_eq!(ctrl.inspected_window_id, Some(11));
        assert!(ctrl.handle_char('k'));
        render(&mut ctrl);
        assert_eq!(ctrl.detail_sel_idx, 1);
        assert!(ctrl.peek_tile_key.is_empty());
        assert_eq!(ctrl.inspected_window_id, Some(11));
    }

    #[test]
    fn keyboard_selection_replaces_a_stationary_tile_hover() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        render_and_commit(&mut ctrl, 136, 28);
        let second = ctrl.hit_map.tiles[1].rect;
        assert!(ctrl.handle_mouse_move(second.x, second.y));
        render_and_commit(&mut ctrl, 136, 28);
        assert_eq!(ctrl.inspected_window_id, Some(11));
        assert!(ctrl.handle_char('l'));
        render_and_commit(&mut ctrl, 136, 28);
        assert_eq!(ctrl.current_tile().unwrap().entry.window_id, Some(10));
        assert_eq!(ctrl.inspected_window_id, Some(10));
    }

    #[test]
    fn preview_cache_avoids_loading_flash_and_open_peek_keeps_full_height() {
        use crate::theme as T;

        let area = Rect::new(0, 0, 128, 22);
        let render = |ctrl: &mut HubController| -> Buffer {
            let mut buf = Buffer::empty(area);
            let layout = render_frame(&mut buf, area, ctrl);
            ctrl.commit_render(layout);
            buf
        };
        let peek_text = |buf: &Buffer, peek: Rect| -> String {
            let mut out = String::new();
            for y in peek.top()..peek.bottom() {
                for x in peek.left()..peek.right() {
                    out.push_str(buf[(x, y)].symbol());
                }
                out.push('\n');
            }
            out
        };

        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        render(&mut ctrl);
        assert!(ctrl.handle_char('l')); // tile 0 (wid 10)
        render(&mut ctrl);
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 10,
            lines: vec!["pane-one-live".into()],
        }));
        let buf_t1 = render(&mut ctrl);

        // Switch to uncached open tile 1 (wid 11): card keeps full height (bottom cap at same row).
        assert!(ctrl.handle_char('l'));
        let buf_t2_loading = render(&mut ctrl);
        let peek = ctrl.hit_map.peek;
        let bot_y = peek.bottom() - 1;
        assert_eq!(
            buf_t1[(peek.x + 1, bot_y)].symbol(),
            T::VG_CAP_BL.to_string()
        );
        assert_eq!(
            buf_t2_loading[(peek.x + 1, bot_y)].symbol(),
            T::VG_CAP_BL.to_string(),
            "uncached open pane must keep full card height instead of collapsing"
        );
        assert!(ctrl.apply_preview(PreviewMessage {
            window_id: 11,
            lines: vec!["pane-two-live".into()],
        }));
        let buf_t2_live = render(&mut ctrl);
        assert!(peek_text(&buf_t2_live, peek).contains("pane-two-live"));

        // Switch back to tile 0 (wid 10): cached preview renders immediately on frame 0 without loading flash.
        assert!(ctrl.handle_char('h'));
        let buf_t1_back = render(&mut ctrl);
        let txt_back = peek_text(&buf_t1_back, peek);
        assert!(txt_back.contains("pane-one-live"));
        assert!(!txt_back.contains("loading preview"));

        // Closing window 11 in a snapshot prunes its cached preview; hiding clears all cached previews.
        let mut pruned = sample_snapshot(false, None);
        pruned
            .snapshot
            .session_panes
            .get_mut("dev")
            .unwrap()
            .retain(|p| p.window_id != Some(11));
        ctrl.apply_snapshot(pruned);
        assert!(ctrl.preview_lines(11).is_none());
        assert!(ctrl.preview_lines(10).is_some());

        ctrl.begin_hide();
        assert!(ctrl.preview_lines(10).is_none());
    }

    #[test]
    fn narrow_splits_keep_shortcuts_and_inspector_in_sync() {
        let mut ctrl = HubController::new("sessions");
        let mut msg = sample_snapshot(true, Some("sessions"));
        let panes = msg.snapshot.session_panes.get_mut("dev").unwrap();
        for i in 3..=8 {
            panes.push(StatusEntry {
                key: format!("pane:t{i}"),
                hc_id: format!("t{i}"),
                window_id: Some(i * 10),
                ..Default::default()
            });
        }
        let tab = &mut msg.snapshot.session_tabs.get_mut("dev").unwrap()[0];
        tab.panes = panes.iter().map(|p| p.hc_id.clone()).collect();
        tab.splits = None;
        ctrl.apply_snapshot(msg);
        // Not enough room for even two cards side-by-side.
        render_and_commit(&mut ctrl, 48, 15);
        assert_eq!(ctrl.hit_map.tiles.len(), 8);
        assert!(ctrl.handle_char('l'));
        assert!(ctrl.handle_char('8'));
        render_and_commit(&mut ctrl, 48, 15);
        let tile = ctrl.current_tile().unwrap();
        assert_eq!(tile.rect.height, 3);
        assert_eq!(tile.entry.hc_id, "t8");
        assert_eq!(ctrl.inspected_window_id, Some(80));
        assert!(ctrl.handle_char('k'));
        render_and_commit(&mut ctrl, 48, 15);
        assert_eq!(ctrl.inspected_window_id, Some(70));
        assert_eq!(ctrl.current_tile().unwrap().rect.height, 3);
    }

    #[test]
    fn prompt_scroll_and_cursor_use_whole_graphemes() {
        for glyph in ["界", "👩‍💻"] {
            let mut ctrl = HubController::new("sessions");
            ctrl.apply_snapshot(sample_snapshot(true, None));
            assert!(ctrl.handle_char('a'));
            assert!(ctrl.handle_text(&glyph.repeat(25), true));
            let area = Rect::new(0, 0, 120, 24);
            let mut buf = Buffer::empty(area);
            let layout = render_frame(&mut buf, area, &ctrl);
            let (cx, y) = layout.cursor_xy.unwrap();
            let start = layout.hit_map.modal_rect.unwrap().x + 3;
            // 50-cell field: reserve the cursor cell and scroll past one full glyph.
            assert_eq!(cx, start + 48);
            for x in (start..cx).step_by(2) {
                assert_eq!(buf[(x, y)].symbol(), glyph);
            }
            assert_eq!(buf[(cx, y)].symbol(), " ");
        }
    }

    #[test]
    fn prompt_editing_validation_and_confirm_flow() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        render_and_commit(&mut ctrl, 100, 24);
        ctrl.take_actions();

        // Open new-session prompt and attempt duplicate name "dev" -> inline error.
        assert!(ctrl.handle_char('a'));
        assert!(matches!(ctrl.mode, Mode::Prompt(_)));
        assert!(ctrl.handle_text("dev", false));
        let cursor = render_and_commit(&mut ctrl, 100, 24);
        assert!(cursor.is_some());
        assert!(ctrl.submit_prompt());
        assert!(matches!(ctrl.mode, Mode::Prompt(_)));
        assert!(prompt(&ctrl).error.contains("already exists"));

        // Backspace deletes last char; Ctrl+H deletes another; Ctrl+Backspace deletes word.
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Backspace,
            mods: Modifiers::default(),
        }));
        assert_eq!(prompt(&ctrl).input.value(), "de");
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Char('h'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert_eq!(prompt(&ctrl).input.value(), "d");
        assert!(ctrl.handle_text("raft-old", false));
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Backspace,
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert_eq!(prompt(&ctrl).input.value(), "draft-");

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
        assert!(matches!(ctrl.mode, Mode::Normal));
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
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        render_and_commit(&mut ctrl, 100, 24);
        ctrl.take_actions();
        assert!(ctrl.handle_char('y'));
        assert!(matches!(ctrl.mode, Mode::Normal));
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
            assert_ne!(buf[(h.rect.x + 1, h.rect.y)].symbol(), "\u{00d7}");
        }

        // Hovering a tile body reveals muted '×'; hovering directly on '×' turns it bold red.
        assert!(ctrl.handle_mouse_move(tile_hit.rect.x - 2, tile_hit.rect.y));
        let buf_row_hov = render_buf(&mut ctrl);
        let cell_muted = &buf_row_hov[(tile_hit.rect.x + 1, tile_hit.rect.y)];
        assert_eq!(cell_muted.symbol(), "\u{00d7}");
        assert_eq!(cell_muted.fg, T::OV1);

        assert!(ctrl.handle_mouse_move(tile_hit.rect.x + 1, tile_hit.rect.y));
        assert_eq!(
            ctrl.hover.delete,
            Some(DeleteTarget::Tile("pane:t2".to_owned()))
        );
        let buf_del_hov = render_buf(&mut ctrl);
        let cell_red = &buf_del_hov[(tile_hit.rect.x + 1, tile_hit.rect.y)];
        assert_eq!(cell_red.symbol(), "\u{00d7}");
        assert_eq!(cell_red.fg, T::RED);
        assert!(cell_red.modifier.contains(Modifier::BOLD));

        // 1. Clicking '×' on pane tile t2 opens close-pane confirmation.
        assert!(ctrl.handle_click(tile_hit.rect.x + 1, tile_hit.rect.y, false));
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        assert_eq!(
            confirmation(&ctrl).action,
            HubAction::RmTerminal { hc_id: "t2".into() }
        );
        assert!(ctrl.confirm_delete(false));

        // 2. Clicking '×' on session dev opens delete-session confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(sess_hit.rect.x + 1, sess_hit.rect.y, false));
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        assert_eq!(
            confirmation(&ctrl).action,
            HubAction::Rm {
                session: "dev".into()
            }
        );
        assert!(ctrl.confirm_delete(false));

        // 3. Clicking '×' on inbox entry opens delete-terminal confirmation.
        render_buf(&mut ctrl);
        assert!(ctrl.handle_click(inbox_hit.rect.x + 1, inbox_hit.rect.y, false));
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        assert_eq!(
            confirmation(&ctrl).action,
            HubAction::RmTerminal { hc_id: "t1".into() }
        );
        assert!(ctrl.confirm_delete(false));
    }

    #[test]
    fn pending_changes_survive_reopen_and_view_switches() {
        for (shown, view) in [(true, None), (false, Some("inbox")), (true, Some("inbox"))] {
            let mut ctrl = HubController::new("sessions");
            ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
            ctrl.run_action(
                HubAction::Rm {
                    session: "dev".into(),
                },
                "deleted dev",
            );
            let id = ctrl.take_actions().last().unwrap().id;
            if shown {
                ctrl.begin_hide();
            }
            ctrl.apply_snapshot(sample_snapshot(shown, view));
            assert!(!ctrl.session_exists("dev"));
            assert!(ctrl.apply_reply(ReplyMessage {
                id,
                error: Some("denied".into())
            }));
            assert!(ctrl.session_exists("dev"));
            assert_eq!(ctrl.toast_text(), "denied");
        }
    }

    #[test]
    fn replay_preserves_authoritative_rename_and_layout_in_any_reply_order() {
        for replies in [&[][..], &[2], &[3], &[2, 3], &[3, 2]] {
            let mut ctrl = HubController::new("sessions");
            let mut initial = sample_snapshot(true, None);
            initial.snapshot = StatusSnapshot::default();
            ctrl.apply_snapshot(initial);
            ctrl.run_action(
                HubAction::Create {
                    session: "vps:slow".into(),
                },
                "slow",
            );
            ctrl.run_action(
                HubAction::Create {
                    session: "draft".into(),
                },
                "created",
            );
            ctrl.run_action(
                HubAction::Rename {
                    session: "draft".into(),
                    new_name: "dev".into(),
                },
                "renamed",
            );
            for &id in replies {
                assert!(ctrl.apply_reply(ReplyMessage {
                    id: Some(id),
                    error: None
                }));
            }

            let fresh = sample_snapshot(false, None);
            ctrl.apply_snapshot(fresh.clone());
            assert!(ctrl.session_exists("vps:slow"));
            assert!(ctrl.apply_reply(ReplyMessage {
                id: Some(1),
                error: Some("offline".into())
            }));
            assert!(!ctrl.session_exists("vps:slow"));
            assert!(!ctrl.session_exists("draft"));
            assert_eq!(
                ctrl.snapshot.entries, fresh.snapshot.entries,
                "replies: {replies:?}"
            );
            assert_eq!(ctrl.snapshot.session_panes, fresh.snapshot.session_panes);
            assert_eq!(ctrl.snapshot.session_tabs, fresh.snapshot.session_tabs);

            // An acknowledged rename must not recreate a session removed by a later snapshot.
            if replies.contains(&3) {
                let mut next = sample_snapshot(false, None);
                next.snapshot = StatusSnapshot::default();
                ctrl.apply_snapshot(next);
                assert!(!ctrl.session_exists("draft") && !ctrl.session_exists("dev"));
            }
        }
    }

    #[test]
    fn new_pane_waits_for_a_reply_without_retaining_completed_patches() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, None));
        ctrl.run_action(
            HubAction::NewPane {
                session: "dev".into(),
                location: "tab",
                window_id: None,
                cwd: None,
            },
            "new tab",
        );
        ctrl.run_action(
            HubAction::Create {
                session: "temporary".into(),
            },
            "created",
        );
        assert!(ctrl.apply_reply(ReplyMessage {
            id: Some(2),
            error: None
        }));
        ctrl.apply_snapshot(sample_snapshot(false, None));
        assert!(!ctrl.session_exists("temporary"));
        assert!(ctrl.apply_reply(ReplyMessage {
            id: Some(1),
            error: Some("pane failed".into())
        }));
        assert_eq!(ctrl.toast_text(), "pane failed");
    }

    #[test]
    fn out_of_order_replies_only_rollback_the_failed_request() {
        for latest_first in [true, false] {
            let mut ctrl = HubController::new("sessions");
            ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
            let mut create = |name: &str| {
                ctrl.run_action(
                    HubAction::Create {
                        session: name.into(),
                    },
                    format!("created {name}"),
                );
                ctrl.take_actions().last().unwrap().id
            };
            let first = create("one");
            let second = create("two");
            ctrl.apply_snapshot(sample_snapshot(false, None));
            assert!(ctrl.session_exists("one") && ctrl.session_exists("two"));
            let failure = ReplyMessage {
                id: first,
                error: Some("failed".into()),
            };
            let success = ReplyMessage {
                id: second,
                error: None,
            };
            let replies = if latest_first {
                [success, failure]
            } else {
                [failure, success]
            };
            for reply in replies {
                assert!(ctrl.apply_reply(reply));
                assert!(ctrl.session_exists("two"));
            }
            assert!(!ctrl.session_exists("one"));
            assert_eq!(ctrl.selected_key, "session:two");
            assert!(!ctrl.apply_reply(ReplyMessage {
                id: second,
                error: Some("late".into())
            }));
        }
    }

    #[test]
    fn snapshot_replay_does_not_reselect_a_pending_session() {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        ctrl.run_action(
            HubAction::Create {
                session: "one".into(),
            },
            "created one",
        );
        assert!(ctrl.select_row_key("session:dev"));
        ctrl.apply_snapshot(sample_snapshot(false, None));
        assert_eq!(ctrl.selected_key, "session:dev");
        assert!(ctrl.session_exists("one"));
        assert!(!ctrl.select_machine(""));
        assert_eq!(ctrl.selected_key, "session:dev");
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
        assert!(matches!(ctrl.mode, Mode::Normal));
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
        assert!(matches!(ctrl.mode, Mode::Normal));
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
        assert_eq!(ctrl.hit_map.host_pills[0].rect.height, 2);
        assert_eq!(ctrl.active_machine, "");
        assert!(ctrl.handle_char(']'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert!(ctrl.handle_char('['));
        assert_eq!(ctrl.active_machine, "");

        assert!(
            !ctrl
                .hit_map
                .buttons
                .iter()
                .any(|b| matches!(b.target, "[" | "]")),
            "Host Bar must not render clickable `[` or `]` buttons"
        );
        let remote = ctrl
            .hit_map
            .host_pills
            .iter()
            .find(|p| p.target == "vps")
            .cloned()
            .expect("vps host pill hitbox");
        assert_eq!(remote.rect.y, 0);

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
        assert!(ctrl.handle_click(remote.rect.x + 1, remote.rect.y + 1, false));
        assert_eq!(ctrl.active_machine, "vps");
        render_and_commit(&mut ctrl, 120, 26);
        assert_eq!(
            ctrl.hit_map.host_pills, pills_local,
            "selecting another machine must not shift host pill widths or positions"
        );
        let local = ctrl
            .hit_map
            .host_pills
            .iter()
            .find(|p| p.target.is_empty())
            .cloned()
            .expect("local host pill hitbox");
        assert!(ctrl.handle_click(local.rect.x + 1, local.rect.y, false));
        assert_eq!(ctrl.active_machine, "");
        // Mouse wheel over Host Bar must not switch active host.
        assert!(!ctrl.handle_mouse_wheel(local.rect.x + 1, 1, false));
        assert_eq!(ctrl.active_machine, "");
        assert!(!ctrl.handle_mouse_wheel(local.rect.x + 1, 0, true));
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
        assert!(matches!(ctrl.mode, Mode::Prompt(_)));
        let area = Rect::new(0, 0, 120, 26);
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, &ctrl);
        let modal = layout.hit_map.modal_rect.expect("prompt modal_rect");
        assert!(modal.x > 10 && modal.y > 4);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
        assert_eq!(buf[(modal.x, modal.y)].bg, Color::Reset);
        assert_eq!(buf[(modal.x + 1, modal.y + 1)].bg, Color::Reset);
        let cur = layout.cursor_xy.expect("prompt cursor");
        assert!(
            cur.0 > modal.x && cur.0 < modal.right() && cur.1 > modal.y && cur.1 < modal.bottom()
        );
        assert_eq!(buf[(cur.0, cur.1)].bg, crate::theme::TILE_BG);
        ctrl.commit_render(layout);
        assert!(ctrl.handle_click(0, 0, false));
        assert!(matches!(ctrl.mode, Mode::Normal));

        // 3. Confirm opens as a floating centered modal on Color::Reset; outside click cancels.
        assert!(ctrl.handle_char('x'));
        assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
        let mut cf_buf = Buffer::empty(area);
        let cf_layout = render_frame(&mut cf_buf, area, &ctrl);
        let cf_modal = cf_layout.hit_map.modal_rect.expect("confirm modal_rect");
        assert_eq!(cf_buf[(cf_modal.x, cf_modal.y)].bg, Color::Reset);
        assert_eq!(cf_buf[(cf_modal.x + 2, cf_modal.y + 2)].bg, Color::Reset);
        ctrl.commit_render(cf_layout);
        assert!(ctrl.handle_click(0, 0, false));
        assert!(matches!(ctrl.mode, Mode::Normal));

        // 4. Floating top-right slide-in toast renders at body_y0 inside right border, click & TTL dismiss.
        ctrl.set_toast("created fresh", false);
        assert!(ctrl.toast.is_some());
        if let Some(t) = ctrl.toast.as_mut() {
            t.created_at = Instant::now() - Duration::from_millis(TOAST_SLIDE_MS + 50);
        }
        let mut toast_buf = Buffer::empty(area);
        let t_layout = render_frame(&mut toast_buf, area, &ctrl);
        let tr = t_layout.hit_map.toast_rect.expect("floating toast_rect");
        assert_eq!(tr.y, t_layout.hit_map.left.y);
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
        let expired =
            ctrl.toast.as_ref().unwrap().created_at + Duration::from_millis(TOAST_OK_TTL_MS + 10);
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

        let left_x = ctrl.hit_map.left.x + 2;
        let panes_x = ctrl.hit_map.panes.x + 2;
        let peek_x = ctrl.hit_map.panes.right() + 4;
        let panes_empty_y = ctrl.hit_map.left.bottom() - 2;
        let left_div_y = ctrl.hit_map.left_div_y.expect("expected left divider");
        let top_empty_y = left_div_y - 2;
        let header_y = ctrl.hit_map.left.y - 1;

        // 1. Clicking empty space inside the Panes box focuses Panes.
        assert!(ctrl.handle_click(panes_x, panes_empty_y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);

        // 2. Clicking empty space inside the spacious Top box (Sessions) focuses Left + Sessions.
        assert!(
            !ctrl
                .hit_map
                .left_rows
                .iter()
                .any(|h| h.rect.contains(Position::new(left_x, top_empty_y)))
        );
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
        let bar_y = ctrl.hit_map.left.bottom() + 1;
        let bar_empty_x = ctrl.hit_map.panes.right().saturating_sub(4);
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
        assert!(matches!(ctrl.mode, Mode::Prompt(_)));
        assert_eq!(prompt(&ctrl).machine.as_deref(), Some("empty"));
    }

    #[test]
    fn inbox_focus_survives_switching_to_no_agents_machine_and_back() {
        let mut snap = sample_snapshot(true, Some("inbox"));
        // Give `vps` a second session (still 0 agents) and add a completely empty host.
        snap.snapshot.entries.push(StatusEntry {
            key: "session:vps:ops".into(),
            section: "session".into(),
            state: "detached".into(),
            title: "vps:ops".into(),
            session: "vps:ops".into(),
            ..Default::default()
        });
        snap.snapshot
            .machines
            .push(("empty".into(), "connected".into()));

        let mut ctrl = HubController::new("inbox");
        assert!(ctrl.apply_snapshot(snap.clone()));
        assert_eq!(ctrl.active_machine, "");
        assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.selected_key, "osc:10:");

        // 1. Switch to `vps` (has sessions, 0 agents) -> falls back to Sessions.
        //    Browsing `vps` sessions with `j` must NOT overwrite the `ctrl+.` Inbox preference.
        assert!(ctrl.select_machine("vps"));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.selected_key, "session:vps:prod");
        assert!(ctrl.handle_char('j'));
        assert_eq!(ctrl.selected_key, "session:vps:ops");
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

        // 2. Switch back to `local` (has agents) -> must restore focus to Agents (Inbox)!
        assert!(ctrl.select_machine(""));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.selected_key, "osc:10:");

        // 3. Switch to `empty` (0 sessions, 0 agents) and back -> must also restore Agents (Inbox)!
        assert!(ctrl.select_machine("empty"));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl.select_machine(""));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl.selected_key, "osc:10:");

        // 4. Explicit switch to Sessions on `local` (`Tab`) IS preserved across machine switches.
        assert!(ctrl.toggle_section());
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl.select_machine("vps"));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl.select_machine(""));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert_eq!(ctrl.selected_key, "session:dev");

        // 5. Opening `ctrl+.` directly on a no-agents host (`vps`) falls back to Sessions on `vps`,
        //    then switching to `local` (which has agents) focuses Agents (Inbox).
        let mut snap_vps = snap;
        snap_vps.snapshot.current_session = "vps:prod".into();
        let mut ctrl2 = HubController::new("inbox");
        assert!(ctrl2.apply_snapshot(snap_vps));
        assert_eq!(ctrl2.active_machine, "vps");
        assert_eq!(ctrl2.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl2.select_machine(""));
        assert_eq!(ctrl2.focused_pane, HUB_VIEW_INBOX);
        assert_eq!(ctrl2.selected_key, "osc:10:");
    }

    #[test]
    fn hidden_sessions_tag_only_yazi_dot_scope_and_daemon_show_hidden() {
        let mut snap = sample_snapshot(true, Some("sessions"));
        // Add an open hidden session (`logs`) and a detached hidden session (`worker`).
        snap.snapshot.entries.push(StatusEntry {
            key: "session:logs".into(),
            section: "session".into(),
            state: "open".into(),
            session: "logs".into(),
            hidden: true,
            ..Default::default()
        });
        snap.snapshot.entries.push(StatusEntry {
            key: "session:worker".into(),
            section: "session".into(),
            state: "detached".into(),
            session: "worker".into(),
            hidden: true,
            ..Default::default()
        });

        let mut ctrl = HubController::new("sessions");
        assert!(ctrl.apply_snapshot(snap));
        render_and_commit(&mut ctrl, 120, 24);

        // 1. When show_hidden == false, open hidden `logs` stays visible while detached `worker` is tucked.
        let session_names: Vec<&str> = ctrl
            .rows
            .iter()
            .filter(|r| r.is_session())
            .map(|r| r.entry.session.as_str())
            .collect();
        assert_eq!(session_names, vec!["dev", "logs"]);

        // 2. Pressing `H` on open session `dev` is Tag Only: emits SetHidden(true), keeps `dev` open & visible.
        assert_eq!(ctrl.selected_key, "session:dev");
        ctrl.take_actions();
        assert!(ctrl.handle_char('H'));
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        let hide_req_id = acts[0].id;
        assert_eq!(
            acts[0].action,
            HubAction::SetHidden {
                session: "dev".into(),
                hidden: true,
            }
        );
        assert!(
            ctrl.rows
                .iter()
                .any(|r| r.key == "session:dev" && r.entry.hidden && r.entry.state == "open")
        );

        // 3. Pressing `.` in Sessions emits SetShowHidden(true) and reveals tucked `worker` in 0 ms.
        assert!(ctrl.handle_char('.'));
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        let dot_req_id = acts[0].id;
        assert_eq!(
            acts[0].action,
            HubAction::SetShowHidden { show_hidden: true }
        );
        assert!(ctrl.snapshot.show_hidden);
        assert!(ctrl.rows.iter().any(|r| r.key == "session:worker"));

        // Settle pending RPC replies, then re-open Hub (`shown: true`) with daemon-owned `show_hidden: true`.
        ctrl.apply_reply(ReplyMessage {
            id: hide_req_id,
            error: None,
        });
        ctrl.apply_reply(ReplyMessage {
            id: dot_req_id,
            error: None,
        });
        let mut reopen = sample_snapshot(true, Some("sessions"));
        reopen.snapshot.show_hidden = true;
        reopen.snapshot.entries.push(StatusEntry {
            key: "session:worker".into(),
            section: "session".into(),
            state: "detached".into(),
            session: "worker".into(),
            hidden: true,
            ..Default::default()
        });
        assert!(ctrl.apply_snapshot(reopen));
        assert!(ctrl.snapshot.show_hidden);
        assert!(ctrl.rows.iter().any(|r| r.key == "session:worker"));
        render_and_commit(&mut ctrl, 120, 24);

        // 5. `.` is strictly scoped to Left + Sessions: no-op in Inbox, Panes, and Peek.
        assert!(ctrl.focus_section(HUB_VIEW_INBOX));
        ctrl.take_actions();
        assert!(!ctrl.handle_char('.'));
        assert!(ctrl.take_actions().is_empty());

        assert!(ctrl.focus_section(HUB_VIEW_SESSIONS));
        assert_eq!(ctrl.selected_key, "session:dev");
        render_and_commit(&mut ctrl, 120, 24);
        ctrl.take_actions();
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Panes);
        assert!(!ctrl.handle_char('.'));
        assert!(ctrl.handle_char('l'));
        assert!(ctrl.handle_char('l'));
        assert_eq!(ctrl.focus_col, FocusCol::Peek);
        assert!(!ctrl.handle_char('.'));
        assert!(ctrl.take_actions().is_empty());

        // 6. Clicking the Sessions top-border `[👻 N]` indicator focuses Sessions and toggles show_hidden.
        let toggle_rect = ctrl
            .hit_map
            .hidden_toggle
            .expect("expected top-border hidden_toggle rect");
        assert!(ctrl.handle_click(toggle_rect.x, toggle_rect.y, false));
        assert_eq!(ctrl.focus_col, FocusCol::Left);
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(!ctrl.snapshot.show_hidden);
        let toggle_acts = ctrl.take_actions();
        let last_act = toggle_acts.last().unwrap();
        assert_eq!(
            last_act.action,
            HubAction::SetShowHidden { show_hidden: false }
        );
        ctrl.apply_reply(ReplyMessage {
            id: last_act.id,
            error: None,
        });

        // 7. All-hidden host (0 visible sessions, 0 inbox items): Sessions keeps focus and `.` reveals them!
        let all_hidden = SnapshotMessage {
            snapshot: StatusSnapshot {
                entries: vec![StatusEntry {
                    key: "session:daemon1".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "daemon1".into(),
                    hidden: true,
                    ..Default::default()
                }],
                show_hidden: false,
                ..Default::default()
            },
            shown: true,
            view: Some("sessions".into()),
        };
        assert!(ctrl.apply_snapshot(all_hidden));
        assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
        assert!(ctrl.rows.is_empty());
        ctrl.take_actions();
        assert!(ctrl.handle_char('.'));
        assert!(ctrl.snapshot.show_hidden);
        assert_eq!(ctrl.rows.len(), 1);
        assert_eq!(ctrl.selected_key, "session:daemon1");
    }

    #[test]
    fn quick_search_ctrl_a_w_vs_slash_navigation_deep_pane_jump_and_live_refresh() {
        let mut snap = sample_snapshot(true, Some("sessions"));
        // Add 2 panes on detached remote `vps:prod` + a tucked hidden daemon `redis`.
        snap.snapshot.session_panes.insert(
            "vps:prod".into(),
            vec![
                StatusEntry {
                    key: "pane:vps/t1".into(),
                    section: "pane".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "Fix OAuth".into(),
                    session: "vps:prod".into(),
                    cwd: "/srv/api".into(),
                    hc_id: "vps/t1".into(),
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:vps/t2".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "btop".into(),
                    session: "vps:prod".into(),
                    cwd: "/srv/api".into(),
                    hc_id: "vps/t2".into(),
                    ..Default::default()
                },
            ],
        );
        snap.snapshot.entries.push(StatusEntry {
            key: "session:redis".into(),
            section: "session".into(),
            state: "detached".into(),
            session: "redis".into(),
            cwd: "/srv/redis".into(),
            hidden: true,
            ..Default::default()
        });

        // 1. Inside 3-pane Hub: `/` enters Mode::Search (`return_to_hub = true`) & emits SetView("search").
        let mut ctrl = HubController::new("sessions");
        assert!(ctrl.apply_snapshot(snap.clone()));
        render_and_commit(&mut ctrl, 120, 24);
        ctrl.take_actions();

        assert!(ctrl.handle_char('/'));
        assert!(matches!(ctrl.mode, Mode::Search(ref s) if s.return_to_hub));
        let acts = ctrl.take_actions();
        assert_eq!(acts.len(), 1);
        assert_eq!(
            acts[0].action,
            HubAction::SetView {
                view: HUB_VIEW_SEARCH
            }
        );

        // Typing `/` Search and pressing `Esc` returns to 3-pane Mode::Normal (never hides Hub!).
        assert!(ctrl.handle_text("vps prod", false));
        match &ctrl.mode {
            Mode::Search(s) => {
                assert_eq!(s.results.len(), 1);
                assert_eq!(s.results[0].key, "sess:vps:prod");
            }
            _ => panic!("expected Mode::Search"),
        }
        render_and_commit(&mut ctrl, 120, 24);

        // Click clear `×` button in search input bar resets query and restores full session list.
        let clear_rect = ctrl
            .hit_map
            .search_clear
            .expect("expected search_clear hit");
        assert!(ctrl.handle_click(clear_rect.x + 1, clear_rect.y, false));
        match &ctrl.mode {
            Mode::Search(s) => {
                assert_eq!(s.input.value(), "");
                assert!(s.results.len() >= 2);
            }
            _ => panic!("expected Mode::Search"),
        }

        // Background snapshot update (`shown: false, view: None`) preserves query & selected item key.
        assert!(ctrl.handle_text("vp", false));
        let mut bg_snap = snap.clone();
        bg_snap.shown = false;
        bg_snap.view = None;
        assert!(ctrl.apply_snapshot(bg_snap));
        match &ctrl.mode {
            Mode::Search(s) => {
                assert_eq!(s.input.value(), "vp");
                assert_eq!(s.results[0].key, "sess:vps:prod");
            }
            _ => panic!("expected Mode::Search"),
        }

        // `Ctrl+O` opens interactive Peek overlay without hiding Hub.
        ctrl.take_actions();
        assert!(!ctrl.handle_key(KeyEvent {
            code: KeyCode::Char('o'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert!(!ctrl.hiding);
        let peek_acts = ctrl.take_actions();
        assert_eq!(peek_acts.len(), 1);
        assert_eq!(
            peek_acts[0].action,
            HubAction::Peek {
                hc_id: "vps/t1".into()
            }
        );

        // `Esc` from `/` returns to 3-pane Mode::Normal and emits SetView("sessions").
        assert!(ctrl.handle_key(KeyEvent {
            code: KeyCode::Escape,
            mods: Modifiers::default(),
        }));
        assert!(matches!(ctrl.mode, Mode::Normal));
        assert!(!ctrl.hiding);
        assert_eq!(
            ctrl.take_actions()[0].action,
            HubAction::SetView {
                view: HUB_VIEW_SESSIONS
            }
        );

        // 2. Direct `ctrl+a>w` (`--view search`): `Esc` closes Hub straight back to terminal (`HubAction::Back`).
        let mut direct_snap = snap.clone();
        direct_snap.view = Some("search".into());
        let mut direct = HubController::new("search");
        assert!(direct.apply_snapshot(direct_snap.clone()));
        assert!(matches!(direct.mode, Mode::Search(ref s) if !s.return_to_hub));
        // Must not emit any stray SetView("sessions") on startup!
        assert!(
            direct
                .take_actions()
                .iter()
                .all(|a| !matches!(a.action, HubAction::SetView { .. }))
        );

        assert!(!direct.handle_key(KeyEvent {
            code: KeyCode::Escape,
            mods: Modifiers::default(),
        }));
        assert!(direct.hiding);
        assert!(
            direct
                .take_actions()
                .iter()
                .any(|a| a.action == HubAction::Back)
        );

        // 3. Session jump (`Enter` on collapsed `"vps prod"`) vs Deep-Pane jump (`"vps prod btop"`).
        let mut jump_sess = HubController::new("search");
        jump_sess.apply_snapshot(direct_snap.clone());
        jump_sess.take_actions();
        assert!(jump_sess.handle_text("vps prod", false));
        assert!(!jump_sess.handle_key(KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers::default(),
        }));
        assert!(jump_sess.hiding);
        assert!(jump_sess.take_actions().iter().any(|a| {
            a.action
                == HubAction::Open {
                    session: "vps:prod".into(),
                }
        }));

        let mut jump_pane = HubController::new("search");
        jump_pane.apply_snapshot(direct_snap.clone());
        jump_pane.take_actions();
        assert!(jump_pane.handle_text("vps prod btop", false));
        assert!(!jump_pane.handle_key(KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers::default(),
        }));
        assert!(jump_pane.hiding);
        assert!(jump_pane.take_actions().iter().any(|a| {
            a.action
                == HubAction::Attach {
                    hc_id: "vps/t2".into(),
                    session: "vps:prod".into(),
                    cwd: "/srv/api".into(),
                    title: "btop".into(),
                }
        }));

        // 4. `Ctrl+J` / `Ctrl+K` navigation and `Alt+2` instant jump, plus hidden `👻` surfacing.
        let mut nav = HubController::new("search");
        nav.apply_snapshot(direct_snap);
        nav.take_actions();
        assert!(nav.handle_key(KeyEvent {
            code: KeyCode::Char('j'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert!(matches!(nav.mode, Mode::Search(ref s) if s.sel_idx == 1));
        assert!(nav.handle_key(KeyEvent {
            code: KeyCode::Char('k'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        }));
        assert!(matches!(nav.mode, Mode::Search(ref s) if s.sel_idx == 0));

        // Typing `"redis"` surfaces tucked hidden daemon `redis` and `Alt+1` jumps to it!
        assert!(nav.handle_text("redis", false));
        assert!(!nav.handle_key(KeyEvent {
            code: KeyCode::Char('1'),
            mods: Modifiers {
                alt: true,
                ..Default::default()
            },
        }));
        assert!(nav.hiding);
        assert!(nav.take_actions().iter().any(|a| {
            a.action
                == HubAction::Open {
                    session: "redis".into(),
                }
        }));
    }
}
