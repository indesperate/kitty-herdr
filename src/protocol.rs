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

pub const USER_VAR_HC_ACTION: &str = "hc_act";
pub const HUB_VIEW_INBOX: &str = "inbox";
pub const HUB_VIEW_SESSIONS: &str = "sessions";

pub fn normalize_hub_view(raw: &str) -> &'static str {
    if matches!(raw, HUB_VIEW_SESSIONS | "tree") {
        HUB_VIEW_SESSIONS
    } else {
        HUB_VIEW_INBOX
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
    CycleTab { delta: i32 },
    MoveTab { tab_id: i64, to_index: usize },
}

/// Outgoing Toast actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ToastAction {
    ToastReady,
    JumpAttention { addr: String },
    DismissToast,
}

/// Outgoing Hub actions sent to Kitty Boss via OSC 1337.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum HubAction {
    Ready,
    Back,
    SetView {
        view: &'static str,
    },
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
        #[serde(default = "default_true", alias = "horizontal")]
        h: bool,
        #[serde(default)]
        one: Option<Box<BarSplitNode>>,
        #[serde(default)]
        two: Option<Box<BarSplitNode>>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BarWindowGroup {
    pub id: i64,
    pub window_ids: Vec<i64>,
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
    pub status_text: String,
    pub zoomed: bool,
    pub needs_attention: bool,
    pub layout: String,
    pub window_ids: Vec<i64>,
    pub splits: Option<BarSplitNode>,
    pub window_groups: Vec<BarWindowGroup>,
}

impl BarTab {
    pub fn is_zoomed(&self) -> bool {
        self.zoomed || self.layout == "stack"
    }

    /// Classify this tab's non-float split topology (`""` for single pane, or
    /// `"2h" | "2v" | "3l" | "3r" | "3t" | "3b" | "4g" | "multi"`).
    pub fn split_kind(&self) -> &'static str {
        let count = self.window_ids.len();
        if count == 1 || (count == 0 && self.splits.is_none()) {
            return "";
        }
        if let Some(ref tree) = self.splits {
            let pruned = if self.window_ids.is_empty() {
                prune_bar_split_tree(tree, None)
            } else {
                let mut valid: std::collections::HashSet<i64> =
                    self.window_ids.iter().copied().collect();
                for grp in &self.window_groups {
                    if grp.window_ids.iter().any(|w| valid.contains(w)) {
                        valid.insert(grp.id);
                    }
                }
                prune_bar_split_tree(tree, Some(&valid))
            };
            if let Some(ref norm) = pruned
                && bar_split_leaves(norm) >= 2
            {
                return classify_bar_split_tree(norm);
            }
        }
        if count <= 1 {
            return "";
        }
        match self.layout.as_str() {
            "horizontal" => {
                if count == 2 {
                    "2h"
                } else {
                    "multi"
                }
            }
            "vertical" => {
                if count == 2 {
                    "2v"
                } else {
                    "multi"
                }
            }
            "fat" => match count {
                2 => "2v",
                3 => "3t",
                _ => "multi",
            },
            "tall" => match count {
                2 => "2h",
                3 => "3l",
                _ => "multi",
            },
            _ => match count {
                2 => "2h",
                3 => "3l",
                4 => "4g",
                _ => "multi",
            },
        }
    }
}

enum NormSplit {
    Leaf,
    Branch {
        h: bool,
        one: Box<NormSplit>,
        two: Box<NormSplit>,
    },
}

fn prune_bar_split_tree(
    node: &BarSplitNode,
    valid: Option<&std::collections::HashSet<i64>>,
) -> Option<NormSplit> {
    match node {
        BarSplitNode::Leaf(id) => match valid {
            Some(set) if !set.contains(id) => None,
            _ => Some(NormSplit::Leaf),
        },
        BarSplitNode::Branch { h, one, two } => {
            let p1 = one.as_deref().and_then(|n| prune_bar_split_tree(n, valid));
            let p2 = two.as_deref().and_then(|n| prune_bar_split_tree(n, valid));
            match (p1, p2) {
                (None, other) | (other, None) => other,
                (Some(a), Some(b)) => Some(NormSplit::Branch {
                    h: *h,
                    one: Box::new(a),
                    two: Box::new(b),
                }),
            }
        }
    }
}

fn bar_split_leaves(node: &NormSplit) -> usize {
    match node {
        NormSplit::Leaf => 1,
        NormSplit::Branch { one, two, .. } => bar_split_leaves(one) + bar_split_leaves(two),
    }
}

fn classify_bar_split_tree(node: &NormSplit) -> &'static str {
    let count = bar_split_leaves(node);
    let NormSplit::Branch { h, one, two } = node else {
        return "";
    };
    match count {
        0 | 1 => "",
        2 => {
            if *h {
                "2h"
            } else {
                "2v"
            }
        }
        3 => {
            let c1 = bar_split_leaves(one);
            if *h {
                if c1 == 1 && matches!(two.as_ref(), NormSplit::Branch { h: false, .. }) {
                    "3l"
                } else if c1 == 2 && matches!(one.as_ref(), NormSplit::Branch { h: false, .. }) {
                    "3r"
                } else {
                    "multi"
                }
            } else if c1 == 1 && matches!(two.as_ref(), NormSplit::Branch { h: true, .. }) {
                "3t"
            } else if c1 == 2 && matches!(one.as_ref(), NormSplit::Branch { h: true, .. }) {
                "3b"
            } else {
                "multi"
            }
        }
        4 if bar_split_leaves(one) == 2
            && bar_split_leaves(two) == 2
            && matches!(one.as_ref(), NormSplit::Branch { h: h1, .. } if h1 != h)
            && matches!(two.as_ref(), NormSplit::Branch { h: h2, .. } if h2 != h) =>
        {
            "4g"
        }
        _ => "multi",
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
    pub status_notice: String,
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
}

