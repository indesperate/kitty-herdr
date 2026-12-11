use crate::protocol::addr_machine;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const SESSIONS_DOC: &str = "kitty-sessions";
pub const LABEL_KITTY_SESSION: &str = "kitty_session";
pub const CAS_RETRIES: usize = 4;
pub const DETACHED_SNAPS_TTL: Duration = Duration::from_secs(10);

pub fn display_session(machine: Option<&str>, name: &str) -> String {
    match machine {
        Some(m) if !m.is_empty() => format!("{m}:{name}"),
        _ => name.to_owned(),
    }
}

pub fn validate_session_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.contains(':') || name.contains('\n') || name.contains('\r') {
        return Err(format!(
            "Invalid session name {raw:?}: cannot be empty or contain ':'."
        ));
    }
    Ok(name.to_owned())
}

pub fn strip_machine_prefix(address: &str, machine: Option<&str>) -> String {
    if let Some(m) = machine
        && !m.is_empty()
        && let Some(rest) = address.strip_prefix(m)
        && let Some(tail) = rest.strip_prefix('/')
    {
        return tail.to_owned();
    }
    address.to_owned()
}

pub fn qualify_address(address: &str, machine: Option<&str>) -> String {
    if let Some(m) = machine
        && !address.is_empty()
        && !m.is_empty()
        && !address.contains('/')
    {
        return format!("{m}/{address}");
    }
    address.to_owned()
}

pub fn term_cwd(term: &Value) -> String {
    if let Some(s) = term
        .get("foreground")
        .and_then(|fg| fg.get("cwd"))
        .and_then(Value::as_str)
        && !s.is_empty()
    {
        return s.to_owned();
    }
    term.get("cwd")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

pub fn term_label_session(term: &Value) -> Option<&str> {
    term.get("labels")
        .and_then(|l| l.get(LABEL_KITTY_SESSION))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub fn term_root_state(term: &Value) -> &str {
    term.get("status")
        .and_then(|s| s.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

pub fn term_is_task(term: &Value) -> bool {
    !term.get("rm").and_then(Value::as_bool).unwrap_or(true)
}

pub fn term_is_restorable(term: &Value) -> bool {
    term.get("state").and_then(Value::as_str) == Some("live") || term_is_task(term)
}

pub fn term_is_live_with_pid(term: &Value) -> bool {
    term.get("state").and_then(Value::as_str) == Some("live")
        && term.get("pid").is_some_and(|p| !p.is_null())
}

pub fn listing_terms_by_addr(listing: Option<&Value>) -> HashMap<String, &Value> {
    let mut out = HashMap::new();
    let Some(terms) = listing
        .and_then(|v| v.get("terminals"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    for term in terms {
        if let Some(addr) = term
            .get("address")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty())
        {
            out.insert(addr.to_owned(), term);
        }
    }
    out
}

pub fn listing_machine_states(listing: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(machines) = listing
        .and_then(|v| v.get("machines"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    for m in machines {
        if let Some(name) = m
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
        {
            let state = m
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            out.insert(name.to_owned(), state);
        }
    }
    out
}

pub fn term_session_name(addr: &str, terms_by_addr: &HashMap<String, &Value>) -> Option<String> {
    let mut cur = addr.to_owned();
    let mut visited = HashSet::new();
    while !cur.is_empty() && visited.insert(cur.clone()) {
        let Some(info) = terms_by_addr.get(&cur) else {
            break;
        };
        if let Some(name) = term_label_session(info) {
            return Some(name.to_owned());
        }
        let Some(raw_parent) = info
            .get("parent")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
        else {
            break;
        };
        cur = qualify_address(raw_parent, addr_machine(&cur));
    }
    None
}

pub fn session_addresses(
    machine: Option<&str>,
    name: &str,
    terms_by_addr: &HashMap<String, &Value>,
) -> Vec<String> {
    let mut out: Vec<String> = terms_by_addr
        .keys()
        .filter(|addr| {
            addr_machine(addr) == machine
                && term_session_name(addr, terms_by_addr).as_deref() == Some(name)
        })
        .cloned()
        .collect();
    out.sort();
    out
}

pub fn rewrite_snapshot_addresses(snapshot: &Value, machine: Option<&str>, qualify: bool) -> Value {
    let Some(m) = machine.filter(|m| !m.is_empty()) else {
        return snapshot.clone();
    };
    let mut cloned = snapshot.clone();
    if let Some(tabs) = cloned.get_mut("tabs").and_then(Value::as_array_mut) {
        for tab in tabs {
            if let Some(active) = tab
                .get("active_hc_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if qualify {
                        qualify_address(s, Some(m))
                    } else {
                        strip_machine_prefix(s, Some(m))
                    }
                })
                && let Some(obj) = tab.as_object_mut()
            {
                obj.insert("active_hc_id".to_owned(), Value::String(active));
            }
            if let Some(wins) = tab.get_mut("windows").and_then(Value::as_array_mut) {
                for w in wins {
                    if let Some(hc) = w.get("hc_id").and_then(Value::as_str).map(|s| {
                        if qualify {
                            qualify_address(s, Some(m))
                        } else {
                            strip_machine_prefix(s, Some(m))
                        }
                    }) && let Some(obj) = w.as_object_mut()
                    {
                        obj.insert("hc_id".to_owned(), Value::String(hc));
                    }
                }
            }
        }
    }
    cloned
}

pub fn snapshot_layout_payload(snapshot: &Value) -> Value {
    json!({
        "active_tab_index": snapshot.get("active_tab_index").cloned().unwrap_or(Value::Null),
        "tabs": snapshot.get("tabs").cloned().unwrap_or(Value::Null),
    })
}

pub fn parse_sessions_doc(doc_reply: &Value) -> (Map<String, Value>, i64) {
    let sessions = doc_reply
        .get("value")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let version = doc_reply
        .get("version")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    (sessions, version)
}

pub fn qualify_all_snapshots(
    sessions: &Map<String, Value>,
    machine: Option<&str>,
) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for (name, snap) in sessions {
        if snap.as_object().is_some_and(|o| o.contains_key("tabs")) {
            out.insert(
                name.clone(),
                rewrite_snapshot_addresses(snap, machine, true),
            );
        }
    }
    out
}

#[derive(Default)]
pub struct DetachedSnapsCache {
    entries: HashMap<Option<String>, (Instant, HashMap<String, Value>)>,
}

impl DetachedSnapsCache {
    pub fn get(&self, machine: Option<&str>, now: Instant) -> Option<&HashMap<String, Value>> {
        let key = machine.map(str::to_owned);
        let (ts, snaps) = self.entries.get(&key)?;
        if machine.is_none() || now.duration_since(*ts) < DETACHED_SNAPS_TTL {
            Some(snaps)
        } else {
            None
        }
    }

    pub fn get_stale(&self, machine: Option<&str>) -> Option<&HashMap<String, Value>> {
        let key = machine.map(str::to_owned);
        self.entries.get(&key).map(|(_, snaps)| snaps)
    }

    pub fn put(&mut self, machine: Option<&str>, snaps: HashMap<String, Value>, now: Instant) {
        self.entries
            .insert(machine.map(str::to_owned), (now, snaps));
    }

    pub fn invalidate(&mut self, machine: Option<&str>) {
        self.entries.remove(&machine.map(str::to_owned));
    }

    pub fn invalidate_all(&mut self) {
        self.entries.clear();
    }
}
