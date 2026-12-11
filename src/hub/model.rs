use crate::hub::tiles::Tile;
use crate::protocol::{
    HUB_VIEW_INBOX, HUB_VIEW_TREE, SplitNode, StatusEntry, StatusSnapshot, TabInfo, addr_machine,
    split_session_display,
};
use crate::theme::{self as T, ActionBtn};
use ratatui::{layout::Rect, style::Color};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const SPLIT_MIN_COLS: usize = 64;
pub const RAIL_MIN_COLS: usize = 76;
pub const HUB_MIN_ROWS: u16 = 4;
pub const MACHINE_LOCAL: &str = "";

const ADJECTIVES: [&str; 16] = [
    "amber", "brisk", "calm", "cedar", "clear", "coral", "crisp", "dawn", "ember", "frost",
    "ivory", "lunar", "misty", "olive", "quiet", "swift",
];
const NOUNS: [&str; 16] = [
    "brook", "cliff", "cloud", "crane", "finch", "fjord", "fox", "grove", "hawk", "maple", "otter",
    "peak", "pine", "reef", "river", "stone",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusCol {
    Rail,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Prompt,
    ConfirmRm,
    Peek,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    New,
    Rename,
    AddMachine,
    RenameMachine,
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
    pub pane: &'static str, // HUB_VIEW_TREE | HUB_VIEW_INBOX
    pub kind: String,       // "session" | "osc" | "task"
    pub entry: StatusEntry,
    pub digit: Option<usize>,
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
    pub label: String,
    pub target_name: String,
    pub payload: Value,
    pub ok_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    Machine(String),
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
    pub rail_rows: HashMap<u16, String>,
    pub left_rows: HashMap<u16, usize>,
    pub session_chip: Option<(u16, u16, u16, String)>,
    pub tiles: Vec<Tile>,
    pub buttons: Vec<(u16, u16, u16, &'static str)>,
    pub delete_hits: Vec<DeleteHit>,
    pub rail_x0: u16,
    pub rail_x1: u16,
    pub left_x0: u16,
    pub left_x1: u16,
    pub right_x0: u16,
    pub right_x1: u16,
    pub body_y1: u16,
    pub inbox_div_y: Option<u16>,
    pub selected_rail_rect: Option<Rect>,
    pub selected_left_rect: Option<Rect>,
    pub sep_y: u16,
    pub bar_y: u16,
    pub bot_y: u16,
    pub peek_view_h: u16,
}

impl HitMap {
    pub fn hit_delete(&self, cx: u16, cy: u16) -> Option<&DeleteTarget> {
        self.delete_hits
            .iter()
            .find(|h| cy == h.y && cx >= h.x0 && cx < h.x1)
            .map(|h| &h.target)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameColors {
    pub outer_l: Color,
    pub sep_r: Color,
    pub sep_v: Color,
    pub outer_r: Color,
    pub h_rail: Color,
    pub h_mid: Color,
    pub h_right: Color,
    pub f_rail: bool,
    pub f_mid: bool,
}

pub fn frame_colors(
    active_col: FocusCol,
    show_rail: bool,
    show_right: bool,
    in_normal: bool,
) -> FrameColors {
    let f_rail = in_normal && show_rail && active_col == FocusCol::Rail;
    let f_mid = in_normal && active_col == FocusCol::Middle;
    let f_right = in_normal && show_right && active_col == FocusCol::Right;
    let (fc, bc) = (T::CYAN, T::BORDER);
    FrameColors {
        outer_l: if if show_rail { f_rail } else { f_mid } {
            fc
        } else {
            bc
        },
        sep_r: if f_rail || f_mid { fc } else { bc },
        sep_v: if f_mid || f_right { fc } else { bc },
        outer_r: if if show_right { f_right } else { f_mid } {
            fc
        } else {
            bc
        },
        h_rail: if f_rail { fc } else { bc },
        h_mid: if f_mid { fc } else { bc },
        h_right: if f_right { fc } else { bc },
        f_rail,
        f_mid,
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

pub fn random_session_name() -> String {
    let adj = ADJECTIVES[fastrand::usize(..ADJECTIVES.len())];
    let noun = NOUNS[fastrand::usize(..NOUNS.len())];
    format!("{adj}-{noun}")
}

pub fn validate_session_name(raw: &str) -> Result<String, ()> {
    let name = raw.trim();
    if name.is_empty() || name.contains([':', '\n', '\r']) {
        return Err(());
    }
    Ok(name.to_owned())
}

pub fn validate_machine_name(raw: &str) -> Result<String, ()> {
    let name = raw.trim();
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 || name == "local" {
        return Err(());
    }
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let rest_ok = bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'));
    if !first_ok || !rest_ok {
        return Err(());
    }
    Ok(name.to_owned())
}

pub fn format_session_key(machine: Option<&str>, name: &str) -> String {
    match machine {
        Some(m) if !m.is_empty() => format!("{m}:{name}"),
        _ => name.to_owned(),
    }
}

fn summary_rank(state: &str) -> Option<(u8, &'static str)> {
    match state {
        "error" | "failed" => Some((4, "error")),
        "blocked" => Some((3, "blocked")),
        "working" | "running" => Some((2, "working")),
        "done" | "finished" => Some((1, "done")),
        _ => None,
    }
}

pub fn is_inbox_section(section: &str) -> bool {
    matches!(section, "osc" | "task")
}

pub fn primary_inbox_entries(snapshot: &StatusSnapshot) -> Vec<&StatusEntry> {
    let mut seen_hc: HashSet<&str> = HashSet::new();
    let mut progs = Vec::new();
    for e in &snapshot.entries {
        if !is_inbox_section(&e.section) {
            continue;
        }
        if !e.hc_id.is_empty() {
            if !seen_hc.insert(e.hc_id.as_str()) {
                continue;
            }
        } else if e.section == "osc" && !e.record_id.is_empty() {
            continue;
        }
        progs.push(e);
    }
    progs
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

pub fn snapshot_counts(snapshot: &StatusSnapshot) -> (usize, usize, usize, usize) {
    let (mut errors, mut blocked, mut working, mut done) = (0, 0, 0, 0);
    for e in primary_inbox_entries(snapshot) {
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
    for e in primary_inbox_entries(snapshot) {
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

pub fn build_left_rows(snapshot: &StatusSnapshot, machine: &str) -> Vec<LeftRow> {
    let mut rows = Vec::new();
    let sess: Vec<&StatusEntry> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && entry_machine(e) == machine)
        .collect();
    for (i, e) in sess.into_iter().enumerate() {
        rows.push(LeftRow {
            key: e.key.clone(),
            pane: HUB_VIEW_TREE,
            kind: "session".to_owned(),
            entry: e.clone(),
            digit: if i < 9 { Some(i + 1) } else { None },
        });
    }
    let progs: Vec<&StatusEntry> = primary_inbox_entries(snapshot)
        .into_iter()
        .filter(|e| entry_machine(e) == machine)
        .collect();
    for (i, e) in progs.into_iter().enumerate() {
        rows.push(LeftRow {
            key: e.key.clone(),
            pane: HUB_VIEW_INBOX,
            kind: e.section.clone(),
            entry: e.clone(),
            digit: if i < 9 { Some(i + 1) } else { None },
        });
    }
    rows
}

pub fn find_session_entry<'a>(
    row: &'a LeftRow,
    snapshot: &'a StatusSnapshot,
) -> Option<&'a StatusEntry> {
    if row.kind == "session" {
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
        .cloned()
        .unwrap_or_default();
    let mut panes_by_hc: HashMap<String, StatusEntry> = HashMap::new();
    let mut pane_order: Vec<String> = Vec::new();
    for p in &panes {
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

    if row.kind == "session" {
        if raw_tabs.is_empty() && !pane_order.is_empty() {
            let active = pane_order[0].clone();
            let title = panes
                .first()
                .map(|p| p.tab_title.as_str())
                .filter(|t| !t.is_empty())
                .unwrap_or("main")
                .to_owned();
            raw_tabs.push(TabInfo {
                title,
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
                kind: Some(
                    if row.kind == "task" {
                        "task"
                    } else {
                        "terminal"
                    }
                    .to_owned(),
                ),
                app: e.app.clone(),
                title,
                session: sname.clone(),
                tab_title: e.tab_title.clone(),
                cwd: e.cwd.clone(),
                window_id: e.window_id,
                hc_id: hc_id.clone(),
                exit_code: e.exit_code,
                ..Default::default()
            },
        );
    }

    let mut matching: Vec<TabInfo> = raw_tabs
        .into_iter()
        .filter(|tab| tab.panes.iter().any(|p| p == hc_id))
        .collect();
    if matching.is_empty() {
        let title = if row.entry.tab_title.is_empty() {
            "main".to_owned()
        } else {
            row.entry.tab_title.clone()
        };
        matching.push(TabInfo {
            title,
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
    active_machine: &str,
) -> Vec<ActionBtn> {
    if focus_col == FocusCol::Rail {
        let mut btns = vec![ActionBtn {
            key: "a",
            icon: T::ICON_PLUS,
            label: "add",
            color: T::GREEN,
            primary: true,
        }];
        if active_machine != MACHINE_LOCAL {
            btns.push(ActionBtn {
                key: "r",
                icon: T::ICON_EDIT,
                label: "rename",
                color: T::MAUVE,
                primary: false,
            });
            btns.push(ActionBtn {
                key: "x",
                icon: T::ICON_TRASH,
                label: "delete",
                color: T::RED,
                primary: false,
            });
        }
        return btns;
    }

    let Some(row) = row else {
        return vec![ActionBtn {
            key: "a",
            icon: T::ICON_PLUS,
            label: "new",
            color: T::GREEN,
            primary: true,
        }];
    };

    if focus_col == FocusCol::Right {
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
        let peek = ActionBtn {
            key: "p",
            icon: T::ICON_TERM,
            label: "peek",
            color: T::CYAN,
            primary: true,
        };
        if row.kind != "session" {
            let mut out = splits;
            out.push(peek);
            return out;
        }
        let mut out = vec![ActionBtn {
            key: "t",
            icon: T::ICON_TAB,
            label: "tab",
            color: T::CYAN,
            primary: false,
        }];
        out.extend(splits);
        out.push(ActionBtn {
            key: "x",
            icon: T::ICON_TRASH,
            label: "pane",
            color: T::RED,
            primary: false,
        });
        out.push(ActionBtn {
            key: "X",
            icon: T::ICON_TAB,
            label: "tab",
            color: T::RED,
            primary: false,
        });
        out.push(peek);
        return out;
    }

    if row.kind == "session" {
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

    let mut btns = vec![ActionBtn {
        key: "p",
        icon: T::ICON_TERM,
        label: "peek",
        color: T::CYAN,
        primary: true,
    }];
    if row.kind == "task" && row.entry.state != "running" {
        btns.push(ActionBtn {
            key: "r",
            icon: T::ICON_REFRESH,
            label: "rerun",
            color: T::GREEN,
            primary: false,
        });
    }
    btns.push(ActionBtn {
        key: "x",
        icon: T::ICON_TRASH,
        label: "delete",
        color: T::RED,
        primary: false,
    });
    btns
}

pub fn has_animated_entries(snapshot: &StatusSnapshot) -> bool {
    let is_anim = |s: &str| matches!(s, "working" | "running" | "blocked");
    snapshot.machines.iter().any(|(_, st)| st == "connecting")
        || snapshot
            .entries
            .iter()
            .any(|e| is_inbox_section(&e.section) && is_anim(&e.state))
        || snapshot
            .session_panes
            .values()
            .any(|panes| panes.iter().any(|p| is_anim(&p.state)))
}
