use crate::hub::tiles::Tile;
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_SESSIONS, HubAction, SplitNode, StatusEntry, StatusSnapshot, TabInfo,
    addr_machine, primary_inbox_entries,
};
use crate::session::split_session_display;
use crate::theme::{self as T, ActionBtn};
use ratatui::{layout::Rect, style::Color};
use std::collections::HashMap;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Prompt,
    ConfirmRm,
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
    pub pane: &'static str, // HUB_VIEW_SESSIONS | HUB_VIEW_INBOX
    pub entry: StatusEntry,
    pub digit: Option<usize>,
}

impl LeftRow {
    pub fn is_session(&self) -> bool {
        self.pane == HUB_VIEW_SESSIONS
    }
}

#[derive(Debug, Clone)]
pub struct PromptState {
    pub kind: PromptKind,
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
pub struct DeleteHit {
    pub y: u16,
    pub x0: u16,
    pub x1: u16,
    pub target: DeleteTarget,
}

#[derive(Debug, Clone, Default)]
pub struct HitMap {
    pub host_pills: Vec<(u16, u16, u16, String)>,
    pub host_bar_h: u16,
    pub left_rows: HashMap<u16, usize>,
    pub sessions_max_scroll: usize,
    pub inbox_max_scroll: usize,
    pub tiles: Vec<Tile>,
    pub panes_snap_ys: Vec<u16>,
    pub peek_max_scroll: usize,
    pub peek_page_step: usize,
    pub peek_bottom_anchored: bool,
    pub inspected_entry: Option<StatusEntry>,
    pub inspected_session: String,
    pub buttons: Vec<(u16, u16, u16, &'static str)>,
    pub delete_hits: Vec<DeleteHit>,
    pub left_x0: u16,
    pub left_x1: u16,
    pub panes_x0: u16,
    pub panes_x1: u16,
    pub peek_x0: u16,
    pub peek_x1: u16,
    pub body_y0: u16,
    pub body_y1: u16,
    pub left_div_y: Option<u16>,
    pub modal_rect: Option<Rect>,
    pub toast_rect: Option<Rect>,
}

impl HitMap {
    pub fn hit_host_pill(&self, cx: u16, cy: u16) -> Option<&str> {
        let h = self.host_bar_h.max(1);
        self.host_pills
            .iter()
            .find(|(y, x0, x1, _)| cy >= *y && cy < y.saturating_add(h) && cx >= *x0 && cx < *x1)
            .map(|(_, _, _, k)| k.as_str())
    }

    pub fn hit_delete(&self, cx: u16, cy: u16) -> Option<&DeleteTarget> {
        self.delete_hits
            .iter()
            .find(|h| cy == h.y && cx >= h.x0 && cx < h.x1)
            .map(|h| &h.target)
    }

    pub fn in_modal(&self, cx: u16, cy: u16) -> bool {
        self.modal_rect.is_some_and(|r| {
            cx >= r.x && cx < r.right() && cy >= r.y && cy < r.bottom()
        })
    }

