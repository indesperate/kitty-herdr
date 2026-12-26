use crate::hub::activity::ActivityState;
use crate::hub::search::{CreateSpec, SearchItem};
use crate::hub::tiles::Tile;
use crate::protocol::{
    HubAction, StatusEntry, StatusSnapshot, TabInfo, addr_machine, collapse_ws, primary_osc_entries,
};
use crate::session::split_session_display;
use crate::theme::{self as T, ActionBtn};
use ratatui::{
    layout::{Position, Rect},
    style::Color,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

pub const HUB_MIN_ROWS: u16 = 4;
pub const MACHINE_LOCAL: &str = "";
pub const CLOSE_SLOT: &str = " \u{00d7} ";
pub const CLOSE_SLOT_BLANK: &str = "   ";
pub const DELETE_MIN_W: usize = 10;
pub const DELETE_RESERVE_W: usize = 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusCol {
    Left,
    Panes,
    Peek,
}

#[derive(Debug, Default)]
pub enum Mode {
    #[default]
    Normal,
    Prompt(PromptState),
    ConfirmRm(ConfirmState),
    Search(SearchState),
    Activity(ActivityState),
}

#[derive(Debug, Clone)]
pub struct SearchState {
    pub input: tui_input::Input,
    pub results: Vec<SearchItem>,
    pub create_spec: Option<CreateSpec>,
    pub target_machine: String,
    pub sel_idx: usize,
    pub scroll: usize,
    pub reveal_selection: bool,
}

impl SearchState {
    pub fn new(target_machine: String) -> Self {
        Self {
            input: tui_input::Input::default(),
            results: Vec::new(),
            create_spec: None,
            target_machine,
            sel_idx: 0,
            scroll: 0,
            reveal_selection: true,
        }
    }

    pub fn selected(&self) -> Option<&SearchItem> {
        self.results.get(self.sel_idx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    New,
    Rename,
}

#[derive(Debug, Clone)]
pub struct MachineItem {
    pub key: String, // "" = local, else remote machine name
    pub label: String,
    pub state: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct LeftRow {
    pub key: String,
    pub entry: StatusEntry,
    pub digit: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct PromptState {
    pub kind: PromptKind,
    pub input: tui_input::Input,
    pub machine: Option<String>,
    pub session_key: String,
    pub error: String,
}

#[derive(Debug, Clone)]
pub struct ConfirmState {
    pub target_name: String,
    pub action: HubAction,
    pub ok_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    LeftRow(String),
    Tile(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit<T> {
    pub rect: Rect,
    pub target: T,
}

fn target_at<T>(hits: &[Hit<T>], pos: Position) -> Option<&T> {
    hits.iter()
        .find(|h| h.rect.contains(pos))
        .map(|h| &h.target)
}

#[derive(Default, PartialEq, Eq)]
pub struct Hover {
    pub host: Option<String>,
    pub left: String,
    pub tile: String,
    pub search_row: String,
    pub search_clear: bool,
    pub search_host_pill: bool,
    pub search_footer_create: bool,
    pub activity_row: String,
    pub activity_clear: bool,
    pub button: &'static str,
    pub delete: Option<DeleteTarget>,
}

#[derive(Default)]
pub struct FrameLayout {
    pub hit_map: HitMap,
    pub sessions_scroll: usize,
    pub search_scroll: usize,
    pub activity_scroll: usize,
    pub panes_scroll: u16,
    pub peek_scroll: usize,
    pub cursor_xy: Option<(u16, u16)>,
    pub inspected_window_id: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct HitMap {
    pub host_pills: Vec<Hit<String>>,
    pub left_rows: Vec<Hit<String>>,
    pub sessions_max_scroll: usize,
    pub search_rows: Vec<Hit<String>>,
    pub search_clear: Option<Rect>,
    pub search_host_pills: Vec<Hit<()>>,
    pub search_footer_create: Option<Rect>,
    pub search_box: Rect,
    pub search_max_scroll: usize,
    pub search_page_step: usize,
    pub activity_rows: Vec<Hit<String>>,
    pub activity_clear: Option<Rect>,
    pub activity_box: Rect,
    pub activity_max_scroll: usize,
    pub activity_page_step: usize,
    pub tiles: Vec<Tile>,
    pub panes_snap_ys: Vec<u16>,
    pub peek_max_scroll: usize,
    pub peek_page_step: usize,
    pub peek_bottom_anchored: bool,
    pub inspected_entry: Option<StatusEntry>,
    pub inspected_session: String,
    pub buttons: Vec<Hit<&'static str>>,
    pub hidden_toggle: Option<Rect>,
    pub delete_hits: Vec<Hit<DeleteTarget>>,
    pub left: Rect,
    pub panes: Rect,
    pub peek: Rect,
    pub modal_rect: Option<Rect>,
    pub toast_rect: Option<Rect>,
}

impl HitMap {
    /// Whether `pos` falls inside an inner box `area` or its 1-row top/bottom glass borders.
    pub fn box_contains(area: Rect, pos: Position) -> bool {
        !area.is_empty()
            && (area.x..area.right()).contains(&pos.x)
            && (area.y.saturating_sub(1)..=area.bottom()).contains(&pos.y)
    }

    pub fn column_at(&self, pos: Position) -> Option<FocusCol> {
        // Include the header and bottom border, but not the host or action bars.
        [
            (self.left, FocusCol::Left),
            (self.panes, FocusCol::Panes),
            (self.peek, FocusCol::Peek),
        ]
        .into_iter()
        .find(|(area, _)| Self::box_contains(*area, pos))
        .map(|(_, column)| column)
    }

    pub fn button_at(&self, pos: Position) -> &'static str {
        target_at(&self.buttons, pos).copied().unwrap_or_default()
    }

    /// Both clicks and hover resolve against the last painted frame. Use
    /// stable row keys, not indices into a potentially newer snapshot.
    pub fn hover_at(&self, pos: Position) -> Hover {
        let button = self.button_at(pos);
        if self.modal_rect.is_some() || !button.is_empty() {
            return Hover {
                button,
                ..Hover::default()
            };
        }
        Hover {
            host: target_at(&self.host_pills, pos).cloned(),
            left: target_at(&self.left_rows, pos).cloned().unwrap_or_default(),
            tile: self
                .tiles
                .iter()
                .find(|tile| tile.rect.contains(pos))
                .map(|tile| tile.key.clone())
                .unwrap_or_default(),
            search_row: target_at(&self.search_rows, pos)
                .cloned()
                .unwrap_or_default(),
            search_clear: self.search_clear.is_some_and(|r| r.contains(pos)),
            search_host_pill: target_at(&self.search_host_pills, pos).is_some(),
            search_footer_create: self.search_footer_create.is_some_and(|r| r.contains(pos)),
            activity_row: target_at(&self.activity_rows, pos)
                .cloned()
                .unwrap_or_default(),
            activity_clear: self.activity_clear.is_some_and(|r| r.contains(pos)),
            delete: target_at(&self.delete_hits, pos).cloned(),
            ..Hover::default()
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameColors {
    pub left: Color,
    pub panes: Color,
    pub peek: Color,
    pub f_sessions: bool,
    pub f_panes: bool,
    pub f_peek: bool,
}

pub fn frame_colors(active_col: FocusCol, in_normal: bool) -> FrameColors {
    let f_sessions = in_normal && active_col == FocusCol::Left;
    let f_panes = in_normal && active_col == FocusCol::Panes;
    let f_peek = in_normal && active_col == FocusCol::Peek;
    let (fc, bc) = (T::CYAN, T::BORDER);
    FrameColors {
        left: if f_sessions { fc } else { bc },
        panes: if f_panes { fc } else { bc },
        peek: if f_peek { fc } else { bc },
        f_sessions,
        f_panes,
        f_peek,
    }
}

pub fn host_visual(is_local: bool, offline: bool) -> (&'static str, Color) {
    let icon = if is_local {
        T::ICON_LOCAL
    } else if offline {
        T::ICON_OFFLINE
    } else {
        T::ICON_REMOTE
    };
    let color = if offline {
        T::RED
    } else if is_local {
        T::CYAN
    } else {
        T::MAUVE
    };
    (icon, color)
}

fn summary_rank(state: &str) -> Option<(u8, &'static str)> {
    match state {
        "error" => Some((4, "error")),
        "blocked" => Some((3, "blocked")),
        "working" => Some((2, "working")),
        "done" => Some((1, "done")),
        _ => None,
    }
}

pub fn highest_status<'a>(states: impl IntoIterator<Item = &'a str>) -> &'static str {
    states
        .into_iter()
        .filter_map(summary_rank)
        .max()
        .map_or("", |(_, state)| state)
}

pub fn session_highest_status(entry: &StatusEntry) -> &'static str {
    highest_status(
        entry
            .status_counts
            .iter()
            .filter(|(_, cnt)| *cnt > 0)
            .map(|(st, _)| st.as_str()),
    )
}

/// Priority rank (`6..=0`) for selecting a session's default inspected/previewed pane:
/// `blocked (6) > error (5) > unseen done (4) > working (3) > seen done (2) > active (1) > first (0)`.
pub fn inspector_pane_rank(
    osc: Option<&StatusEntry>,
    pane: Option<&StatusEntry>,
    is_active: bool,
) -> u8 {
    let (state, unseen) = match osc {
        Some(e) => (e.state.as_str(), e.is_unseen_attention()),
        None => match pane {
            Some(p) => (p.state.as_str(), p.unseen),
            None => ("", false),
        },
    };
    match state {
        "blocked" => 6,
        "error" => 5,
        "done" if unseen => 4,
        "working" => 3,
        "done" => 2,
        _ if is_active => 1,
        _ => 0,
    }
}

/// Shared primary OSC 7501 lookup index used by Hub frame rendering and compact floats.
pub struct PrimaryOscIndex<'a> {
    pub entries: Vec<&'a StatusEntry>,
    pub by_hc: HashMap<&'a str, &'a StatusEntry>,
    pub unseen_sessions: HashSet<&'a str>,
}

impl<'a> PrimaryOscIndex<'a> {
    pub fn build(all_entries: &'a [StatusEntry]) -> Self {
        let entries = primary_osc_entries(all_entries);
        let by_hc = entries
            .iter()
            .filter(|e| !e.hc_id.is_empty())
            .map(|e| (e.hc_id.as_str(), *e))
            .collect();
        let unseen_sessions = entries
            .iter()
            .filter(|e| !e.session.is_empty() && e.is_unseen_attention())
            .map(|e| e.session.as_str())
            .collect();
        Self {
            entries,
            by_hc,
            unseen_sessions,
        }
    }
}

/// Canonical program icon resolver across Hub Panes tiles, Peek inspector, and compact floats.
/// Prefers explicit `app` (`osc.app` -> `pane.app`), then path-safe title matching (`pane.title` -> `osc.title`).
pub fn resolve_pane_program_icon(
    pane: Option<&StatusEntry>,
    osc: Option<&StatusEntry>,
) -> (&'static str, Color) {
    for entry in [osc, pane].into_iter().flatten() {
        let app = collapse_ws(&entry.app);
        if !app.is_empty() {
            return T::program_icon(&app);
        }
    }
    for entry in [pane, osc].into_iter().flatten() {
        let title = collapse_ws(&entry.title);
        if !title.is_empty()
            && title != entry.hc_id
            && !T::is_title_dir_path(&title)
            && let Some(icon) = T::program_icon_match_title(&title)
        {
            return icon;
        }
    }
    (T::ICON_TERM, T::OV1)
}

pub fn counts_from_primary(entries: &[&StatusEntry]) -> T::StatusCounts {
    let mut counts = T::StatusCounts::default();
    for entry in entries {
        match entry.state.as_str() {
            "error" => counts.errors += 1,
            "blocked" => counts.blocked += 1,
            "working" => counts.working += 1,
            "done" => counts.done += 1,
            _ => {}
        }
    }
    counts
}

pub fn entry_machine(entry: &StatusEntry) -> &str {
    if !entry.session.is_empty() {
        return split_session_display(&entry.session)
            .0
            .unwrap_or(MACHINE_LOCAL);
    }
    if !entry.hc_id.is_empty() {
        return addr_machine(&entry.hc_id).unwrap_or(MACHINE_LOCAL);
    }
    MACHINE_LOCAL
}

pub fn build_machine_items(snapshot: &StatusSnapshot) -> Vec<MachineItem> {
    let mut by_machine: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in primary_osc_entries(&snapshot.entries) {
        by_machine
            .entry(entry_machine(e))
            .or_default()
            .push(e.state.as_str());
    }
    // Preserve snapshot.machines insertion order, plus any remote machine found on entries.
    let mut order: Vec<String> = Vec::new();
    let mut remote_states: HashMap<String, String> = HashMap::new();
    for (name, state) in &snapshot.machines {
        if name.is_empty() {
            continue;
        }
        if !remote_states.contains_key(name) {
            order.push(name.clone());
        }
        remote_states.insert(name.clone(), state.clone());
    }
    for e in &snapshot.entries {
        let m = entry_machine(e);
        if !m.is_empty() && !remote_states.contains_key(m) {
            order.push(m.to_owned());
            remote_states.insert(m.to_owned(), "connected".to_owned());
        }
    }

    let mut out = Vec::with_capacity(1 + order.len());
    let local_status = by_machine
        .get(MACHINE_LOCAL)
        .map(|s| highest_status(s.iter().copied()))
        .unwrap_or("");
    out.push(MachineItem {
        key: MACHINE_LOCAL.to_owned(),
        label: "local".to_owned(),
        state: "connected".to_owned(),
        status: local_status.to_owned(),
    });
    for name in order {
        let state = remote_states.remove(&name).unwrap_or_default();
        let status = if matches!(state.as_str(), "connected" | "connecting") {
            by_machine
                .get(name.as_str())
                .map(|s| highest_status(s.iter().copied()))
                .unwrap_or("")
        } else {
            ""
        };
        out.push(MachineItem {
            key: name.clone(),
            label: name,
            state,
            status: status.to_owned(),
        });
    }
    out
}

pub fn tucked_hidden_count(snapshot: &StatusSnapshot, machine: &str) -> usize {
    snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && entry_machine(e) == machine && e.is_tucked_hidden())
        .count()
}

pub fn tucked_hidden_total(snapshot: &StatusSnapshot) -> usize {
    let offline: HashSet<&str> = snapshot
        .machines
        .iter()
        .filter(|(_, st)| st != "connected")
        .map(|(m, _)| m.as_str())
        .collect();
    snapshot
        .entries
        .iter()
        .filter(|e| {
            e.section == "session" && e.is_tucked_hidden() && !offline.contains(entry_machine(e))
        })
        .count()
}

pub fn build_left_rows(snapshot: &StatusSnapshot, machine: &str) -> Vec<LeftRow> {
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

pub fn sub_agents_for<'a>(
    entry: &StatusEntry,
    snapshot: &'a StatusSnapshot,
) -> Vec<&'a StatusEntry> {
    if entry.section != "osc" || entry.hc_id.is_empty() {
        return Vec::new();
    }
    let subs: Vec<&StatusEntry> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "osc" && e.hc_id == entry.hc_id && e.key != entry.key)
        .collect();
    if subs.len() == 1
        && entry.record_id.is_empty()
        && !subs[0].record_id.contains('/')
        && subs[0].state == entry.state
        && subs[0].kind == entry.kind
        && subs[0].progress == entry.progress
        && subs[0].title == entry.title
        && subs[0].msg == entry.msg
    {
        return Vec::new();
    }
    subs
}

pub type PaneIndex<'a> = HashMap<&'a str, &'a StatusEntry>;

/// Session rows borrow their whole split tree (or synthesize a flat tab when
/// live panes arrived before a layout snapshot).
pub fn tabs_and_panes_for_row<'a>(
    row: &'a LeftRow,
    snapshot: &'a StatusSnapshot,
) -> (Cow<'a, [TabInfo]>, PaneIndex<'a>) {
    let session = &row.entry.session;
    let panes = snapshot
        .session_panes
        .get(session)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let tabs = snapshot
        .session_tabs
        .get(session)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let index: PaneIndex = panes
        .iter()
        .filter(|p| !p.hc_id.is_empty())
        .map(|p| (p.hc_id.as_str(), p))
        .collect();

    if !tabs.is_empty() || index.is_empty() {
        return (Cow::Borrowed(tabs), index);
    }
    let mut seen = HashSet::new();
    let ids: Vec<String> = panes
        .iter()
        .filter(|p| !p.hc_id.is_empty() && seen.insert(&p.hc_id))
        .map(|p| p.hc_id.clone())
        .collect();
    let tab = TabInfo {
        active_hc_id: ids[0].clone(),
        panes: ids,
        splits: None,
    };
    (Cow::Owned(vec![tab]), index)
}

const NEW_SESSION: ActionBtn = ActionBtn {
    key: "a",
    icon: T::ICON_PLUS,
    label: "new",
    color: T::GREEN,
    primary: true,
};
const SPLIT_RIGHT: ActionBtn = ActionBtn {
    key: "|",
    icon: T::ICON_SPLIT_R,
    label: "right",
    color: T::GREEN,
    primary: false,
};
const SPLIT_DOWN: ActionBtn = ActionBtn {
    key: "-",
    icon: T::ICON_SPLIT_D,
    label: "down",
    color: T::MAUVE,
    primary: false,
};
const DELETE: ActionBtn = ActionBtn {
    key: "x",
    icon: T::ICON_TRASH,
    label: "delete",
    color: T::RED,
    primary: false,
};
const PEEK: ActionBtn = ActionBtn {
    key: "p",
    icon: T::ICON_TERM,
    label: "peek",
    color: T::CYAN,
    primary: true,
};
const NEW_TAB: ActionBtn = ActionBtn {
    key: "a",
    icon: T::ICON_TAB,
    label: "tab",
    color: T::CYAN,
    primary: false,
};
const RENAME: ActionBtn = ActionBtn {
    key: "r",
    icon: T::ICON_EDIT,
    label: "rename",
    color: T::MAUVE,
    primary: false,
};
const HIDE_SESSION: ActionBtn = ActionBtn {
    key: "H",
    icon: T::ICON_GHOST,
    label: "hide",
    color: T::BLUE,
    primary: false,
};
const UNHIDE_SESSION: ActionBtn = ActionBtn {
    key: "H",
    icon: T::ICON_GHOST,
    label: "unhide",
    color: T::CYAN,
    primary: false,
};
const TOGGLE_HIDDEN_OFF: ActionBtn = ActionBtn {
    key: ".",
    icon: T::ICON_GHOST,
    label: "hidden",
    color: T::OV1,
    primary: false,
};
const TOGGLE_HIDDEN_ON: ActionBtn = ActionBtn {
    key: ".",
    icon: T::ICON_GHOST,
    label: "hidden",
    color: T::CYAN,
    primary: true,
};
const PALETTE_PEEK: ActionBtn = ActionBtn {
    key: "ctrl+o",
    icon: T::ICON_TERM,
    label: "peek",
    color: T::CYAN,
    primary: false,
};
const PALETTE_HOST: ActionBtn = ActionBtn {
    key: "tab",
    icon: T::ICON_REMOTE,
    label: "host",
    color: T::CYAN,
    primary: false,
};
const PALETTE_NEW: ActionBtn = ActionBtn {
    key: "alt+n",
    icon: T::ICON_PLUS,
    label: "new",
    color: T::GREEN,
    primary: false,
};
const PALETTE_HIDDEN_OFF: ActionBtn = ActionBtn {
    key: "alt+h",
    icon: T::ICON_GHOST,
    label: "hidden",
    color: T::OV1,
    primary: false,
};
const PALETTE_HIDDEN_ON: ActionBtn = ActionBtn {
    key: "alt+h",
    icon: T::ICON_GHOST,
    label: "hidden",
    color: T::CYAN,
    primary: true,
};

pub fn actions_for(
    row: Option<&LeftRow>,
    focus_col: FocusCol,
    snapshot: &StatusSnapshot,
) -> &'static [ActionBtn] {
    let Some(row) = row else {
        return &[NEW_SESSION];
    };
    if focus_col == FocusCol::Panes {
        let open = row.entry.is_open();
        return if open {
            &[NEW_TAB, SPLIT_RIGHT, SPLIT_DOWN, DELETE, PEEK]
        } else {
            &[NEW_TAB, DELETE, PEEK]
        };
    }
    if focus_col == FocusCol::Peek {
        let has_pane = snapshot
            .session_panes
            .get(&row.entry.session)
            .is_some_and(|p| !p.is_empty());
        if has_pane {
            return &[PEEK];
        }
    }
    if row.entry.hidden {
        &[NEW_SESSION, UNHIDE_SESSION, RENAME, DELETE]
    } else {
        &[NEW_SESSION, HIDE_SESSION, RENAME, DELETE]
    }
}

pub fn right_actions_for(focus_col: FocusCol, snapshot: &StatusSnapshot) -> &'static [ActionBtn] {
    if focus_col == FocusCol::Left {
        if snapshot.show_hidden {
            &[TOGGLE_HIDDEN_ON]
        } else {
            &[TOGGLE_HIDDEN_OFF]
        }
    } else {
        &[]
    }
}

