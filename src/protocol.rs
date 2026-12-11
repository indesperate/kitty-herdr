use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub const USER_VAR_HC_ACTION: &str = "hc_act";
pub const HUB_VIEW_INBOX: &str = "inbox";
pub const HUB_VIEW_TREE: &str = "tree";

fn null_to_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub fn normalize_hub_view(raw: &str) -> &'static str {
    if raw == HUB_VIEW_TREE {
        HUB_VIEW_TREE
    } else {
        HUB_VIEW_INBOX
    }
}

/// Encode an outgoing JSON action as Kitty OSC 1337 `SetUserVar=hc_act=<b64>\x07`.
pub fn encode_hub_osc(payload: &Value) -> String {
    let raw = serde_json::to_vec(payload).unwrap_or_default();
    let encoded = B64.encode(raw);
    format!("\x1b]1337;SetUserVar={USER_VAR_HC_ACTION}={encoded}\x07")
}

/// Incoming DCS `@kitty-cmd{...}` messages pushed from Kitty Boss.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "herdr", rename_all = "snake_case")]
pub enum BossMessage {
    Bar(BarState),
    Snapshot(Box<SnapshotMessage>),
    Reply(ReplyMessage),
    Peek(PeekMessage),
    Hidden,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct BarTab {
    #[serde(default, deserialize_with = "null_to_default")]
    pub tab_id: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub app: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
    #[serde(default)]
    pub progress: Option<u8>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub active: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status_text: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub zoomed: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub needs_attention: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct BarState {
    #[serde(default, deserialize_with = "null_to_default")]
    pub session: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub tabs: Vec<BarTab>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub errors: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub blocked: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub working: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub done: usize,
    #[serde(default, deserialize_with = "null_to_default")]
    pub hub_open: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status_notice: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SnapshotMessage {
    #[serde(default, deserialize_with = "null_to_default")]
    pub entries: Vec<StatusEntry>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub session_panes: HashMap<String, Vec<StatusEntry>>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub session_tabs: HashMap<String, Vec<TabInfo>>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub machines: Vec<(String, String)>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub error: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub shown: bool,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub current_session: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReplyMessage {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PeekMessage {
    #[serde(default, deserialize_with = "null_to_default")]
    pub hc_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub op: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub data_b64: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub cols: u16,
    #[serde(default, deserialize_with = "null_to_default")]
    pub rows: u16,
    #[serde(default, deserialize_with = "null_to_default")]
    pub interactive: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub reason: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub finished: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct StatusEntry {
    #[serde(default, deserialize_with = "null_to_default")]
    pub key: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub section: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub progress: Option<i64>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub app: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub record_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub msg: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub session: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub tab_title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
    #[serde(default)]
    pub window_id: Option<i64>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub hc_id: String,
    #[serde(default)]
    pub exit_code: Option<i64>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status_counts: Vec<(String, usize)>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status_since_ms: u64,
    #[serde(default, deserialize_with = "null_to_default")]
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
pub struct TabInfo {
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub panes: Vec<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub active_hc_id: String,
    #[serde(default)]
    pub splits: Option<SplitNode>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StatusSnapshot {
    pub entries: Vec<StatusEntry>,
    pub session_panes: HashMap<String, Vec<StatusEntry>>,
    pub session_tabs: HashMap<String, Vec<TabInfo>>,
    pub machines: Vec<(String, String)>,
    pub error: String,
    pub current_session: String,
}

impl From<SnapshotMessage> for StatusSnapshot {
    fn from(msg: SnapshotMessage) -> Self {
        let machines = msg
            .machines
            .into_iter()
            .filter(|(name, _)| !name.is_empty())
            .collect();
        Self {
            entries: msg.entries,
            session_panes: msg.session_panes,
            session_tabs: msg.session_tabs,
            machines,
            error: msg.error,
            current_session: msg.current_session,
        }
    }
}

/// Split `"machine:name"` into `(Some("machine"), "name")` or `(None, "name")`.
pub fn split_session_display(session: &str) -> (Option<&str>, &str) {
    if let Some((machine, name)) = session.split_once(':') {
        let m = if machine.is_empty() {
            None
        } else {
            Some(machine)
        };
        (m, name)
    } else {
        (None, session)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_osc_1337_user_var() {
        let payload = json!({"action": "bar_ready"});
        let osc = encode_hub_osc(&payload);
        assert!(osc.starts_with("\x1b]1337;SetUserVar=hc_act="));
        assert!(osc.ends_with('\x07'));
        let b64 = &osc["\x1b]1337;SetUserVar=hc_act=".len()..osc.len() - 1];
        let decoded: Value = serde_json::from_slice(&B64.decode(b64).unwrap()).unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn decodes_bar_and_snapshot_messages() {
        let bar_json = r#"{"herdr":"bar","session":"vps:dev","tabs":[{"tab_id":3,"title":"nvim","active":true,"status":"working","status_text":"42%"},{"tab_id":4,"title":"zsh","app":"claude","cwd":"/home/u/proj","progress":75,"active":false}],"errors":1,"blocked":2,"working":3,"done":4,"hub_open":true}"#;
        let msg: BossMessage = serde_json::from_str(bar_json).unwrap();
        match msg {
            BossMessage::Bar(bar) => {
                assert_eq!(bar.session, "vps:dev");
                assert_eq!(bar.tabs.len(), 2);
                assert_eq!(bar.tabs[0].tab_id, 3);
                assert_eq!(bar.tabs[0].progress, None);
                assert_eq!(bar.tabs[1].app, "claude");
                assert_eq!(bar.tabs[1].cwd, "/home/u/proj");
                assert_eq!(bar.tabs[1].progress, Some(75));
                assert!(bar.hub_open);
            }
            _ => panic!("expected Bar"),
        }

        let snap_json = r#"{"herdr":"snapshot","entries":[],"session_panes":{},"session_tabs":{"s":[{"title":"t","panes":["t1","t2"],"active_hc_id":"t1","splits":{"h":true,"bias":0.5,"one":"t1","two":"t2"}}]},"machines":[["vps","connected"]],"error":"","shown":true,"view":"tree","current_session":"s"}"#;
        let msg: BossMessage = serde_json::from_str(snap_json).unwrap();
        match msg {
            BossMessage::Snapshot(s) => {
                assert!(s.shown);
                assert_eq!(s.view.as_deref(), Some("tree"));
                assert_eq!(s.session_tabs["s"][0].panes, vec!["t1", "t2"]);
                assert!(matches!(
                    s.session_tabs["s"][0].splits,
                    Some(SplitNode::Branch { h: true, .. })
                ));
            }
            _ => panic!("expected Snapshot"),
        }

        let peek_json = r#"{"herdr":"peek","hc_id":"vps/t1","op":"reset","cols":120,"rows":36,"interactive":true}"#;
        let msg: BossMessage = serde_json::from_str(peek_json).unwrap();
        match msg {
            BossMessage::Peek(p) => {
                assert_eq!(p.hc_id, "vps/t1");
                assert_eq!(p.op, "reset");
                assert_eq!((p.cols, p.rows), (120, 36));
                assert!(p.interactive);
            }
            _ => panic!("expected Peek"),
        }
    }
}