    pub fn hit_toast(&self, cx: u16, cy: u16) -> bool {
        self.toast_rect.is_some_and(|r| {
            cx >= r.x && cx < r.right() && cy >= r.y && cy < r.bottom()
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameColors {
    pub sessions: Color,
    pub inbox: Color,
    pub panes: Color,
    pub peek: Color,
    pub f_sessions: bool,
    pub f_inbox: bool,
    pub f_panes: bool,
    pub f_peek: bool,
}

pub fn frame_colors(active_col: FocusCol, focused_pane: &str, in_normal: bool) -> FrameColors {
    let f_left = in_normal && active_col == FocusCol::Left;
    let f_sessions = f_left && focused_pane == HUB_VIEW_SESSIONS;
    let f_inbox = f_left && focused_pane == HUB_VIEW_INBOX;
    let f_panes = in_normal && active_col == FocusCol::Panes;
    let f_peek = in_normal && active_col == FocusCol::Peek;
    let (fc, bc) = (T::CYAN, T::BORDER);
    FrameColors {
        sessions: if f_sessions { fc } else { bc },
        inbox: if f_inbox { fc } else { bc },
        panes: if f_panes { fc } else { bc },
        peek: if f_peek { fc } else { bc },
        f_sessions,
        f_inbox,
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
    let mut best_rank = 0u8;
    let mut best_state = "";
    for st in states {
        if let Some((rank, norm)) = summary_rank(st)
            && rank > best_rank
        {
            best_rank = rank;
            best_state = norm;
        }
    }
    best_state
}

pub fn counts_from_primary(entries: &[&StatusEntry]) -> (usize, usize, usize, usize) {
    let (mut errors, mut blocked, mut working, mut done) = (0, 0, 0, 0);
    for e in entries {
        let Some((_, st)) = summary_rank(&e.state) else {
            continue;
        };
        match st {
            "error" => errors += 1,
            "blocked" => blocked += 1,
            "working" => working += 1,
            "done" => done += 1,
            _ => {}
        }
    }
    (errors, blocked, working, done)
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
    for e in primary_inbox_entries(&snapshot.entries) {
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

pub fn other_left_pane(pane: &str) -> &'static str {
    if pane == HUB_VIEW_INBOX {
        HUB_VIEW_SESSIONS
    } else {
        HUB_VIEW_INBOX
    }
}

pub fn build_left_rows(
    snapshot: &StatusSnapshot,
    machine: &str,
    top_pane: &str,
) -> Vec<LeftRow> {
    let mut rows = Vec::new();
    let sess: Vec<LeftRow> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && entry_machine(e) == machine)
        .enumerate()
        .map(|(i, e)| LeftRow {
            key: e.key.clone(),
            pane: HUB_VIEW_SESSIONS,
            entry: e.clone(),
            digit: (i < 9).then_some(i + 1),
        })
        .collect();
    let progs: Vec<LeftRow> = primary_inbox_entries(&snapshot.entries)
        .into_iter()
        .filter(|e| entry_machine(e) == machine)
        .enumerate()
        .map(|(i, e)| LeftRow {
            key: e.key.clone(),
            pane: HUB_VIEW_INBOX,
            entry: e.clone(),
            digit: (i < 9).then_some(i + 1),
        })
        .collect();
    if top_pane == HUB_VIEW_INBOX {
        rows.extend(progs);
        rows.extend(sess);
    } else {
        rows.extend(sess);
        rows.extend(progs);
    }
    rows
}

pub fn find_session_entry<'a>(
    row: &'a LeftRow,
    snapshot: &'a StatusSnapshot,
) -> Option<&'a StatusEntry> {
    if row.is_session() {
        return Some(&row.entry);
    }
    snapshot
        .entries
        .iter()
        .find(|e| e.section == "session" && e.session == row.entry.session)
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

pub fn tabs_and_panes_for_row(
    row: &LeftRow,
    snapshot: &StatusSnapshot,
) -> (Vec<TabInfo>, HashMap<String, StatusEntry>) {
    let sname = &row.entry.session;
    let panes = snapshot
        .session_panes
        .get(sname)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut panes_by_hc: HashMap<String, StatusEntry> = HashMap::with_capacity(panes.len());
    let mut pane_order: Vec<String> = Vec::with_capacity(panes.len());
    for p in panes {
        if !p.hc_id.is_empty() {
            if !panes_by_hc.contains_key(&p.hc_id) {
                pane_order.push(p.hc_id.clone());
            }
            panes_by_hc.insert(p.hc_id.clone(), p.clone());
        }
    }
    let mut raw_tabs = snapshot
        .session_tabs
        .get(sname)
        .cloned()
        .unwrap_or_default();

    if row.is_session() {
        if raw_tabs.is_empty() && !pane_order.is_empty() {
            let active = pane_order[0].clone();
            raw_tabs.push(TabInfo {
                panes: pane_order,
                active_hc_id: active,
                splits: None,
            });
        }
        return (raw_tabs, panes_by_hc);
    }

    let hc_id = &row.entry.hc_id;
    if hc_id.is_empty() {
        return (Vec::new(), panes_by_hc);
    }
    if !panes_by_hc.contains_key(hc_id) {
        let e = &row.entry;
        let title = if !e.title.is_empty() {
            e.title.clone()
        } else if !e.app.is_empty() {
            e.app.clone()
        } else {
            hc_id.clone()
        };
        panes_by_hc.insert(
            hc_id.clone(),
            StatusEntry {
                key: format!("pane:{hc_id}"),
                section: "pane".to_owned(),
                state: e.state.clone(),
                app: e.app.clone(),
                title,
                session: sname.clone(),
                cwd: e.cwd.clone(),
                window_id: e.window_id,
                hc_id: hc_id.clone(),
                ..Default::default()
            },
        );
    }

    let mut matching: Vec<TabInfo> = raw_tabs
        .into_iter()
        .filter(|tab| tab.panes.iter().any(|p| p == hc_id))
        .collect();
    if matching.is_empty() {
        matching.push(TabInfo {
            panes: vec![hc_id.clone()],
            active_hc_id: hc_id.clone(),
            splits: Some(SplitNode::Leaf(hc_id.clone())),
        });
    }
    (matching, panes_by_hc)
}

pub fn actions_for(
    row: Option<&LeftRow>,
    focus_col: FocusCol,
    snapshot: &StatusSnapshot,
) -> Vec<ActionBtn> {
    let Some(row) = row else {
        return vec![ActionBtn {
            key: "a",
            icon: T::ICON_PLUS,
            label: "new",
            color: T::GREEN,
            primary: true,
        }];
    };

    if focus_col == FocusCol::Panes {
        let sess = find_session_entry(row, snapshot);
        let is_open = sess.is_some_and(|s| s.state == "open");
        let splits = if is_open {
            vec![
                ActionBtn {
                    key: "|",
                    icon: T::ICON_SPLIT_R,
                    label: "right",
                    color: T::GREEN,
                    primary: false,
                },
                ActionBtn {
                    key: "-",
                    icon: T::ICON_SPLIT_D,
                    label: "down",
                    color: T::MAUVE,
                    primary: false,
                },
            ]
        } else {
            Vec::new()
        };
        let del = ActionBtn {
            key: "x",
            icon: T::ICON_TRASH,
            label: "delete",
            color: T::RED,
            primary: false,
        };
        let peek = ActionBtn {
            key: "p",
            icon: T::ICON_TERM,
            label: "peek",
            color: T::CYAN,
            primary: true,
        };
        if !row.is_session() {
            let mut out = splits;
            out.push(del);
            out.push(peek);
            return out;
        }
        let mut out = vec![ActionBtn {
            key: "a",
            icon: T::ICON_TAB,
            label: "tab",
            color: T::CYAN,
            primary: false,
        }];
        out.extend(splits);
        out.push(del);
        out.push(peek);
        return out;
    }

    if focus_col == FocusCol::Peek {
        let has_pane = (!row.is_session() && !row.entry.hc_id.is_empty())
            || (row.is_session()
                && snapshot
                    .session_panes
                    .get(&row.entry.session)
                    .is_some_and(|p| !p.is_empty()));
        if has_pane {
            return vec![ActionBtn {
                key: "p",
                icon: T::ICON_TERM,
                label: "peek",
                color: T::CYAN,
                primary: true,
            }];
        }
    }

    if row.is_session() {
        return vec![
            ActionBtn {
                key: "a",
                icon: T::ICON_PLUS,
                label: "new",
                color: T::GREEN,
                primary: true,
            },
            ActionBtn {
                key: "r",
                icon: T::ICON_EDIT,
                label: "rename",
                color: T::MAUVE,
                primary: false,
            },
            ActionBtn {
                key: "x",
                icon: T::ICON_TRASH,
                label: "delete",
                color: T::RED,
                primary: false,
            },
        ];
    }

    vec![
        ActionBtn {
            key: "p",
            icon: T::ICON_TERM,
            label: "peek",
            color: T::CYAN,
            primary: true,
        },
        ActionBtn {
            key: "x",
            icon: T::ICON_TRASH,
            label: "delete",
            color: T::RED,
            primary: false,
        },
    ]
}

pub fn has_animated_entries(snapshot: &StatusSnapshot) -> bool {
    snapshot.machines.iter().any(|(_, st)| st == "connecting")
        || snapshot.entries.iter().any(|e| {
            (e.section == "osc" && T::is_pulsing_state(&e.state))
                || (e.section == "session"
                    && e.status_counts
                        .iter()
                        .any(|(st, c)| *c > 0 && T::is_pulsing_state(st)))
        })
        || snapshot
            .session_panes
            .values()
            .any(|panes| panes.iter().any(|p| T::is_pulsing_state(&p.state)))
}
