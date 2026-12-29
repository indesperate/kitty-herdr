mod activity;
mod input;
mod mouse;
mod search;
#[cfg(test)]
mod tests;

use crate::hub::activity::ActivityState;
use crate::hub::ansi::{AnsiTemplateSpan, materialize_ansi_template, parse_ansi_template};
use crate::hub::model::{
    ConfirmState, DeleteTarget, FocusCol, FrameLayout, HitMap, Hover, LeftRow, MACHINE_LOCAL,
    MachineItem, Mode, PromptKind, PromptState, SearchState, actions_for, build_machine_items,
    entry_machine, has_animated_entries, resolve_pane_program_icon, right_actions_for,
    session_machine,
};
use crate::hub::pending::{PendingChanges, resulting_session};
use crate::hub::search::SearchEngine;
use crate::hub::tiles::{Dir, Tile, spatial_move};
use crate::protocol::{
    HUB_VIEW_ACTIVITY, HUB_VIEW_SEARCH, HubAction, HubOutgoing, PreviewMessage, ReplyMessage,
    SnapshotMessage, StatusEntry, StatusSnapshot, normalize_hub_view,
};
use crate::session::split_session_display;
use ratatui::{style::Color, text::Span};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tui_input::Input;

type ParsedPreviewEntry = (usize, Vec<Option<Vec<AnsiTemplateSpan>>>);

const TOAST_SLIDE_MS: u64 = 120;
const TOAST_SLIDE_STEP_MS: u64 = 30;
const TOAST_OK_TTL_MS: u64 = 2_600;
const TOAST_ERR_TTL_MS: u64 = 4_500;
const TOAST_PENDING_TTL_MS: u64 = 10_000;

#[derive(Debug, Clone)]
pub(super) struct ToastState {
    pub(super) text: String,
    pub(super) is_error: bool,
    created_at: Instant,
    duration: Duration,
}

impl ToastState {
    pub(super) fn slide_progress(&self, now: Instant) -> f64 {
        let elapsed_ms = now.saturating_duration_since(self.created_at).as_millis() as f64;
        (elapsed_ms / TOAST_SLIDE_MS as f64).clamp(0.0, 1.0)
    }
}

/// Tracks which of the 48 deterministic badged Rex capsule slots (`U+100100..=U+10012F`) have
/// been registered in this Hub window at the current `cell_aspect`.
#[derive(Default)]
struct HubBadgedIconCache {
    vb_w: u32,
    registered_mask: u64,
}

pub(super) struct HubController {
    pub(super) snapshot: StatusSnapshot,
    pub(super) machines: Vec<MachineItem>,
    pub(super) active_machine: String,
    pub(super) focus_col: FocusCol,
    tile_selected: bool,
    pub(super) reveal_selection: bool,
    pub(super) rows: Vec<LeftRow>,
    pub(super) selected_key: String,
    pub(super) detail_sel_idx: usize,
    nav_x: f64,
    pub(super) sessions_scroll: usize,
    pub(super) panes_scroll: u16,
    pub(super) peek_scroll: usize,
    pub(super) hover: Hover,
    last_mouse_pos: Option<(u16, u16)>,
    pub(super) peek_tile_key: String,
    pub(super) hit_map: HitMap,
    pending_tile_key: String,
    preview_cache: HashMap<i64, Vec<String>>,
    parsed_preview_cache: RefCell<HashMap<i64, ParsedPreviewEntry>>,
    inspected_window_id: Option<i64>,
    pub(super) search_engine: RefCell<SearchEngine>,

    pub(super) mode: Mode,
    pub(super) toast: Option<ToastState>,
    pub(super) anim_frame: usize,
    pub(super) has_snapshot: bool,
    pub(super) hiding: bool,
    snapshot_animated: bool,
    next_req_id: u64,
    pending: PendingChanges,
    outgoing: Vec<HubOutgoing>,
    badged_icons: HubBadgedIconCache,
}

fn build_left_rows(snapshot: &StatusSnapshot, machine: &str) -> Vec<LeftRow> {
    snapshot
        .entries
        .iter()
        .filter(|e| {
            e.section == "session"
                && entry_machine(e) == machine
                && (snapshot.show_hidden || !e.is_tucked_hidden())
        })
        .enumerate()
        .map(|(i, e)| LeftRow {
            key: e.key.clone(),
            entry: e.clone(),
            digit: (i < 9).then_some(i + 1),
        })
        .collect()
}