impl StatusEntry {
    pub fn is_open(&self) -> bool {
        self.window_id.is_some()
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
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Filter `entries` down to the deduplicated primary OSC 7501 inbox entries.
pub fn primary_inbox_entries(entries: &[StatusEntry]) -> Vec<&StatusEntry> {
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

pub const SHELL_BIN_NAMES: [&str; 8] = ["sh", "bash", "zsh", "fish", "nu", "nushell", "dash", "ash"];
pub const WRAPPER_BIN_NAMES: [&str; 4] = ["hc", "herdr-core", "herdr-hc-wrap", "kitty-herdr"];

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

pub fn argv_program_title<S: AsRef<str>>(argv: &[S]) -> Option<String> {
    let parts: Vec<&str> = argv
        .iter()
        .map(|s| s.as_ref().trim())
        .filter(|s| !s.is_empty())
        .collect();
    let first = *parts.first()?;
    let prog = std::path::Path::new(first)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first)
        .trim_start_matches('-');
    if prog.is_empty() {
        return None;
    }
    if SHELL_BIN_NAMES.contains(&prog) && parts.len() >= 3 && matches!(parts[1], "-c" | "-lc") {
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
            },
        });
        let b64 = &hub_osc["\x1b]1337;SetUserVar=hc_act=".len()..hub_osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(
            decoded,
            json!({"id": 7, "action": "create", "session": "vps:dev"})
        );
    }

    #[test]
    fn decodes_bar_snapshot_and_toast_messages() {
        let bar_json = r#"{"herdr":"bar","session":"vps:dev","tabs":[{"tab_id":3,"title":"nvim","active":true,"status":"working","status_text":"42%","layout":"splits","window_ids":[1,2,3],"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":3}}}],"errors":1,"blocked":2,"working":3,"done":4,"hub_open":true}"#;
        let msg: BossMessage = serde_json::from_str(bar_json).unwrap();
        match msg {
            BossMessage::Bar(bar) => {
                assert_eq!(bar.session, "vps:dev");
                assert_eq!(bar.tabs.len(), 1);
                assert_eq!(bar.tabs[0].tab_id, 3);
                assert_eq!(bar.tabs[0].split_kind(), "3l");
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
                assert_eq!(normalize_hub_view("tree"), HUB_VIEW_SESSIONS);
                assert_eq!(normalize_hub_view("inbox"), HUB_VIEW_INBOX);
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
    }

    #[test]
    fn bar_tab_split_kind_classifies_all_topologies_and_fallbacks() {
        let parse = |raw: &str| -> BarTab { serde_json::from_str(raw).unwrap() };

        // Single pane & empty -> "".
        assert_eq!(parse(r#"{"window_ids":[1]}"#).split_kind(), "");
        assert_eq!(parse(r#"{"window_ids":[]}"#).split_kind(), "");

        // 2h / 2v (accepts both `h` and Kitty's native `horizontal` alias).
        assert_eq!(
            parse(r#"{"window_ids":[1,2],"splits":{"horizontal":true,"one":1,"two":2}}"#)
                .split_kind(),
            "2h"
        );
        assert_eq!(
            parse(r#"{"window_ids":[1,2],"splits":{"h":false,"one":1,"two":2}}"#).split_kind(),
            "2v"
        );

        // 3l / 3r / 3t / 3b.
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3],"splits":{"h":true,"one":1,"two":{"h":false,"one":2,"two":3}}}"#)
                .split_kind(),
            "3l"
        );
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3],"splits":{"h":true,"one":{"h":false,"one":1,"two":2},"two":3}}"#)
                .split_kind(),
            "3r"
        );
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3],"splits":{"h":false,"one":1,"two":{"h":true,"one":2,"two":3}}}"#)
                .split_kind(),
            "3t"
        );
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3],"splits":{"h":false,"one":{"h":true,"one":1,"two":2},"two":3}}"#)
                .split_kind(),
            "3b"
        );

        // 4g (2x2 grid) and multi (5 panes or 3 columns).
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3,4],"splits":{"h":true,"one":{"h":false,"one":1,"two":2},"two":{"h":false,"one":3,"two":4}}}"#)
                .split_kind(),
            "4g"
        );
        assert_eq!(
            parse(r#"{"window_ids":[1,2,3],"splits":{"h":true,"one":1,"two":{"h":true,"one":2,"two":3}}}"#)
                .split_kind(),
            "multi"
        );
        assert_eq!(parse(r#"{"window_ids":[1,2,3,4,5]}"#).split_kind(), "multi");

        // Prunes float window IDs absent from window_ids and resolves window_groups IDs.
        assert_eq!(
            parse(r#"{"window_ids":[1,2],"splits":{"h":true,"one":1,"two":{"h":false,"one":10,"two":99}},"window_groups":[{"id":10,"window_ids":[2]}]}"#)
                .split_kind(),
            "2h"
        );

        // Non-splits layout fallbacks & stack zoom detection.
        assert_eq!(parse(r#"{"layout":"vertical","window_ids":[1,2]}"#).split_kind(), "2v");
        assert_eq!(parse(r#"{"layout":"fat","window_ids":[1,2,3]}"#).split_kind(), "3t");
        assert_eq!(parse(r#"{"layout":"tall","window_ids":[1,2,3]}"#).split_kind(), "3l");
        assert!(parse(r#"{"layout":"stack","window_ids":[1,2]}"#).is_zoomed());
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
