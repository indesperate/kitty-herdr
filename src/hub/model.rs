use crate::hub::activity::ActivityState;
use crate::hub::search::{CreateSpec, SearchItem};
use crate::hub::tiles::Tile;
use crate::protocol::{
    HubAction, StatusEntry, StatusSnapshot, addr_machine, collapse_ws, primary_osc_entries,
};
use crate::session::split_session_display;
use crate::theme::{self as T, ActionBtn};
use ratatui::{
    layout::{Position, Rect},
    style::Color,
    text::Span,
};
use std::collections::{HashMap, HashSet};

pub(super) const MACHINE_LOCAL: &str = "";
pub(super) const CLOSE_SLOT: &str = " \u{00d7} ";
const CLOSE_SLOT_BLANK: &str = "   ";
pub(super) const DELETE_MIN_W: usize = 10;
pub(super) const DELETE_RESERVE_W: usize = 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusCol {
    Left,
    Panes,
    Peek,
}

#[derive(Debug, Default)]
pub(super) enum Mode {
    #[default]
    Normal,
    Prompt(PromptState),
    ConfirmRm(ConfirmState),
    Search(SearchState),
    Activity(ActivityState),
}

#[derive(Debug, Clone)]
pub(super) struct SearchState {
    pub(super) input: tui_input::Input,
    pub(super) results: Vec<SearchItem>,
    pub(super) create_spec: Option<CreateSpec>,
    pub(super) target_machine: String,
    pub(super) create_host_origin: String,
    pub(super) sel_idx: usize,
    pub(super) scroll: usize,
    pub(super) reveal_selection: bool,
}

impl SearchState {
    pub(super) fn new(target_machine: String) -> Self {
        Self {
            input: tui_input::Input::default(),
            results: Vec::new(),
            create_spec: None,
            create_host_origin: target_machine.clone(),
            target_machine,
            sel_idx: 0,
            scroll: 0,
            reveal_selection: true,
        }
    }