impl HubController {
    pub(super) fn new(initial_view: &str) -> Self {
        let view = normalize_hub_view(initial_view);
        let mode = match view {
            HUB_VIEW_SEARCH => Mode::Search(SearchState::new(MACHINE_LOCAL.to_owned())),
            HUB_VIEW_ACTIVITY => Mode::Activity(ActivityState::new()),
            _ => Mode::Normal,
        };
        Self {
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
            panes_scroll: 0,
            peek_scroll: 0,
            hover: Hover::default(),
            last_mouse_pos: None,
            peek_tile_key: String::new(),
            hit_map: HitMap::default(),
            pending_tile_key: String::new(),
            preview_cache: HashMap::new(),
            parsed_preview_cache: RefCell::new(HashMap::new()),
            inspected_window_id: None,
            search_engine: RefCell::new(SearchEngine::default()),
            mode,
            toast: None,
            anim_frame: 0,
            has_snapshot: false,
            hiding: false,
            snapshot_animated: false,
            next_req_id: 0,
            pending: PendingChanges::default(),
            outgoing: Vec::new(),
            badged_icons: HubBadgedIconCache::default(),
        }
    }

    /// Register any not-yet-uploaded badged Rex capsules (`U+100100..=U+10012F`) needed by unseen
    /// items in the current Hub/Activity snapshot for `cell_aspect`, returning APC bytes to emit
    /// before drawing the frame.
    pub(super) fn prepare_badged_icons(&mut self, cell_aspect: f64) -> String {
        let next_vb_w = crate::icons::rex_static_vb_w(cell_aspect);
        if next_vb_w != self.badged_icons.vb_w {
            self.badged_icons.vb_w = next_vb_w;
            self.badged_icons.registered_mask = 0;
        }
        let mut apc = String::new();
        let mut register = |icon: &str| {
            let cp = icon
                .chars()
                .next()
                .map_or(crate::icons::FALLBACK_TERM_CAPSULE.cp, |c| c as u32);
            let idx = crate::icons::rex_capsule_slot_index(cp);
            let bit = 1u64 << idx;
            if (self.badged_icons.registered_mask & bit) == 0 {
                self.badged_icons.registered_mask |= bit;
                crate::icons::append_badged_rex_capsule_apc(
                    &mut apc,
                    crate::icons::HUB_BADGED_REX_BASE + idx as u32,
                    crate::icons::rex_capsule_spec(cp),
                    cell_aspect,
                );
            }
        };
        if let Mode::Activity(activity) = &self.mode {
            for item in &activity.items {
                if item.entry.is_unseen_attention() {
                    let (pi, _) = resolve_pane_program_icon(None, Some(&item.entry));
                    register(pi);
                }
            }
        }
        for pane in self.snapshot.session_panes.values().flatten() {
            if pane.is_unseen_attention() {
                let (pi, _) = resolve_pane_program_icon(Some(pane), None);
                register(pi);
            }
        }
        apc
    }

    pub(super) fn take_actions(&mut self) -> Vec<HubOutgoing> {
        std::mem::take(&mut self.outgoing)
    }

    pub(super) fn inspected_window_id(&self) -> Option<i64> {
        self.inspected_window_id
    }

    pub(super) fn preview_lines(&self, window_id: i64) -> Option<&[String]> {
        self.preview_cache.get(&window_id).map(Vec::as_slice)
    }

