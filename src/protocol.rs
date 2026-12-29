use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashMap;

fn null_to_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

const USER_VAR_HC_ACTION: &str = "hc_act";
pub const HUB_VIEW_ACTIVITY: &str = "activity";
pub const HUB_VIEW_SESSIONS: &str = "sessions";
pub const HUB_VIEW_SEARCH: &str = "search";

pub fn normalize_hub_view(raw: &str) -> &'static str {
    match raw {
        HUB_VIEW_SEARCH => HUB_VIEW_SEARCH,
        HUB_VIEW_ACTIVITY => HUB_VIEW_ACTIVITY,
        _ => HUB_VIEW_SESSIONS,
    }
}

/// Encode an outgoing action payload as Kitty OSC 1337 `SetUserVar=hc_act=<b64>\x07`.
pub fn encode_hub_osc<T: Serialize>(payload: &T) -> String {
    let raw = serde_json::to_vec(payload).unwrap_or_default();
    let prefix = "\x1b]1337;SetUserVar=";
    let b64_len = raw.len().div_ceil(3) * 4;
    let mut out = String::with_capacity(prefix.len() + USER_VAR_HC_ACTION.len() + 1 + b64_len + 1);
    out.push_str(prefix);
    out.push_str(USER_VAR_HC_ACTION);
    out.push('=');
    B64.encode_string(raw, &mut out);
    out.push('\x07');
    out
}

/// Outgoing Dock Bar actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BarAction {
    BarReady,
    ToggleHub { view: &'static str },
    NewTab,
    FocusTab { tab_id: i64 },
    CloseTab { tab_id: i64 },
    MoveTab { tab_id: i64, to_index: usize },
}

/// Outgoing Toast actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ToastAction {
    ToastReady,
    JumpAttention {
        addr: String,
    },
    DismissToast,
    ToastHover {
        hovered: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        remaining_ms: Option<u64>,
    },
}

/// Outgoing Transfer float actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum TransferAction {
    TransferReady,
    CancelTransfer { req_id: u64 },
    DismissTransfer { req_id: u64 },
}

/// Outgoing RemoteFile prompt actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action")]
pub enum RemoteFileAction {
    #[serde(rename = "remote_file_ready")]
    Ready,
    #[serde(rename = "remote_file_open")]
    Open { req_id: u64 },
    #[serde(rename = "remote_file_save")]
    Save { req_id: u64, dest: String },
    #[serde(rename = "remote_file_cancel")]
    Cancel { req_id: u64 },
}

/// Outgoing Hub actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum HubAction {
    Ready,
    Back,
    Inspect {
        window_id: Option<i64>,
    },
    Peek {
        hc_id: String,
    },
    Focus {
        window_id: i64,
    },
    Open {
        session: String,
    },
    Attach {
        hc_id: String,
        session: String,
        cwd: String,
        title: String,
    },
    Create {
        session: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        open: bool,
    },
    Rename {
        session: String,
        new_name: String,
    },
    Rm {
        session: String,
    },
    RmTerminal {
        hc_id: String,
    },
    NewPane {
        session: String,
        location: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        window_id: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    SetHidden {
        session: String,
        hidden: bool,
    },
    SetShowHidden {
        show_hidden: bool,
    },
}

/// Outgoing Hub action envelope with optional request correlation `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HubOutgoing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(flatten)]
    pub action: HubAction,
}

impl From<HubAction> for HubOutgoing {
    fn from(action: HubAction) -> Self {
        Self { id: None, action }
    }
}