    pub(super) fn selected(&self) -> Option<&SearchItem> {
        self.results.get(self.sel_idx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptKind {
    New,
    Rename,
}

#[derive(Debug, Clone)]
pub(super) struct MachineItem {
    pub(super) key: String, // "" = local, else remote machine name
    pub(super) label: String,
    pub(super) state: String,
    pub(super) status: String,
}

#[derive(Debug, Clone)]
pub(super) struct LeftRow {
    pub(super) key: String,
    pub(super) entry: StatusEntry,
    pub(super) digit: Option<usize>,
}

#[derive(Debug, Clone)]
pub(super) struct PromptState {
    pub(super) kind: PromptKind,
    pub(super) input: tui_input::Input,
    pub(super) machine: Option<String>,
    pub(super) session_key: String,
    pub(super) error: String,
}

#[derive(Debug, Clone)]
pub(super) struct ConfirmState {
    pub(super) target_name: String,
    pub(super) action: HubAction,
    pub(super) ok_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeleteTarget {
    LeftRow(String),
    Tile(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hit<T> {
    pub(super) rect: Rect,
    pub(super) target: T,
}

fn target_at<T>(hits: &[Hit<T>], pos: Position) -> Option<&T> {
    hits.iter()
        .find(|h| h.rect.contains(pos))
        .map(|h| &h.target)
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Hover {
    pub(super) host: Option<String>,
    pub(super) left: String,
    pub(super) tile: String,
    pub(super) palette_row: String,
    pub(super) palette_clear: bool,
    pub(super) search_inline_host_pill: bool,
    pub(super) search_footer_host_pill: bool,
    pub(super) search_footer_create: bool,
    pub(super) button: &'static str,
    pub(super) delete: Option<DeleteTarget>,
}

#[derive(Default)]
pub(super) struct FrameLayout {
    pub(super) hit_map: HitMap,
    pub(super) sessions_scroll: usize,
    pub(super) palette_scroll: usize,
    pub(super) panes_scroll: u16,
    pub(super) peek_scroll: usize,
    pub(super) cursor_xy: Option<(u16, u16)>,
    pub(super) inspected_window_id: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct HitMap {
    pub(super) host_pills: Vec<Hit<String>>,
    pub(super) left_rows: Vec<Hit<String>>,
    pub(super) sessions_max_scroll: usize,
    pub(super) palette_rows: Vec<Hit<String>>,
    pub(super) palette_clear: Option<Rect>,
    pub(super) palette_box: Rect,
    pub(super) palette_max_scroll: usize,
    pub(super) palette_page_step: usize,
    pub(super) search_inline_host_pill: Option<Rect>,
    pub(super) search_footer_host_pill: Option<Rect>,
    pub(super) search_footer_create: Option<Rect>,
    pub(super) tiles: Vec<Tile>,
    pub(super) panes_snap_ys: Vec<u16>,
    pub(super) peek_max_scroll: usize,
    pub(super) peek_page_step: usize,
    pub(super) peek_bottom_anchored: bool,
    pub(super) inspected_entry: Option<StatusEntry>,
    pub(super) buttons: Vec<Hit<&'static str>>,
    pub(super) hidden_toggle: Option<Rect>,
    pub(super) delete_hits: Vec<Hit<DeleteTarget>>,
    pub(super) left: Rect,
    pub(super) panes: Rect,
    pub(super) peek: Rect,
    pub(super) modal_rect: Option<Rect>,
    pub(super) toast_rect: Option<Rect>,
}

impl HitMap {
    /// Whether `pos` falls inside an inner box `area` or its 1-row top/bottom glass borders.
    pub(super) fn box_contains(area: Rect, pos: Position) -> bool {
        !area.is_empty()
            && (area.x..area.right()).contains(&pos.x)
            && (area.y.saturating_sub(1)..=area.bottom()).contains(&pos.y)
    }

    pub(super) fn column_at(&self, pos: Position) -> Option<FocusCol> {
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

    pub(super) fn button_at(&self, pos: Position) -> &'static str {
        target_at(&self.buttons, pos).copied().unwrap_or_default()
    }

    /// Both clicks and hover resolve against the last painted frame. Use
    /// stable row keys, not indices into a potentially newer snapshot.
    pub(super) fn hover_at(&self, pos: Position) -> Hover {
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
            palette_row: target_at(&self.palette_rows, pos)
                .cloned()
                .unwrap_or_default(),
            palette_clear: self.palette_clear.is_some_and(|r| r.contains(pos)),
            search_inline_host_pill: self
                .search_inline_host_pill
                .is_some_and(|r| r.contains(pos)),
            search_footer_host_pill: self
                .search_footer_host_pill
                .is_some_and(|r| r.contains(pos)),
            search_footer_create: self.search_footer_create.is_some_and(|r| r.contains(pos)),
            delete: target_at(&self.delete_hits, pos).cloned(),
            ..Hover::default()
        }
    }
}

pub(super) fn close_slot_span(show: bool, delete_hovered: bool, bg: Color) -> Span<'static> {
    if delete_hovered {
        T::span_styled(CLOSE_SLOT, Some(T::RED), Some(bg), true)
    } else if show {
        T::span_styled(CLOSE_SLOT, Some(T::OV1), Some(bg), false)
    } else {
        T::span_styled(CLOSE_SLOT_BLANK, None, Some(bg), false)
    }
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

fn highest_status<'a>(states: impl IntoIterator<Item = &'a str>) -> &'static str {
    states
        .into_iter()
        .filter_map(summary_rank)
        .max()
        .map_or("", |(_, state)| state)
}

pub(super) fn session_highest_status(entry: &StatusEntry) -> &'static str {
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
pub(super) fn inspector_pane_rank(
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
pub(super) struct PrimaryOscIndex<'a> {
    pub(super) entries: Vec<&'a StatusEntry>,
    pub(super) by_hc: HashMap<&'a str, &'a StatusEntry>,
    pub(super) unseen_sessions: HashSet<&'a str>,
}

impl<'a> PrimaryOscIndex<'a> {
    pub(super) fn build(all_entries: &'a [StatusEntry]) -> Self {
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
pub(super) fn resolve_pane_program_icon(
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
        if title != entry.hc_id
            && let Some(icon) = T::title_program_icon(&title)
        {
            return icon;
        }
    }
    (T::ICON_PROG_TERM, T::OV1)
}

/// Render a Rex program capsule span, switching to the badged corner-dot slot when unseen.
pub(super) fn program_capsule_span(
    icon: &str,
    color: Color,
    bg: Color,
    unseen: bool,
) -> Span<'static> {
    if unseen {
        T::span_styled(
            format!("{}  ", crate::icons::badged_rex_capsule_char(icon)),
            Some(bg),
            Some(bg),
            false,
        )
    } else {
        T::span_styled(
            format!("{icon}{}", T::icon_gap(icon)),
            Some(color),
            Some(bg),
            false,
        )
    }
}

pub(super) fn session_machine(session: &str) -> &str {
    split_session_display(session).0.unwrap_or(MACHINE_LOCAL)
}

pub(super) fn entry_machine(entry: &StatusEntry) -> &str {
    if !entry.session.is_empty() {
        return session_machine(&entry.session);
    }
    if !entry.hc_id.is_empty() {
        return addr_machine(&entry.hc_id).unwrap_or(MACHINE_LOCAL);
    }
    MACHINE_LOCAL
}

pub(super) fn tucked_session_set(snapshot: &StatusSnapshot) -> HashSet<&str> {
    snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && e.is_tucked_hidden())
        .map(|e| e.session.as_str())
        .collect()
}

pub(super) fn offline_machine_set(snapshot: &StatusSnapshot) -> HashSet<&str> {
    snapshot
        .machines
        .iter()
        .filter(|(_, st)| st != "connected")
        .map(|(m, _)| m.as_str())
        .collect()
}

pub(super) fn build_machine_items(snapshot: &StatusSnapshot) -> Vec<MachineItem> {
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

pub(super) fn actions_for(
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

pub(super) fn right_actions_for(
    focus_col: FocusCol,
    snapshot: &StatusSnapshot,
) -> &'static [ActionBtn] {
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

pub(super) fn has_animated_entries(snapshot: &StatusSnapshot) -> bool {
    let tucked = tucked_session_set(snapshot);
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