    pub(super) fn render_preview_line(
        &self,
        wid: i64,
        line_idx: usize,
        content_w: usize,
        default_bg: Color,
    ) -> Vec<Span<'static>> {
        let Some(lines) = self.preview_cache.get(&wid) else {
            return Vec::new();
        };
        let Some(raw) = lines.get(line_idx) else {
            return Vec::new();
        };
        let mut cache = self.parsed_preview_cache.borrow_mut();
        let entry = cache
            .entry(wid)
            .or_insert_with(|| (content_w, vec![None; lines.len()]));
        if entry.0 != content_w || entry.1.len() != lines.len() {
            *entry = (content_w, vec![None; lines.len()]);
        }
        let template = entry.1[line_idx].get_or_insert_with(|| parse_ansi_template(raw, content_w));
        materialize_ansi_template(template, default_bg)
    }

    pub(super) fn apply_preview(&mut self, msg: PreviewMessage) -> bool {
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
        self.parsed_preview_cache
            .borrow_mut()
            .remove(&msg.window_id);
        self.preview_cache.insert(msg.window_id, msg.lines);
        true
    }

    fn prune_preview_cache(&mut self) {
        if self.preview_cache.is_empty() {
            self.parsed_preview_cache.borrow_mut().clear();
            return;
        }
        let mut live = std::collections::HashSet::new();
        for panes in self.snapshot.session_panes.values() {
            for p in panes {
                if let Some(wid) = p.window_id {
                    live.insert(wid);
                }
            }
        }
        for e in &self.snapshot.entries {
            if let Some(wid) = e.window_id {
                live.insert(wid);
            }
        }
        self.preview_cache.retain(|wid, _| live.contains(wid));
        self.parsed_preview_cache
            .borrow_mut()
            .retain(|wid, _| live.contains(wid));
    }

    pub(super) fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        let now = Instant::now();
        let text = text.into();
        if text.is_empty() {
            self.toast = None;
            return;
        }
        let ttl = if is_error {
            TOAST_ERR_TTL_MS
        } else if text.ends_with('…') {
            TOAST_PENDING_TTL_MS
        } else {
            TOAST_OK_TTL_MS
        };
        let created_at = match &self.toast {
            Some(prev)
                if now.saturating_duration_since(prev.created_at)
                    >= Duration::from_millis(TOAST_SLIDE_MS) =>
            {
                now - Duration::from_millis(TOAST_SLIDE_MS)
            }
            _ => now,
        };
        self.toast = Some(ToastState {
            text,
            is_error,
            created_at,
            duration: Duration::from_millis(ttl),
        });
    }

    fn clear_toast(&mut self) {
        self.toast = None;
    }

    pub(super) fn active_toast(&self, now: Instant) -> Option<&ToastState> {
        let t = self.toast.as_ref()?;
        (now.saturating_duration_since(t.created_at) < t.duration).then_some(t)
    }

    #[cfg(test)]
    fn toast_text(&self) -> &str {
        self.toast.as_ref().map_or("", |t| t.text.as_str())
    }

    pub(super) fn tick_toast(&mut self, now: Instant) -> bool {
        let Some(t) = self.toast.as_ref() else {
            return false;
        };
        if now.saturating_duration_since(t.created_at) >= t.duration {
            self.clear_toast();
            return true;
        }
        false
    }

    pub(super) fn toast_next_deadline(&self, now: Instant) -> Option<Instant> {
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

    fn current_os_machine(&self) -> String {
        session_machine(&self.snapshot.current_session).to_owned()
    }

    pub(super) fn current_row(&self) -> Option<&LeftRow> {
        self.rows.iter().find(|r| r.key == self.selected_key)
    }

    pub(super) fn has_tile_selection(&self) -> bool {
        self.focus_col == FocusCol::Panes
            || (self.focus_col == FocusCol::Peek && self.tile_selected)
    }

    fn current_tile(&self) -> Option<&Tile> {
        if self.has_tile_selection() {
            self.hit_map.tiles.get(self.detail_sel_idx)
        } else {
            None
        }
    }

    pub(super) fn needs_animation(&self) -> bool {
        if self.hiding {
            return false;
        }
        if !self.has_snapshot {
            return true;
        }
        let toast_pulsing = self
            .toast
            .as_ref()
            .is_some_and(|t| t.is_error || t.text.ends_with('…'));
        match &self.mode {
            Mode::Normal => toast_pulsing || self.snapshot_animated,
            Mode::Search(s) => toast_pulsing || s.results.iter().any(|it| it.pulsing),
            Mode::Activity(a) => {
                toast_pulsing
                    || a.items
                        .iter()
                        .any(|it| crate::theme::is_pulsing_state(&it.entry.state))
            }
            Mode::Prompt(_) | Mode::ConfirmRm(_) => false,
        }
    }

    pub(super) fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % crate::theme::ANIM_CYCLE;
    }

    pub(super) fn clamp_after_render(&mut self, hit_map: &HitMap) -> bool {
        let key = std::mem::take(&mut self.pending_tile_key);
        if matches!(self.mode, Mode::Search(_) | Mode::Activity(_)) || !self.has_tile_selection() {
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

    pub(super) fn commit_render(&mut self, layout: FrameLayout) -> Option<(u16, u16)> {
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
        match &mut self.mode {
            Mode::Search(s) => {
                s.scroll = layout.palette_scroll;
                s.reveal_selection = false;
            }
            Mode::Activity(a) => {
                a.scroll = layout.palette_scroll;
                a.reveal_selection = false;
            }
            _ => {
                self.sessions_scroll = layout.sessions_scroll;
                self.panes_scroll = layout.panes_scroll;
                self.peek_scroll = layout.peek_scroll;
                self.reveal_selection = false;
            }
        }
        if !self.hiding && self.inspected_window_id != layout.inspected_window_id {
            self.inspected_window_id = layout.inspected_window_id;
            self.peek_scroll = 0;
            self.emit_action(HubAction::Inspect {
                window_id: layout.inspected_window_id,
            });
        }
        layout.cursor_xy
    }

    fn clear_hover(&mut self) -> bool {
        std::mem::take(&mut self.hover) != Hover::default()
    }

    fn focus_left_col(&mut self) -> bool {
        self.focus_col = FocusCol::Left;
        self.tile_selected = false;
        self.peek_tile_key.clear();
        self.clear_hover();
        true
    }

    fn focus_peek_col(&mut self) -> bool {
        self.focus_col = FocusCol::Peek;
        self.clear_hover();
        true
    }

    fn toggle_show_hidden(&mut self) -> bool {
        let next = !self.snapshot.show_hidden;
        self.run_action(HubAction::SetShowHidden { show_hidden: next }, "");
        true
    }

    fn reject_offline_machine(&mut self, machine: Option<&str>) -> bool {
        if self.is_machine_offline(machine) {
            self.set_toast(format!("{} is offline", machine.unwrap_or("")), true);
            true
        } else {
            false
        }
    }

    pub(super) fn handle_mouse_leave(&mut self) -> bool {
        self.last_mouse_pos = None;
        self.clear_hover()
    }

    pub(super) fn begin_hide(&mut self) {
        self.hiding = true;
        self.preview_cache.clear();
        self.parsed_preview_cache.borrow_mut().clear();
        self.peek_tile_key.clear();
        self.last_mouse_pos = None;
        if self.inspected_window_id.take().is_some() {
            self.emit_action(HubAction::Inspect { window_id: None });
        }
        self.clear_toast();
        self.clear_hover();
    }

    fn run_action(&mut self, action: HubAction, ok_note: impl Into<String>) {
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
                | HubAction::Create { open: true, .. }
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
            if matches!(self.mode, Mode::Search(_)) {
                self.refresh_search_results(false);
            }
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
            HubAction::Create { session, .. } => Some(format!("creating {session}…")),
            HubAction::Rename { new_name, .. } => Some(format!("renaming to {new_name}…")),
            HubAction::NewPane { location, .. } => match *location {
                "vsplit" => Some("splitting right…".to_owned()),
                "hsplit" => Some("splitting down…".to_owned()),
                _ => Some("creating tab…".to_owned()),
            },
            _ => None,
        }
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

    fn select_machine(&mut self, machine_key: &str) -> bool {
        if !self.machines.iter().any(|m| m.key == machine_key)
            || (self.active_machine == machine_key && self.focus_col == FocusCol::Left)
        {
            return false;
        }
        self.active_machine = machine_key.to_owned();
        self.sessions_scroll = 0;
        self.clear_hover();
        self.refresh_selection(false, true, None);
        true
    }

    fn move_machine(&mut self, delta: isize) -> bool {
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

    pub(super) fn select_row_key(&mut self, key: &str) -> bool {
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
        changed
    }

    fn select_tile(&mut self, idx: usize, update_nav_x: bool) -> bool {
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

    fn move_left(&mut self, delta: isize) -> bool {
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

    fn move_tile(&mut self, dir: Dir) -> bool {
        let Some(nxt) = spatial_move(&self.hit_map.tiles, self.detail_sel_idx, dir, self.nav_x)
        else {
            return false;
        };
        self.select_tile(nxt, matches!(dir, Dir::Left | Dir::Right))
    }

    fn rebuild_rows(&mut self, shown: bool, view_changed: bool, select: Option<String>) {
        self.snapshot_animated = has_animated_entries(&self.snapshot);
        self.machines = build_machine_items(&self.snapshot);
        if shown && !self.snapshot.current_session.is_empty() {
            self.active_machine = self.current_os_machine();
        }
        if !self.machines.iter().any(|m| m.key == self.active_machine) {
            self.active_machine.clear();
        }
        self.refresh_selection(shown, view_changed, select);
    }

    fn refresh_selection(&mut self, shown: bool, view_changed: bool, select: Option<String>) {
        self.rows = build_left_rows(&self.snapshot, &self.active_machine);
        if self.rows.is_empty() {
            self.reset_detail();
            self.selected_key.clear();
            return;
        }

        // Background snapshots must not undo wheel scrolling or keyboard focus.
        if !shown && !view_changed && select.is_none() && self.current_row().is_some() {
            if let Some(tile) = self.current_tile() {
                self.pending_tile_key = tile.key.clone();
            }
            return;
        }

        self.reset_detail();
        let current = &self.snapshot.current_session;
        let chosen = if shown && !current.is_empty() {
            self.rows.iter().find(|r| &r.entry.session == current)
        } else {
            select
                .as_ref()
                .and_then(|key| self.rows.iter().find(|r| &r.key == key))
        };
        let chosen = chosen
            .or_else(|| self.current_row().filter(|_| !view_changed))
            .or_else(|| self.rows.first());
        self.selected_key = chosen.map(|r| r.key.clone()).unwrap_or_default();
    }

    pub(super) fn apply_snapshot(&mut self, msg: SnapshotMessage) -> bool {
        let SnapshotMessage {
            mut snapshot,
            shown,
            view,
        } = msg;
        snapshot.machines.retain(|(name, _)| !name.is_empty());
        if !shown && snapshot.current_session.is_empty() {
            snapshot.current_session = std::mem::take(&mut self.snapshot.current_session);
        }
        let prev_err = std::mem::take(&mut self.snapshot.error);
        self.has_snapshot = true;
        self.snapshot = snapshot;

        let norm_view = view.as_deref().map(normalize_hub_view);
        enum RefreshKind {
            Hub(bool),
            Search(bool),
            Activity(bool),
        }

        let refresh = if norm_view == Some(HUB_VIEW_SEARCH)
            || (view.is_none() && matches!(self.mode, Mode::Search(_)))
        {
            let enter_fresh = shown || !matches!(self.mode, Mode::Search(_));
            if enter_fresh {
                self.reset_for_fresh_search();
            }
            RefreshKind::Search(enter_fresh)
        } else if norm_view == Some(HUB_VIEW_ACTIVITY)
            || (view.is_none() && matches!(self.mode, Mode::Activity(_)))
        {
            let enter_fresh = shown || !matches!(self.mode, Mode::Activity(_));
            if enter_fresh {
                self.reset_for_fresh_activity();
            }
            RefreshKind::Activity(enter_fresh)
        } else {
            let view_changed = matches!(self.mode, Mode::Search(_) | Mode::Activity(_));
            if shown || view_changed {
                self.hiding = false;
                self.anim_frame = 0;
                self.sessions_scroll = 0;
                self.last_mouse_pos = None;
                self.cancel_mode();
                self.clear_toast();
            }
            RefreshKind::Hub(view_changed)
        };

        self.pending.rebase(&mut self.snapshot);
        self.prune_preview_cache();
        if !self.snapshot.error.is_empty() && (shown || self.snapshot.error != prev_err) {
            let err = self.snapshot.error.clone();
            self.set_toast(err, true);
        }
        let hub_changed = matches!(refresh, RefreshKind::Hub(true));
        self.rebuild_rows(shown, hub_changed, None);
        match refresh {
            RefreshKind::Search(reset_sel) => self.refresh_search_results(reset_sel),
            RefreshKind::Activity(reset_sel) => self.refresh_activity_items(reset_sel),
            RefreshKind::Hub(_) => {}
        }
        !self.hiding
    }

    pub(super) fn apply_reply(&mut self, msg: ReplyMessage) -> bool {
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
        let name = if !entry.app.is_empty() {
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

    fn trigger_action(&mut self, key: &str) -> bool {
        let row = self.current_row().cloned();
        let allowed = key == "↵"
            || actions_for(row.as_ref(), self.focus_col, &self.snapshot)
                .iter()
                .any(|a| a.key == key)
            || right_actions_for(self.focus_col, &self.snapshot)
                .iter()
                .any(|a| a.key == key);
        if !allowed {
            return false;
        }

        if key == "." {
            return self.toggle_show_hidden();
        }

        if key == "a" && self.focus_col != FocusCol::Panes {
            let machine = (!self.active_machine.is_empty()).then(|| self.active_machine.clone());
            if self.reject_offline_machine(machine.as_deref()) {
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
                    self.activate_pane(&entry, &row.entry.session);
                } else if let Some(t) = tile {
                    self.activate_pane(&t.entry, &t.session);
                } else {
                    self.run_action(
                        HubAction::Open {
                            session: row.entry.session,
                        },
                        "",
                    );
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
                true
            }
            "r" => {
                let (sess_m, short) = split_session_display(&row.entry.session);
                self.open_prompt(PromptState {
                    kind: PromptKind::Rename,
                    input: Input::new(short.to_owned()),
                    machine: sess_m.map(str::to_owned),
                    session_key: row.entry.session.clone(),
                    error: String::new(),
                })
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
}