/// Incoming DCS `@kitty-cmd{...}` messages pushed from Kitty Boss.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "herdr", rename_all = "snake_case")]
pub enum BossMessage {
    Bar(BarState),
    Snapshot(Box<SnapshotMessage>),
    Preview(PreviewMessage),
    Reply(ReplyMessage),
    Toast(ToastMessage),
    Transfer(TransferMessage),
    RemoteFile(RemoteFileMessage),
    Hidden,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct PreviewMessage {
    pub window_id: i64,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum BarSplitNode {
    Leaf(i64),
    Branch {
        #[serde(default = "default_true")]
        h: bool,
        #[serde(default)]
        one: Option<Box<BarSplitNode>>,
        #[serde(default)]
        two: Option<Box<BarSplitNode>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitKind {
    H2,
    V2,
    L3,
    R3,
    T3,
    B3,
    H3,
    V3,
    G4,
    L4,
    R4,
    T4,
    B4,
    H4,
    V4,
    Multi,
}

#[cfg(test)]
impl SplitKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::H2 => "2h",
            Self::V2 => "2v",
            Self::L3 => "3l",
            Self::R3 => "3r",
            Self::T3 => "3t",
            Self::B3 => "3b",
            Self::H3 => "3h",
            Self::V3 => "3v",
            Self::G4 => "4g",
            Self::L4 => "4l",
            Self::R4 => "4r",
            Self::T4 => "4t",
            Self::B4 => "4b",
            Self::H4 => "4h",
            Self::V4 => "4v",
            Self::Multi => "multi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitMap {
    pub kind: SplitKind,
    /// Spatial slot index (`0..pane_count`) of the tab's focused group, or `None` for `Multi` / unknown.
    pub focus: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BarPane {
    pub app: String,
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BarTab {
    pub tab_id: i64,
    pub title: String,
    pub pinned_title: bool,
    pub app: String,
    pub osc_title: String,
    pub cwd: String,
    pub active: bool,
    pub status: String,
    pub status_count: usize,
    pub progress: Option<i64>,
    pub needs_attention: bool,
    pub layout: String,
    pub group_ids: Vec<i64>,
    pub active_group_id: Option<i64>,
    pub splits: Option<BarSplitNode>,
    pub panes: Vec<BarPane>,
}

impl BarTab {
    pub fn is_zoomed(&self) -> bool {
        self.layout == "stack"
    }

    /// Classify this tab's non-float split topology and focused pane slot (`None` for single pane).
    ///
    /// Supported exact topologies (focus-aware):
    /// - All 2-pane: `2h`, `2v`
    /// - All 3-pane: `3l`, `3r`, `3t`, `3b`, `3h`, `3v`
    /// - Regular 4-pane: `4g` (2×2 grid), `4l`/`4r`/`4t`/`4b` (master + 3 stack), `4h`/`4v` (4-strip)
    /// - Fallback (`Multi`, no focused slot): asymmetric nested 4-pane trees and 5+ panes.
    pub fn split_map(&self) -> Option<SplitMap> {
        let count = self.group_ids.len();
        if count <= 1 {
            return None;
        }
        if count > 4 {
            return Some(SplitMap {
                kind: SplitKind::Multi,
                focus: None,
            });
        }
        let focus_in = |ids: &[i64]| {
            self.active_group_id
                .and_then(|active| ids.iter().position(|&id| id == active))
        };
        if let Some(tree) = &self.splits {
            match tree.eval(&self.group_ids) {
                Some(SplitEval::Strip { h, ids }) => {
                    let kind = match (h, ids.len()) {
                        (true, 2) => SplitKind::H2,
                        (false, 2) => SplitKind::V2,
                        (true, 3) => SplitKind::H3,
                        (false, 3) => SplitKind::V3,
                        (true, 4) => SplitKind::H4,
                        (false, 4) => SplitKind::V4,
                        _ => {
                            return Some(SplitMap {
                                kind: SplitKind::Multi,
                                focus: None,
                            });
                        }
                    };
                    return Some(SplitMap {
                        kind,
                        focus: focus_in(&ids),
                    });
                }
                Some(SplitEval::Mapped(kind, ids)) => {
                    return Some(SplitMap {
                        kind,
                        focus: focus_in(&ids),
                    });
                }
                Some(SplitEval::Multi) => {
                    return Some(SplitMap {
                        kind: SplitKind::Multi,
                        focus: None,
                    });
                }
                Some(SplitEval::Leaf(_)) | None => {}
            }
        }
        let active_idx = focus_in(&self.group_ids);
        let (kind, focus) = match (self.layout.as_str(), count) {
            ("horizontal", 2) => (SplitKind::H2, active_idx),
            ("horizontal", 3) => (SplitKind::H3, active_idx),
            ("horizontal", 4) => (SplitKind::H4, active_idx),
            ("vertical", 2) => (SplitKind::V2, active_idx),
            ("vertical", 3) => (SplitKind::V3, active_idx),
            ("vertical", 4) => (SplitKind::V4, active_idx),
            ("tall", 2) => (SplitKind::H2, active_idx),
            ("tall", 3) => (SplitKind::L3, active_idx),
            ("tall", 4) => (SplitKind::L4, active_idx),
            ("fat", 2) => (SplitKind::V2, active_idx),
            ("fat", 3) => (SplitKind::T3, active_idx),
            ("fat", 4) => (SplitKind::T4, active_idx),
            (_, 2) => (SplitKind::H2, active_idx),
            (_, 3) => (SplitKind::L3, active_idx),
            // Kitty's `grid` lays out 4 windows column-major: [TL, BL, TR, BR] -> [0, 2, 1, 3].
            (_, 4) => (
                SplitKind::G4,
                active_idx.and_then(|i| [0, 2, 1, 3].get(i).copied()),
            ),
            _ => (SplitKind::Multi, None),
        };
        Some(SplitMap { kind, focus })
    }

    /// Classify this tab's non-float split topology name (`""` for single pane).
    #[cfg(test)]
    pub fn split_kind(&self) -> &'static str {
        self.split_map().map_or("", |m| m.kind.as_str())
    }
}

enum SplitEval {
    Leaf(i64),
    Strip { h: bool, ids: Vec<i64> },
    Mapped(SplitKind, Vec<i64>),
    Multi,
}

impl SplitEval {
    fn strip_ids(&self, axis: bool) -> Option<&[i64]> {
        match self {
            Self::Leaf(id) => Some(std::slice::from_ref(id)),
            Self::Strip { h, ids } if *h == axis => Some(ids),
            _ => None,
        }
    }
}

impl BarSplitNode {
    // Collapse stale leaves as we classify, preserving spatial slot order for focus tracking.
    fn eval(&self, groups: &[i64]) -> Option<SplitEval> {
        use SplitEval::{Leaf, Mapped, Multi, Strip};
        let (h, one, two) = match self {
            Self::Leaf(id) => return groups.contains(id).then_some(Leaf(*id)),
            Self::Branch { h, one, two } => (*h, one, two),
        };
        let left = one.as_deref().and_then(|n| n.eval(groups));
        let right = two.as_deref().and_then(|n| n.eval(groups));
        let (l, r) = match (left, right) {
            (None, other) | (other, None) => return other,
            (Some(l), Some(r)) => (l, r),
        };
        if let (Some(a), Some(b)) = (l.strip_ids(h), r.strip_ids(h)) {
            if a.len() + b.len() <= 4 {
                let mut ids = Vec::with_capacity(a.len() + b.len());
                ids.extend_from_slice(a);
                ids.extend_from_slice(b);
                return Some(Strip { h, ids });
            }
            return Some(Multi);
        }
        Some(match (l, r) {
            (Leaf(a), Strip { h: ch, ids }) if ch != h => match ids.len() {
                2 => Mapped(
                    if h { SplitKind::L3 } else { SplitKind::T3 },
                    vec![a, ids[0], ids[1]],
                ),
                3 => Mapped(
                    if h { SplitKind::L4 } else { SplitKind::T4 },
                    vec![a, ids[0], ids[1], ids[2]],
                ),
                _ => Multi,
            },
            (Strip { h: ch, ids }, Leaf(b)) if ch != h => match ids.len() {
                2 => Mapped(
                    if h { SplitKind::R3 } else { SplitKind::B3 },
                    vec![ids[0], ids[1], b],
                ),
                3 => Mapped(
                    if h { SplitKind::R4 } else { SplitKind::B4 },
                    vec![ids[0], ids[1], ids[2], b],
                ),
                _ => Multi,
            },
            (Strip { h: h1, ids: a }, Strip { h: h2, ids: b })
                if h1 != h && h2 != h && a.len() == 2 && b.len() == 2 =>
            {
                let slots = if h {
                    vec![a[0], b[0], a[1], b[1]]
                } else {
                    vec![a[0], a[1], b[0], b[1]]
                };
                Mapped(SplitKind::G4, slots)
            }
            _ => Multi,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BarState {
    pub session: String,
    pub tabs: Vec<BarTab>,
    pub errors: usize,
    pub blocked: usize,
    pub working: usize,
    pub done: usize,
    pub hub_open: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SnapshotMessage {
    #[serde(flatten)]
    pub snapshot: StatusSnapshot,
    pub shown: bool,
    pub view: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ReplyMessage {
    pub id: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ToastMessage {
    #[serde(default, deserialize_with = "null_to_default")]
    pub addr: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub app: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub session: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub msg: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub extra_count: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TransferMessage {
    #[serde(default, deserialize_with = "null_to_default")]
    pub req_id: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub phase: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub label: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub route: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub dest: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub bytes_sent: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub bytes_total: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub speed_bps: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub files_done: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub files_total: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RemoteFileMessage {
    #[serde(default, deserialize_with = "null_to_default")]
    pub req_id: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub machine: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub remote_path: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub size: u64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub route: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub can_download: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub default_save_dir: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub error: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Whether `state` is an OSC 7501 attention state (`done`, `blocked`, or `error`).
pub fn is_attention_state(state: &str) -> bool {
    matches!(state, "done" | "blocked" | "error")
}

/// Whether an OSC 7501 status record inside a hidden session should still surface in Activity / Bar.
pub fn hidden_osc_is_attention(state: &str, unseen: bool) -> bool {
    state == "blocked" || (matches!(state, "error" | "done") && unseen)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct StatusEntry {
    pub key: String,
    pub section: String,
    pub state: String,
    pub kind: Option<String>,
    pub progress: Option<i64>,
    pub app: String,
    pub record_id: String,
    pub title: String,
    pub msg: String,
    pub session: String,
    pub cwd: String,
    pub window_id: Option<i64>,
    pub hc_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status_counts: Vec<(String, usize)>,
    pub status_since_ms: u64,
    pub unseen: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
}

impl StatusEntry {
    pub fn is_open(&self) -> bool {
        self.window_id.is_some() || self.state == "open"
    }

    pub fn is_unseen_attention(&self) -> bool {
        self.unseen && is_attention_state(&self.state)
    }

    pub fn is_tucked_hidden(&self) -> bool {
        self.hidden && !self.is_open()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SplitNode {
    Leaf(String),
    Branch {
        #[serde(default = "default_true")]
        h: bool,
        #[serde(default = "default_bias")]
        bias: f64,
        one: Box<SplitNode>,
        two: Box<SplitNode>,
    },
}

fn default_true() -> bool {
    true
}

fn default_bias() -> f64 {
    0.5
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct TabInfo {
    pub panes: Vec<String>,
    pub active_hc_id: String,
    pub splits: Option<SplitNode>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct StatusSnapshot {
    pub entries: Vec<StatusEntry>,
    pub session_panes: HashMap<String, Vec<StatusEntry>>,
    pub session_tabs: HashMap<String, Vec<TabInfo>>,
    pub machines: Vec<(String, String)>,
    pub error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub current_session: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_hidden: bool,
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Filter `entries` down to the deduplicated primary OSC 7501 status entries.
pub fn primary_osc_entries(entries: &[StatusEntry]) -> Vec<&StatusEntry> {
    let mut seen_hc: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut progs = Vec::new();
    for e in entries {
        if e.section != "osc" {
            continue;
        }
        if !e.hc_id.is_empty() {
            if !seen_hc.insert(e.hc_id.as_str()) {
                continue;
            }
        } else if !e.record_id.is_empty() {
            continue;
        }
        progs.push(e);
    }
    progs
}

/// Extract machine prefix from `"machine/t1"`, or `None` for local addresses.
pub fn addr_machine(address: &str) -> Option<&str> {
    let (prefix, _) = address.split_once('/')?;
    if prefix.is_empty() {
        None
    } else {
        Some(prefix)
    }
}

const WRAPPER_BIN_NAMES: [&str; 4] = ["hc", "herdr-core", "herdr-hc-wrap", "kitty-herdr"];

pub fn path_basename(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
}

pub fn collapse_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn argv_program_title<S: AsRef<str>>(argv: &[S]) -> Option<String> {
    let parts: Vec<&str> = argv
        .iter()
        .map(|s| s.as_ref().trim())
        .filter(|s| !s.is_empty())
        .collect();
    let first = *parts.first()?;
    let prog = path_basename(first).trim_start_matches('-');
    if prog.is_empty() {
        return None;
    }
    if crate::icons::SHELL_WRAPPERS.contains(&prog)
        && parts.len() >= 3
        && matches!(parts[1], "-c" | "-lc")
    {
        let cmd = collapse_ws(parts[2]);
        if !cmd.is_empty() {
            return Some(cmd.chars().take(40).collect());
        }
    }
    if WRAPPER_BIN_NAMES.contains(&prog) {
        return None;
    }
    Some(prog.to_owned())
}

fn json_argv_strings(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Resolve `(default_title, initial_title)` from a herdr-core terminal record and optional fallback argv.
pub fn term_window_titles_with_argv<S: AsRef<str>>(
    term: Option<&Value>,
    fallback_argv: &[S],
    fallback: &str,
) -> (String, String) {
    let live_title = term
        .and_then(|t| t.get("title"))
        .and_then(Value::as_str)
        .map(collapse_ws)
        .unwrap_or_default();
    let fg_argv = json_argv_strings(
        term.and_then(|t| t.get("foreground"))
            .and_then(|fg| fg.get("argv")),
    );
    let root_argv = json_argv_strings(term.and_then(|t| t.get("argv")));

    let fg_prog = argv_program_title(&fg_argv).unwrap_or_default();
    let root_prog = argv_program_title(&root_argv).unwrap_or_default();
    let fb_prog = argv_program_title(fallback_argv).unwrap_or_default();
    let fb_clean = collapse_ws(fallback);

    let default_title = if !root_prog.is_empty() {
        root_prog
    } else if !fb_prog.is_empty() {
        fb_prog
    } else if !fg_prog.is_empty() {
        fg_prog.clone()
    } else {
        fb_clean
    };
    let initial_title = if !live_title.is_empty() {
        live_title
    } else if !fg_prog.is_empty() {
        fg_prog
    } else {
        default_title.clone()
    };
    (default_title, initial_title)
}

/// Resolve `(default_title, initial_title)` from a herdr-core terminal record.
pub fn term_window_titles(term: Option<&Value>, fallback: &str) -> (String, String) {
    term_window_titles_with_argv::<&str>(term, &[], fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn encodes_osc_1337_user_var() {
        let osc = encode_hub_osc(&BarAction::BarReady);
        assert!(osc.starts_with("\x1b]1337;SetUserVar=hc_act="));
        assert!(osc.ends_with('\x07'));
        let b64 = &osc["\x1b]1337;SetUserVar=hc_act=".len()..osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(decoded, json!({"action": "bar_ready"}));

        let hub_osc = encode_hub_osc(&HubOutgoing {
            id: Some(7),
            action: HubAction::Create {
                session: "vps:dev".into(),
                open: false,
            },
        });
        let b64 = &hub_osc["\x1b]1337;SetUserVar=hc_act=".len()..hub_osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(
            decoded,
            json!({"id": 7, "action": "create", "session": "vps:dev"})
        );

        let open_osc = encode_hub_osc(&HubOutgoing {
            id: None,
            action: HubAction::Create {
                session: "vps:dev".into(),
                open: true,
            },
        });
        let b64 = &open_osc["\x1b]1337;SetUserVar=hc_act=".len()..open_osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(
            decoded,
            json!({"action": "create", "session": "vps:dev", "open": true})
        );
    }

    #[test]
    fn decodes_bar_snapshot_and_toast_messages() {
        let bar_json = r#"{"herdr":"bar","session":"vps:dev","tabs":[{"tab_id":3,"title":"nvim","active":true,"status":"working","progress":42,"layout":"splits","group_ids":[1,2,3],"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":3}}}],"errors":1,"blocked":2,"working":3,"done":4,"hub_open":true}"#;
        let msg: BossMessage = serde_json::from_str(bar_json).unwrap();
        match msg {
            BossMessage::Bar(bar) => {
                assert_eq!(bar.session, "vps:dev");
                assert_eq!(bar.tabs.len(), 1);
                assert_eq!(bar.tabs[0].tab_id, 3);
                assert_eq!(bar.tabs[0].split_kind(), "3l");
                assert_eq!(bar.tabs[0].progress, Some(42));
                assert!(bar.hub_open);
            }
            _ => panic!("expected Bar"),
        }

        let snap_json = r#"{"herdr":"snapshot","entries":[],"session_panes":{},"session_tabs":{"s":[{"panes":["t1","t2"],"active_hc_id":"t1","splits":{"h":true,"bias":0.5,"one":"t1","two":"t2"}}]},"machines":[["vps","connected"]],"error":"","shown":true,"view":"sessions","current_session":"s"}"#;
        let msg: BossMessage = serde_json::from_str(snap_json).unwrap();
        match msg {
            BossMessage::Snapshot(s) => {
                assert!(s.shown);
                assert_eq!(s.view.as_deref(), Some("sessions"));
                assert_eq!(normalize_hub_view("sessions"), HUB_VIEW_SESSIONS);
                assert_eq!(normalize_hub_view("search"), HUB_VIEW_SEARCH);
                assert_eq!(normalize_hub_view("activity"), HUB_VIEW_ACTIVITY);
                assert_eq!(normalize_hub_view("inbox"), HUB_VIEW_SESSIONS);
                assert_eq!(normalize_hub_view("unknown"), HUB_VIEW_SESSIONS);
                assert_eq!(s.snapshot.current_session, "s");
                assert_eq!(s.snapshot.session_tabs["s"][0].panes, vec!["t1", "t2"]);
                assert!(matches!(
                    s.snapshot.session_tabs["s"][0].splits,
                    Some(SplitNode::Branch { h: true, .. })
                ));
            }
            _ => panic!("expected Snapshot"),
        }

        let toast_json = r#"{"herdr":"toast","addr":"vps/t1","state":"blocked","kind":"permission","app":"claude","session":"vps:dev","title":"Need approval","msg":"Run cargo test?","extra_count":2,"duration_ms":6000}"#;
        let msg: BossMessage = serde_json::from_str(toast_json).unwrap();
        match msg {
            BossMessage::Toast(t) => {
                assert_eq!(t.addr, "vps/t1");
                assert_eq!(t.state, "blocked");
                assert_eq!(t.kind, "permission");
                assert_eq!(t.app, "claude");
                assert_eq!(t.session, "vps:dev");
                assert_eq!(t.title, "Need approval");
                assert_eq!(t.msg, "Run cargo test?");
                assert_eq!(t.extra_count, 2);
                assert_eq!(t.duration_ms, 6000);
            }
            _ => panic!("expected Toast"),
        }

        // Null fields deserialize cleanly to defaults.
        let null_toast = r#"{"herdr":"toast","addr":null,"state":"done","kind":null,"app":null,"session":null,"title":null,"msg":null,"extra_count":null,"duration_ms":null}"#;
        let msg: BossMessage = serde_json::from_str(null_toast).unwrap();
        match msg {
            BossMessage::Toast(t) => {
                assert_eq!(t.state, "done");
                assert_eq!(t.addr, "");
                assert_eq!(t.extra_count, 0);
                assert_eq!(t.duration_ms, 0);
            }
            _ => panic!("expected Toast"),
        }

        let transfer_json = r#"{"herdr":"transfer","req_id":17,"phase":"uploading","label":"dataset.tar.gz","route":"ssh","dest":"/srv/app","bytes_sent":1024,"bytes_total":2048,"speed_bps":512,"files_done":0,"files_total":1,"message":null}"#;
        let msg: BossMessage = serde_json::from_str(transfer_json).unwrap();
        match msg {
            BossMessage::Transfer(t) => {
                assert_eq!(t.req_id, 17);
                assert_eq!(t.phase, "uploading");
                assert_eq!(t.label, "dataset.tar.gz");
                assert_eq!(t.route, "ssh");
                assert_eq!(t.dest, "/srv/app");
                assert_eq!(t.bytes_sent, 1024);
                assert_eq!(t.bytes_total, 2048);
                assert_eq!(t.speed_bps, 512);
                assert_eq!(t.files_total, 1);
                assert_eq!(t.message, "");
            }
            _ => panic!("expected Transfer"),
        }

        let osc = encode_hub_osc(&TransferAction::CancelTransfer { req_id: 17 });
        let b64 = &osc["\x1b]1337;SetUserVar=hc_act=".len()..osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(decoded, json!({"action": "cancel_transfer", "req_id": 17}));

        let rf_json = r#"{"herdr":"remote_file","req_id":21,"machine":"vps","remote_path":"/srv/app/logs","name":"logs","kind":"dir","size":4096,"route":"ssh","can_download":true,"default_save_dir":"/home/u/Downloads","error":null}"#;
        let msg: BossMessage = serde_json::from_str(rf_json).unwrap();
        match msg {
            BossMessage::RemoteFile(rf) => {
                assert_eq!(rf.req_id, 21);
                assert_eq!(rf.machine, "vps");
                assert_eq!(rf.kind, "dir");
                assert_eq!(rf.size, 4096);
                assert!(rf.can_download);
                assert_eq!(rf.error, "");
            }
            _ => panic!("expected RemoteFile"),
        }
        let rf_osc = encode_hub_osc(&RemoteFileAction::Save {
            req_id: 21,
            dest: "/home/u/Downloads/logs".into(),
        });
        let b64 = &rf_osc["\x1b]1337;SetUserVar=hc_act=".len()..rf_osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(
            decoded,
            json!({"action": "remote_file_save", "req_id": 21, "dest": "/home/u/Downloads/logs"})
        );
    }

    #[test]
    fn bar_tab_split_kind_classifies_all_topologies_and_fallbacks() {
        let parse = |raw: &str| -> BarTab { serde_json::from_str(raw).unwrap() };

        // Single pane & empty -> "".
        assert_eq!(parse(r#"{"group_ids":[1]}"#).split_kind(), "");
        assert_eq!(parse(r#"{"group_ids":[]}"#).split_kind(), "");

        // 2h / 2v + focus tracking.
        assert_eq!(
            parse(r#"{"group_ids":[1,2],"active_group_id":2,"splits":{"h":true,"one":1,"two":2}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::H2,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2],"active_group_id":1,"splits":{"h":false,"one":1,"two":2}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::V2,
                focus: Some(0)
            })
        );

        // All 6 3-pane topologies: 3l / 3r / 3t / 3b / 3h / 3v.
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":3,"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":3}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::L3,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":3,"splits":{"h":true,"one":{"h":false,"one":1,"two":2},"two":3}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::R3,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":2,"splits":{"h":false,"one":1,"two":{"h":true,"one":2,"two":3}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::T3,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":1,"splits":{"h":false,"one":{"h":true,"one":1,"two":2},"two":3}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::B3,
                focus: Some(0)
            })
        );
        // 3 columns (both right-leaning and left-leaning trees) and 3 rows.
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":2,"splits":{"h":true,"one":1,"two":{"h":true,"one":2,"two":3}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::H3,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":3,"splits":{"h":true,"one":{"h":true,"one":1,"two":2},"two":3}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::H3,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3],"active_group_id":2,"splits":{"h":false,"one":1,"two":{"h":false,"one":2,"two":3}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::V3,
                focus: Some(1)
            })
        );

        // 4g (2x2 grid): both H-then-V and V-then-H map leaves to spatial [TL, TR, BL, BR].
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":2,"splits":{"h":true,"one":{"h":false,"one":1,"two":2},"two":{"h":false,"one":3,"two":4}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::G4,
                focus: Some(2) // leaf 2 is bottom-left!
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":3,"splits":{"h":true,"one":{"h":false,"one":1,"two":2},"two":{"h":false,"one":3,"two":4}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::G4,
                focus: Some(1) // leaf 3 is top-right!
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":2,"splits":{"h":false,"one":{"h":true,"one":1,"two":2},"two":{"h":true,"one":3,"two":4}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::G4,
                focus: Some(1) // leaf 2 is top-right!
            })
        );

        // Regular 4-pane master+3 (4l / 4r / 4t / 4b) and 4-strip (4h / 4v).
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":3,"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":{"h":false,"one":3,"two":4}}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::L4,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":4,"splits":{"h":true,"one":{"h":false,"one":{"h":false,"one":1,"two":2},"two":3},"two":4}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::R4,
                focus: Some(3)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":2,"splits":{"h":false,"one":1,"two":{"h":true,"one":2,"two":{"h":true,"one":3,"two":4}}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::T4,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":4,"splits":{"h":false,"one":{"h":true,"one":1,"two":{"h":true,"one":2,"two":3}},"two":4}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::B4,
                focus: Some(3)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":3,"splits":{"h":true,"one":{"h":true,"one":1,"two":2},"two":{"h":true,"one":3,"two":4}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::H4,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":4,"splits":{"h":false,"one":1,"two":{"h":false,"one":2,"two":{"h":false,"one":3,"two":4}}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::V4,
                focus: Some(3)
            })
        );

        // Asymmetric nested 4-pane trees and 5+ panes intentionally fall back to uniform Multi.
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":3,"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":{"h":true,"one":3,"two":4}}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::Multi,
                focus: None
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4],"active_group_id":3,"splits":{"h":true,"one":{"h":true,"one":1,"two":2},"two":{"h":false,"one":3,"two":4}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::Multi,
                focus: None
            })
        );
        assert_eq!(
            parse(r#"{"group_ids":[1,2,3,4,5],"active_group_id":2}"#).split_map(),
            Some(SplitMap {
                kind: SplitKind::Multi,
                focus: None
            })
        );

        // A group can disappear while Kitty updates the split tree.
        assert_eq!(
            parse(r#"{"group_ids":[1,2],"active_group_id":2,"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":99}}}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::H2,
                focus: Some(1)
            })
        );

        // Non-splits layout fallbacks & stack zoom detection (with focus slots).
        assert_eq!(
            parse(r#"{"layout":"vertical","group_ids":[1,2],"active_group_id":2}"#).split_map(),
            Some(SplitMap {
                kind: SplitKind::V2,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"layout":"horizontal","group_ids":[1,2,3],"active_group_id":2}"#).split_map(),
            Some(SplitMap {
                kind: SplitKind::H3,
                focus: Some(1)
            })
        );
        assert_eq!(
            parse(r#"{"layout":"fat","group_ids":[1,2,3,4],"active_group_id":4}"#).split_map(),
            Some(SplitMap {
                kind: SplitKind::T4,
                focus: Some(3)
            })
        );
        assert_eq!(
            parse(r#"{"layout":"tall","group_ids":[1,2,3,4],"active_group_id":3}"#).split_map(),
            Some(SplitMap {
                kind: SplitKind::L4,
                focus: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"layout":"grid","group_ids":[10,20,30,40],"active_group_id":20}"#)
                .split_map(),
            Some(SplitMap {
                kind: SplitKind::G4,
                focus: Some(2) // column-major index 1 is bottom-left!
            })
        );
        assert!(parse(r#"{"layout":"stack","group_ids":[1,2]}"#).is_zoomed());
    }

    #[test]
    fn title_heuristics_match_shell_c_wrapper_and_live_title() {
        let sh_cmd = json!({
            "argv": ["/bin/sh", "-c", "cargo   test --all-targets"],
            "title": ""
        });
        assert_eq!(
            term_window_titles(Some(&sh_cmd), "dev"),
            (
                "cargo test --all-targets".into(),
                "cargo test --all-targets".into()
            )
        );

        let wrapped = json!({
            "argv": ["/usr/bin/hc", "attach", "t1"],
            "foreground": {"argv": ["/usr/bin/nvim", "src/main.rs"]},
            "title": "main.rs - nvim"
        });
        assert_eq!(
            term_window_titles(Some(&wrapped), "dev"),
            ("nvim".into(), "main.rs - nvim".into())
        );

        let login_shell = json!({
            "argv": ["-zsh"],
            "foreground": {"argv": ["cargo", "build"]},
            "title": ""
        });
        assert_eq!(
            term_window_titles(Some(&login_shell), "dev"),
            ("zsh".into(), "cargo".into())
        );
    }

    #[test]
    fn status_snapshot_omits_empty_current_session() {
        let encoded = serde_json::to_value(StatusSnapshot::default()).unwrap();
        assert!(encoded.get("current_session").is_none());

        let with_session = serde_json::to_value(StatusSnapshot {
            current_session: "vps:dev".into(),
            ..StatusSnapshot::default()
        })
        .unwrap();
        assert_eq!(with_session["current_session"], "vps:dev");
    }
}