pub fn search_left_actions(is_create_unlocked: bool, has_hc_id: bool) -> &'static [ActionBtn] {
    if is_create_unlocked {
        &[PALETTE_HOST, PALETTE_NEW]
    } else if has_hc_id {
        &[PALETTE_PEEK, PALETTE_NEW]
    } else {
        &[PALETTE_NEW]
    }
}

pub fn search_right_actions(show_hidden: bool) -> &'static [ActionBtn] {
    if show_hidden {
        &[PALETTE_HIDDEN_ON]
    } else {
        &[PALETTE_HIDDEN_OFF]
    }
}

pub fn activity_actions(has_hc_id: bool) -> &'static [ActionBtn] {
    if has_hc_id { &[PALETTE_PEEK] } else { &[] }
}

pub fn has_animated_entries(snapshot: &StatusSnapshot) -> bool {
    let tucked: HashSet<&str> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && e.is_tucked_hidden())
        .map(|e| e.session.as_str())
        .collect();
    snapshot.machines.iter().any(|(_, st)| st == "connecting")
        || snapshot.entries.iter().any(|e| {
            (e.section == "osc"
                && T::is_pulsing_state(&e.state)
                && (!tucked.contains(e.session.as_str())
                    || snapshot.show_hidden
                    || e.state != "working"))
                || (e.section == "session"
                    && (!tucked.contains(e.session.as_str()) || snapshot.show_hidden)
                    && e.status_counts.iter().any(|(st, c)| {
                        *c > 0
                            && T::is_pulsing_state(st)
                            && (!tucked.contains(e.session.as_str()) || st != "working")
                    }))
        })
        || snapshot.session_panes.iter().any(|(sess, panes)| {
            (!tucked.contains(sess.as_str()) || snapshot.show_hidden)
                && panes.iter().any(|p| T::is_pulsing_state(&p.state))
        })
}
