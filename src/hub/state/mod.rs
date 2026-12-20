mod input;
mod mouse;
mod search;
#[cfg(test)]
mod tests;

use crate::hub::model::{
    ConfirmState, DeleteTarget, FocusCol, FrameLayout, HitMap, Hover, LeftRow, MACHINE_LOCAL,
    MachineItem, Mode, PromptKind, PromptState, SearchState, actions_for, build_left_rows,
    build_machine_items, has_animated_entries, other_left_pane, right_actions_for,
    tucked_hidden_count,
};
use crate::hub::pending::{PendingChanges, resulting_session};
use crate::hub::search::SearchEngine;
use crate::hub::tiles::{Dir, Tile, spatial_move};
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS, HubAction, HubOutgoing, PreviewMessage,
    ReplyMessage, SnapshotMessage, StatusEntry, StatusSnapshot, normalize_hub_view,
    normalize_left_pane,
};
use crate::session::split_session_display;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tui_input::Input;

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
    pub(super) fn toast_text(&self) -> &str {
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

    pub(super) fn emit_action(&mut self, action: HubAction) {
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
        let (pane_changed, refresh_search_reset) = if norm_view == Some(HUB_VIEW_SEARCH) {
            let enter_fresh = shown || !matches!(self.mode, Mode::Search(_));
            if enter_fresh {
                self.reset_for_fresh_search();
            }
            (false, Some(enter_fresh))
        } else if view.is_none() && matches!(self.mode, Mode::Search(_)) {
            if shown {
                self.reset_for_fresh_search();
            }
            (false, Some(shown))
        } else {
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
            (pane_changed, None)
        };

        self.pending.rebase(&mut self.snapshot);
        self.prune_preview_cache();
        if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
            let err = self.snapshot.error.clone();
            self.set_toast(err, true);
        }
        self.rebuild_rows(shown, pane_changed, None);
        if let Some(reset_sel) = refresh_search_reset {
            self.refresh_search_results(reset_sel);
        }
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

    pub(super) fn trigger_delete_target(&mut self, target: DeleteTarget) -> bool {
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

    pub(super) fn peek_terminal(&mut self, hc_id: String) -> bool {
        if !hc_id.is_empty() {
            self.run_action(HubAction::Peek { hc_id }, "");
        }
        false
    }

    pub(super) fn activate_pane(&mut self, e: &StatusEntry, session: &str) {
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

    pub(super) fn preferred_tile(&self, entry: Option<&StatusEntry>) -> usize {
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

    pub(super) fn first_visible_tile_idx(&self) -> usize {
        self.hit_map
            .tiles
            .iter()
            .position(Tile::is_visible)
            .unwrap_or(0)
    }
}
