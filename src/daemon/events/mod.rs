use crate::daemon::store::{
    LABEL_HERDR_SEEN, parse_seen_label, qualify_address, term_cwd, term_effective_state,
    term_effective_status, term_is_live_with_pid, term_is_lost, term_label_session,
};
pub use crate::protocol::now_epoch_ms;
use crate::protocol::{addr_machine, collapse_ws, is_attention_state};
use crate::session::{LABEL_KITTY_SESSION, display_session};
use serde::Serialize;
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const RECENT_RESTART_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusSig {
    state: String,
    kind: String,
    app: String,
    title: String,
    msg: String,
}

fn effective_status_sig(term: &Value) -> Option<StatusSig> {
    let (state, obj) = term_effective_status(term)?;
    let field = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    Some(StatusSig {
        state: state.to_owned(),
        kind: field("kind"),
        app: field("app"),
        title: field("title"),
        msg: field("msg"),
    })
}

fn upsert_term_label(obj: &mut serde_json::Map<String, Value>, key: &str, value: String) {
    let labels = obj.entry("labels".to_owned()).or_insert_with(|| json!({}));
    if !labels.is_object() {
        *labels = json!({});
    }
    if let Some(lobj) = labels.as_object_mut() {
        lobj.insert(key.to_owned(), Value::String(value));
    }
}

fn copy_exit_metadata(dst: &mut serde_json::Map<String, Value>, data: &Value) {
    for field in ["reason", "exit_code", "signal", "finished_ms"] {
        match data.get(field) {
            Some(v) if !v.is_null() => {
                dst.insert(field.to_owned(), v.clone());
            }
            _ => {
                dst.remove(field);
            }
        }
    }
}

/// Returns `true` when `prev` already had at least one keyed attention record in
/// `records` and `data` introduces another keyed record ID entering an attention
/// state (e.g. a second OpenCode session blocking while the first is already blocked).
/// Requiring `prev` to already hold >= 1 keyed attention record avoids double-firing
/// on OpenCode's single-session root-then-child OSC 7501 emission pair.
fn has_additional_attention_record(prev: &Value, data: &Value) -> bool {
    let Some(prev_recs) = prev.get("records").and_then(Value::as_object) else {
        return false;
    };
    let prev_had_attn = prev_recs.values().any(|rec| {
        rec.get("state")
            .and_then(Value::as_str)
            .is_some_and(is_attention_state)
    });
    if !prev_had_attn {
        return false;
    }
    let Some(new_recs) = data.get("records").and_then(Value::as_object) else {
        return false;
    };
    new_recs.iter().any(|(rid, rec)| {
        let Some(new_st) = rec.get("state").and_then(Value::as_str) else {
            return false;
        };
        if !is_attention_state(new_st) {
            return false;
        }
        let prev_st = prev_recs
            .get(rid)
            .and_then(|r| r.get("state"))
            .and_then(Value::as_str);
        prev_st != Some(new_st)
    })
}

/// OSC 7501 states that persist past process exit / shell prompt until seen by the user
/// (matching Kitty's `kitty/program_status.py:UNSEEN_STATES`).
fn is_unseen_outcome_state(state: &str) -> bool {
    matches!(state, "done" | "error")
}

/// Filter a terminal JSON object's `status` and `records` down to sticky OSC 7501
/// outcome states (`done` | `error`), dropping transient states (`working`, `blocked`,
/// `idle`). Returns `true` if at least one `done` or `error` record remains.
fn retain_outcome_records(term: &mut serde_json::Map<String, Value>) -> bool {
    let keep_root = term
        .get("status")
        .and_then(Value::as_object)
        .and_then(|o| o.get("state"))
        .and_then(Value::as_str)
        .is_some_and(is_unseen_outcome_state);
    if !keep_root {
        term.remove("status");
    }

    let mut keep_any_rec = false;
    if let Some(records) = term.get_mut("records").and_then(Value::as_object_mut) {
        records.retain(|_, v| {
            v.as_object()
                .and_then(|o| o.get("state"))
                .and_then(Value::as_str)
                .is_some_and(is_unseen_outcome_state)
        });
        keep_any_rec = !records.is_empty();
    }
    if !keep_any_rec {
        term.remove("records");
    }

    keep_root || keep_any_rec
}

fn attention_priority(state: &str) -> u8 {
    match state {
        "blocked" => 3,
        "error" => 2,
        "done" => 1,
        _ => 0,
    }
}

fn is_bar_status_event(etype: &str) -> bool {
    matches!(
        etype,
        "created"
            | "status"
            | "finished"
            | "removed"
            | "labels"
            | "foreground"
            | "lost"
            | "restarted"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename = "attention")]
pub struct AttentionEvent {
    pub addr: String,
    pub state: String,
    pub kind: String,
    pub app: String,
    pub session: String,
    pub title: String,
    pub msg: String,
    pub unseen_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttentionTarget {
    pub addr: String,
    pub session: String,
    pub state: String,
    pub unseen_count: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EventAction {
    Attention(AttentionEvent),
    Restarted(String),
    Resync,
    UiDirty {
        bar: bool,
    },
    DocChanged {
        name: String,
        machine: Option<String>,
        version: Option<i64>,
    },
    DocsMissed,
    RefreshMachines,
    AutoLabel {
        addr: String,
        session: String,
    },
}

#[derive(Default)]
pub struct EventTracker {
    terminals: HashMap<String, Value>,
    seq: u64,
    seeded: bool,
    hello_core_id: Option<String>,
    hello_core_name: Option<String>,
    machines: Vec<Value>,
    machines_loaded: bool,
    seen_watermarks: HashMap<String, u64>,
    status_since_ms: HashMap<String, u64>,
    last_wire_status_ms: HashMap<String, u64>,
    session_by_addr: HashMap<String, String>,
    last_attention: HashMap<String, (String, u64)>,
    retained_on_reset: HashSet<String>,
    lost_at: HashMap<String, Instant>,
    recently_restarted: HashMap<String, Instant>,
    pub pending_recovery: bool,
}

impl EventTracker {
    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    pub fn machines_loaded(&self) -> bool {
        self.machines_loaded
    }

    #[cfg(test)]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn terminal(&self, addr: &str) -> Option<&Value> {
        self.terminals.get(addr)
    }

    pub fn machine(&self, name: &str) -> Option<&Value> {
        self.machines
            .iter()
            .find(|m| m.get("name").and_then(Value::as_str) == Some(name))
    }

    pub fn seen_watermarks(&self) -> &HashMap<String, u64> {
        &self.seen_watermarks
    }

    pub fn status_since_map(&self) -> &HashMap<String, u64> {
        &self.status_since_ms
    }

    pub fn set_hello(&mut self, hello: &Value) {
        let core = hello.get("core").and_then(Value::as_object);
        self.hello_core_id = core
            .and_then(|c| c.get("id"))
            .or_else(|| hello.get("core_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.hello_core_name = core
            .and_then(|c| c.get("name"))
            .or_else(|| hello.get("core_name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }

    /// Replace the cached machine list. Returns `true` if the list changed.
    pub fn set_machines(&mut self, machines: Vec<Value>) -> bool {
        self.machines_loaded = true;
        if self.machines == machines {
            false
        } else {
            self.machines = machines;
            true
        }
    }

    pub fn session_for_addr(&self, addr: &str) -> Option<&str> {
        self.session_by_addr.get(addr).map(String::as_str)
    }

    pub fn terminal_cwd(&self, addr: &str) -> Option<String> {
        let term = self.terminals.get(addr)?;
        let cwd = term_cwd(term);
        if cwd.is_empty() { None } else { Some(cwd) }
    }

    fn resolved_session(&self, addr: &str) -> String {
        let mut cur = addr.to_owned();
        let mut visited = HashSet::new();
        while !cur.is_empty() && visited.insert(cur.clone()) {
            if let Some(sess_name) = self.session_by_addr.get(&cur)
                && !sess_name.is_empty()
            {
                return display_session(addr_machine(addr), sess_name);
            }
            let Some(term) = self.terminals.get(&cur) else {
                break;
            };
            if let Some(sess_name) = term_label_session(term) {
                return display_session(addr_machine(addr), sess_name);
            }
            let Some(raw_parent) = term
                .get("parent")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
            else {
                break;
            };
            let norm = self.normalize_parent(raw_parent);
            cur = qualify_address(&norm, addr_machine(&cur));
        }
        String::new()
    }

    fn active_attention_state<'a>(&'a self, addr: &str, term: &'a Value) -> Option<(&'a str, u64)> {
        if term.get("state").and_then(Value::as_str) != Some("live") {
            return None;
        }
        let state = term_effective_state(term);
        if !is_attention_state(state) {
            return None;
        }
        let since_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);
        Some((state, since_ms))
    }

    fn unseen_attention_state<'a>(&'a self, addr: &str, term: &'a Value) -> Option<(&'a str, u64)> {
        let (state, since_ms) = self.active_attention_state(addr, term)?;
        let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
        if since_ms > wm {
            Some((state, since_ms))
        } else {
            None
        }
    }

    pub fn unseen_attention_count(&self) -> usize {
        self.terminals
            .iter()
            .filter(|(addr, term)| self.unseen_attention_state(addr, term).is_some())
            .count()
    }

    pub fn pick_next_attention(&self, exclude_addr: Option<&str>) -> Option<AttentionTarget> {
        let exclude = exclude_addr.filter(|s| !s.is_empty());
        let mut total_unseen = 0usize;
        let mut best_unseen: Option<(&str, &str, u64)> = None;
        let mut best_active: Option<(&str, &str, u64)> = None;

        let rank_better = |cand: (&str, &str, u64), cur: Option<(&str, &str, u64)>| -> bool {
            match cur {
                None => true,
                Some((b_addr, b_state, b_since)) => {
                    (Reverse(attention_priority(cand.1)), Reverse(cand.2), cand.0)
                        < (
                            Reverse(attention_priority(b_state)),
                            Reverse(b_since),
                            b_addr,
                        )
                }
            }
        };

        for (addr, term) in &self.terminals {
            let Some((state, since_ms)) = self.active_attention_state(addr, term) else {
                continue;
            };
            let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
            let is_unseen = since_ms > wm;
            if is_unseen {
                total_unseen += 1;
            }
            if exclude == Some(addr.as_str()) {
                continue;
            }
            let cand = (addr.as_str(), state, since_ms);
            if is_unseen {
                if rank_better(cand, best_unseen) {
                    best_unseen = Some(cand);
                }
            } else if rank_better(cand, best_active) {
                best_active = Some(cand);
            }
        }

        let (addr, state, _) = best_unseen.or(best_active)?;
        Some(AttentionTarget {
            addr: addr.to_owned(),
            session: self.resolved_session(addr),
            state: state.to_owned(),
            unseen_count: total_unseen,
        })
    }

    pub fn is_lost_or_restarted(&mut self, addr: &str, now: Instant) -> bool {
        if self.lost_at.contains_key(addr) {
            return true;
        }
        if let Some(&ts) = self.recently_restarted.get(addr) {
            if now.duration_since(ts) <= RECENT_RESTART_TTL {
                return true;
            }
            self.recently_restarted.remove(addr);
        }
        false
    }

    /// Answer whether closing `addr` represents a stream loss from RAM without hitting RPCs.
    /// Returns `None` only when the local cache has not been seeded yet.
    pub fn is_stream_loss(
        &mut self,
        machine: Option<&str>,
        addr: &str,
        now: Instant,
    ) -> Option<bool> {
        if self.is_lost_or_restarted(addr, now) {
            return Some(true);
        }
        if !self.seeded {
            return None;
        }
        if let Some(m) = machine.filter(|s| !s.is_empty()) {
            if !self.machines_loaded {
                return None;
            }
            let connected = self
                .machine(m)
                .and_then(|v| v.get("state"))
                .and_then(Value::as_str)
                == Some("connected");
            if !connected {
                return Some(true);
            }
        }
        Some(self.terminals.get(addr).is_some_and(term_is_lost))
    }

    /// Normalize a terminal's `parent` address against the local core id/name and known machines:
    /// - `<prefix>/<id>` where `prefix` matches `hello_core_id` or `hello_core_name` -> `<id>`
    /// - `<prefix>/<id>` matching a machine by `name == prefix || id == prefix` -> `<machine_name>/<id>`
    /// - `<prefix>/<id>` matching a unique machine by `host == prefix` -> `<machine_name>/<id>`
    pub fn normalize_parent(&self, raw_parent: &str) -> String {
        let Some((prefix, id)) = raw_parent.split_once('/') else {
            return raw_parent.to_owned();
        };
        if prefix.is_empty() || id.is_empty() {
            return raw_parent.to_owned();
        }
        if self.hello_core_id.as_deref() == Some(prefix)
            || self.hello_core_name.as_deref() == Some(prefix)
        {
            return id.to_owned();
        }
        if let Some(mname) = self.machines.iter().find_map(|m| {
            let name = m
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            let id_match = m.get("id").and_then(Value::as_str) == Some(prefix);
            if name == prefix || id_match {
                Some(name)
            } else {
                None
            }
        }) {
            return format!("{mname}/{id}");
        }
        let mut host_match: Option<&str> = None;
        let mut count = 0usize;
        for m in &self.machines {
            if m.get("host").and_then(Value::as_str) == Some(prefix)
                && let Some(name) = m
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                count += 1;
                host_match = Some(name);
            }
        }
        if count == 1
            && let Some(mname) = host_match
        {
            return format!("{mname}/{id}");
        }
        raw_parent.to_owned()
    }

    /// Borrow live terminal records (cloning only rare child records whose `parent` needs
    /// normalization) and machine states directly from RAM without building a full JSON listing.
    pub fn snapshot_terms_and_machines(
        &self,
    ) -> (
        HashMap<String, std::borrow::Cow<'_, Value>>,
        HashMap<String, String>,
    ) {
        let mut terms = HashMap::with_capacity(self.terminals.len());
        for (addr, term) in &self.terminals {
            let needs_norm = term
                .get("parent")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .and_then(|raw| {
                    let norm = self.normalize_parent(raw);
                    (norm != raw).then_some(norm)
                });
            let entry = match needs_norm {
                Some(norm) => {
                    let mut cloned = term.clone();
                    if let Some(obj) = cloned.as_object_mut() {
                        obj.insert("parent".to_owned(), Value::String(norm));
                    }
                    std::borrow::Cow::Owned(cloned)
                }
                None => std::borrow::Cow::Borrowed(term),
            };
            terms.insert(addr.clone(), entry);
        }

        let mut machine_states = HashMap::with_capacity(self.machines.len());
        for m in &self.machines {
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
                machine_states.insert(name.to_owned(), state);
            }
        }
        (terms, machine_states)
    }

    /// Build a `terminal.list`-compatible JSON object straight from RAM with normalized `parent`s.
    pub fn live_listing(&self) -> Value {
        let mut terminals = Vec::with_capacity(self.terminals.len());
        for (addr, term) in &self.terminals {
            let mut rec = term.clone();
            if let Some(obj) = rec.as_object_mut() {
                if !obj
                    .get("address")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    obj.insert("address".to_owned(), Value::String(addr.clone()));
                }
                if let Some(raw_parent) = obj
                    .get("parent")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                {
                    let norm = self.normalize_parent(&raw_parent);
                    if norm != raw_parent {
                        obj.insert("parent".to_owned(), Value::String(norm));
                    }
                }
                if let Some(&since_ms) = self.status_since_ms.get(addr)
                    && since_ms > 0
                {
                    obj.insert("status_ms".to_owned(), json!(since_ms));
                }
            }
            terminals.push(rec);
        }
        json!({
            "terminals": terminals,
            "machines": self.machines,
        })
    }

    pub fn mark_seen(&mut self, addr: &str) -> Option<u64> {
        self.mark_seen_at(addr, now_epoch_ms())
    }

    fn clear_retained_status(&mut self, addr: &str) -> bool {
        if !self.retained_on_reset.remove(addr) {
            return false;
        }
        if let Some(obj) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
            for field in ["status", "records", "reported", "status_ms"] {
                obj.remove(field);
            }
        }
        self.set_status_since(addr, 0);
        self.set_wire_status_ms(addr, 0);
        self.last_attention.remove(addr);
        true
    }

    pub fn mark_seen_at(&mut self, addr: &str, now_ms: u64) -> Option<u64> {
        let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
        let state = self
            .terminals
            .get(addr)
            .map(term_effective_state)
            .unwrap_or("");
        if !is_attention_state(state) {
            return None;
        }
        let since_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);
        if since_ms <= wm {
            self.clear_retained_status(addr);
            return None;
        }
        // Remote terminals stamp `status_ms` using the remote host's clock. Writing
        // the local wall clock into `herdr.seen` puts the watermark ahead of a lagging
        // remote host and suppresses subsequent attention states (Hub unseen dot &
        // Toast). Keep remote watermarks anchored to `since_ms` (already > `wm`).
        let bumped = if addr_machine(addr).is_some() {
            since_ms
        } else {
            now_ms.max(since_ms)
        };
        self.seen_watermarks.insert(addr.to_owned(), bumped);
        if let Some(obj) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
            upsert_term_label(obj, LABEL_HERDR_SEEN, bumped.to_string());
        }
        self.clear_retained_status(addr);
        Some(bumped)
    }

    fn note_seen_from_labels(&mut self, addr: &str, labels: Option<&Value>) {
        if let Some(ms) = labels.and_then(parse_seen_label) {
            self.seen_watermarks
                .entry(addr.to_owned())
                .and_modify(|cur| *cur = (*cur).max(ms))
                .or_insert(ms);
            if self.retained_on_reset.contains(addr)
                && self.status_since_ms.get(addr).copied().unwrap_or(0) <= ms
            {
                self.clear_retained_status(addr);
            }
        }
    }

    fn set_status_since(&mut self, addr: &str, ms: u64) {
        if ms > 0 {
            self.status_since_ms.insert(addr.to_owned(), ms);
        } else {
            self.status_since_ms.remove(addr);
        }
    }

    fn set_wire_status_ms(&mut self, addr: &str, ms: u64) {
        if ms > 0 {
            self.last_wire_status_ms.insert(addr.to_owned(), ms);
        } else {
            self.last_wire_status_ms.remove(addr);
        }
    }

    fn forget_addr(&mut self, addr: &str, include_recent: bool) {
        self.terminals.remove(addr);
        self.status_since_ms.remove(addr);
        self.last_wire_status_ms.remove(addr);
        self.seen_watermarks.remove(addr);
        self.session_by_addr.remove(addr);
        self.last_attention.remove(addr);
        self.retained_on_reset.remove(addr);
        self.lost_at.remove(addr);
        if include_recent {
            self.recently_restarted.remove(addr);
        }
    }

    /// Eagerly reflect a freshly created terminal in the in-RAM mirror before the
    /// asynchronous `created` event arrives from herdr-core.
    pub fn apply_local_created(&mut self, term: &Value) {
        if !self.seeded {
            return;
        }
        let Some(addr) = term
            .get("address")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty())
        else {
            return;
        };
        let mut rec = term.clone();
        if let Some(obj) = rec.as_object_mut()
            && !obj.contains_key("state")
        {
            obj.insert("state".to_owned(), Value::String("live".to_owned()));
        }
        self.store_full_record(addr, &rec, true, Some(now_epoch_ms()));
    }

    /// Eagerly prune a killed/removed terminal from the in-RAM mirror so immediate
    /// Hub snapshots never flash stale deleted panes.
    pub fn apply_local_removed(&mut self, addr: &str) {
        if !addr.is_empty() {
            self.forget_addr(addr, true);
        }
    }

    /// Eagerly update a terminal's `kitty_session` label in RAM on session rename.
    pub fn apply_local_session_label(&mut self, addr: &str, session: &str) {
        if addr.is_empty() || session.is_empty() {
            return;
        }
        self.session_by_addr
            .insert(addr.to_owned(), session.to_owned());
        if let Some(obj) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
            upsert_term_label(obj, LABEL_KITTY_SESSION, session.to_owned());
        }
    }

    fn note_restart(&mut self, addr: &str, now: Instant, out: &mut Vec<EventAction>) {
        self.recently_restarted
            .retain(|_, ts| now.duration_since(*ts) <= RECENT_RESTART_TTL);
        self.lost_at.remove(addr);
        self.recently_restarted.insert(addr.to_owned(), now);
        out.push(EventAction::Restarted(addr.to_owned()));
    }

    fn check_attention(&mut self, addr: &str, out: &mut Vec<EventAction>) {
        let Some(term) = self.terminals.get(addr) else {
            self.last_attention.remove(addr);
            return;
        };
        if term.get("state").and_then(Value::as_str) != Some("live") {
            self.last_attention.remove(addr);
            return;
        }
        let Some((state, status_obj)) = term_effective_status(term) else {
            self.last_attention.remove(addr);
            return;
        };
        if !is_attention_state(state) {
            self.last_attention.remove(addr);
            return;
        }
        let since_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);
        let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
        if since_ms <= wm {
            return;
        }
        if self
            .last_attention
            .get(addr)
            .is_some_and(|(prev_state, prev_ms)| prev_state == state && *prev_ms == since_ms)
        {
            return;
        }

        let state_owned = state.to_owned();
        let status_str = |key: &str| -> String {
            status_obj
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let mut app = status_str("app");
        if app.is_empty() {
            app = term
                .get("status")
                .and_then(|s| s.get("app"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
        let kind = status_str("kind");
        let msg = status_str("msg");
        let mut title = status_str("title");
        if title.is_empty() {
            title = term
                .get("title")
                .and_then(Value::as_str)
                .map(collapse_ws)
                .unwrap_or_default();
        }
        let session = self.resolved_session(addr);
        let unseen_count = self.unseen_attention_count();

        self.last_attention
            .insert(addr.to_owned(), (state_owned.clone(), since_ms));
        out.push(EventAction::Attention(AttentionEvent {
            addr: addr.to_owned(),
            state: state_owned,
            kind,
            app,
            session,
            title,
            msg,
            unseen_count,
        }));
    }

    fn store_full_record(
        &mut self,
        addr: &str,
        rec: &Value,
        seed_attention: bool,
        fresh_fallback_ms: Option<u64>,
    ) {
        let prev_word = self
            .terminals
            .get(addr)
            .map(term_effective_state)
            .unwrap_or("")
            .to_owned();
        let prev_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);

        let mut stored = rec.clone();
        if let Some(obj) = stored.as_object_mut()
            && !obj
                .get("address")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        {
            obj.insert("address".to_owned(), Value::String(addr.to_owned()));
        }

        if let Some(ms) = stored.get("labels").and_then(parse_seen_label) {
            self.seen_watermarks
                .entry(addr.to_owned())
                .and_modify(|cur| *cur = (*cur).max(ms))
                .or_insert(ms);
        }

        let is_live = stored.get("state").and_then(Value::as_str) == Some("live");
        let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
        let incoming_empty = term_effective_state(&stored).is_empty();

        // Keep retained unseen done/error across label updates or resyncs while the
        // terminal is still live and unseen.
        let preserved_retained = is_live
            && incoming_empty
            && self.retained_on_reset.contains(addr)
            && prev_ms > wm
            && self.terminals.get(addr).is_some_and(|prev| {
                let Some(src) = prev.as_object() else {
                    return false;
                };
                let Some(dst) = stored.as_object_mut() else {
                    return false;
                };
                let mut copied = false;
                for field in ["status", "records"] {
                    if let Some(val) = src.get(field) {
                        dst.insert(field.to_owned(), val.clone());
                        copied = true;
                    }
                }
                if copied {
                    dst.insert("status_ms".to_owned(), json!(prev_ms));
                }
                copied
            });

        if !preserved_retained {
            self.retained_on_reset.remove(addr);
        }

        let new_word = term_effective_state(&stored);
        let rec_ms = stored.get("status_ms").and_then(Value::as_u64).unwrap_or(0);
        if !preserved_retained {
            self.set_wire_status_ms(addr, rec_ms);
        }
        let next_ms = if preserved_retained {
            prev_ms
        } else if new_word.is_empty() {
            0
        } else if rec_ms > 0 {
            if new_word == prev_word && prev_ms > wm && rec_ms <= wm {
                prev_ms
            } else {
                rec_ms
            }
        } else if new_word == prev_word && prev_ms > 0 {
            prev_ms
        } else {
            fresh_fallback_ms.unwrap_or(0)
        };
        self.set_status_since(addr, next_ms);

        if let Some(sess) = term_label_session(&stored) {
            self.session_by_addr
                .insert(addr.to_owned(), sess.to_owned());
        } else {
            self.session_by_addr.remove(addr);
        }

        if !is_live || !is_attention_state(new_word) {
            self.last_attention.remove(addr);
        } else if seed_attention {
            self.last_attention
                .insert(addr.to_owned(), (new_word.to_owned(), next_ms));
        }

        self.terminals.insert(addr.to_owned(), stored);
    }

    fn seed_snapshot(
        &mut self,
        terminals: &[Value],
        seq: u64,
        is_resync: bool,
        now: Instant,
        out: &mut Vec<EventAction>,
    ) {
        self.seq = seq;
        self.seeded = true;

        let mut live_addrs = HashSet::new();
        let mut present_addrs = HashSet::new();
        let mut restarted = Vec::new();

        for term in terminals {
            let Some(addr) = term
                .get("address")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
            else {
                continue;
            };
            present_addrs.insert(addr.to_owned());
            self.store_full_record(addr, term, true, None);
            if term.get("state").and_then(Value::as_str) == Some("live") {
                live_addrs.insert(addr.to_owned());
                if term.get("pid").is_some_and(|p| !p.is_null()) && self.lost_at.contains_key(addr)
                {
                    restarted.push(addr.to_owned());
                }
            }
        }

        let mut tracked: HashSet<String> = HashSet::new();
        tracked.extend(self.terminals.keys().cloned());
        tracked.extend(self.session_by_addr.keys().cloned());
        tracked.extend(self.last_attention.keys().cloned());
        tracked.extend(self.retained_on_reset.iter().cloned());
        tracked.extend(self.lost_at.keys().cloned());
        tracked.extend(self.status_since_ms.keys().cloned());
        tracked.extend(self.last_wire_status_ms.keys().cloned());
        tracked.extend(self.seen_watermarks.keys().cloned());
        for stale in tracked {
            if !present_addrs.contains(&stale) {
                self.forget_addr(&stale, false);
            }
        }

        for addr in restarted {
            self.note_restart(&addr, now, out);
        }
        if is_resync && !live_addrs.is_empty() {
            out.push(EventAction::Resync);
        }
    }

    pub fn handle_message(
        &mut self,
        msg: &Value,
        is_reconnect: bool,
        now: Instant,
    ) -> Vec<EventAction> {
        self.handle_message_at(msg, is_reconnect, now, now_epoch_ms())
    }

    fn handle_created_event(
        &mut self,
        addr: &str,
        data: &Value,
        now: Instant,
        now_ms: u64,
        out: &mut Vec<EventAction>,
    ) -> bool {
        let effective_addr = if !addr.is_empty() {
            addr
        } else {
            data.get("address").and_then(Value::as_str).unwrap_or("")
        };
        if effective_addr.is_empty() {
            return false;
        }
        self.store_full_record(effective_addr, data, false, Some(now_ms));
        if term_label_session(data).is_none()
            && let Some(raw_parent) = data
                .get("parent")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
        {
            let norm_parent = self.normalize_parent(raw_parent);
            let parent_addr = qualify_address(&norm_parent, addr_machine(effective_addr));
            if let Some(parent_sess) = self.session_by_addr.get(&parent_addr).cloned() {
                self.session_by_addr
                    .insert(effective_addr.to_owned(), parent_sess.clone());
                out.push(EventAction::AutoLabel {
                    addr: effective_addr.to_owned(),
                    session: parent_sess,
                });
            }
        }
        self.check_attention(effective_addr, out);
        if addr_machine(effective_addr).is_some()
            && self.pending_recovery
            && term_is_live_with_pid(data)
        {
            self.note_restart(effective_addr, now, out);
            return true;
        }
        false
    }

    fn handle_labels_event(&mut self, addr: &str, data: &Value, now_ms: u64) {
        if addr.is_empty() {
            return;
        }
        if let Some(rec) = data.get("record").filter(|v| v.is_object()) {
            let prev_word = self
                .terminals
                .get(addr)
                .map(term_effective_state)
                .unwrap_or("")
                .to_owned();
            let prev_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);
            self.store_full_record(addr, rec, false, Some(now_ms));
            // Explicitly preserve status_since_ms if effective status word is unchanged.
            let new_word = self
                .terminals
                .get(addr)
                .map(term_effective_state)
                .unwrap_or("");
            if new_word == prev_word && !new_word.is_empty() && prev_ms > 0 {
                self.set_status_since(addr, prev_ms);
            }
            self.note_seen_from_labels(addr, data.get("labels"));
        } else {
            let labels_val = data
                .get("labels")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            self.note_seen_from_labels(addr, Some(&labels_val));
            if let Some(sess) = labels_val
                .get(LABEL_KITTY_SESSION)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.session_by_addr
                    .insert(addr.to_owned(), sess.to_owned());
            } else {
                self.session_by_addr.remove(addr);
            }
            if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                t.insert("labels".to_owned(), labels_val);
            }
        }
    }

    fn handle_status_event(
        &mut self,
        addr: &str,
        data: &Value,
        now_ms: u64,
        out: &mut Vec<EventAction>,
    ) {
        if addr.is_empty() {
            return;
        }
        let prev_sig = self.terminals.get(addr).and_then(effective_status_sig);
        let prev_word = prev_sig.as_ref().map_or("", |s| s.state.as_str());
        let prev_ms = self.status_since_ms.get(addr).copied().unwrap_or(0);
        let prev_wire_ms = self.last_wire_status_ms.get(addr).copied().unwrap_or(0);
        let wm = self.seen_watermarks.get(addr).copied().unwrap_or(0);
        let is_remote = addr_machine(addr).is_some();
        let is_live = self
            .terminals
            .get(addr)
            .and_then(|t| t.get("state"))
            .and_then(Value::as_str)
            == Some("live");
        let has_new_child_attn = self
            .terminals
            .get(addr)
            .is_some_and(|prev| has_additional_attention_record(prev, data));
        let new_sig = effective_status_sig(data);
        let new_word = new_sig.as_ref().map_or("", |s| s.state.as_str());
        let data_ms = data.get("status_ms").and_then(Value::as_u64).unwrap_or(0);

        // herdr-core's 500ms watch_foreground calls status::reset(t) whenever
        // a wrapped CLI (`oscrun`) exits back to the root shell. Match Kitty's
        // OSC 7501 semantics (`kitty/program_status.py`): drop transient states
        // (`working`, `blocked`, `idle`), but retain unseen `done`/`error`
        // records on the terminal until visited (`mark_seen`) or superseded.
        let retained_outcome = if new_word.is_empty() && is_live && prev_ms > wm {
            self.terminals
                .get_mut(addr)
                .and_then(Value::as_object_mut)
                .is_some_and(retain_outcome_records)
        } else {
            false
        };

        if retained_outcome {
            self.retained_on_reset.insert(addr.to_owned());
            self.set_status_since(addr, prev_ms);
            if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                t.insert("status_ms".to_owned(), json!(prev_ms));
            }
            if let Some(surviving) = self
                .terminals
                .get(addr)
                .map(term_effective_state)
                .filter(|s| !s.is_empty())
            {
                self.last_attention
                    .insert(addr.to_owned(), (surviving.to_owned(), prev_ms));
            }
            return;
        }

        self.retained_on_reset.remove(addr);
        // Advance strictly past `floor` without leaping a remote pane into the
        // local wall-clock domain when remote `status_ms` is present (so remote
        // `herdr.seen` self-heals instead of chasing a faster local clock).
        let advance_past = |floor: u64| -> u64 {
            let min_next = floor.saturating_add(1);
            if is_remote && data_ms > 0 {
                data_ms.max(min_next)
            } else {
                now_ms.max(min_next)
            }
        };
        let fresh_wire_ms = data_ms > 0 && (prev_ms == 0 || data_ms != prev_wire_ms);
        let wire_advanced = prev_wire_ms > 0 && data_ms > prev_wire_ms;
        // herdr-core only bumps status_ms when the root state word changes; keyed
        // record transitions, same-state re-reports, and lagging remote hosts can
        // arrive with null, stale, or `<= wm` timestamps.
        let next_ms = if new_word.is_empty() {
            0
        } else if new_word != prev_word {
            if fresh_wire_ms && data_ms > wm {
                data_ms
            } else {
                advance_past(wm)
            }
        } else if data_ms > prev_ms && data_ms > wm {
            data_ms
        } else if prev_ms == 0 {
            if data_ms > wm {
                data_ms
            } else {
                advance_past(wm)
            }
        } else if prev_ms <= wm && (new_sig != prev_sig || wire_advanced) {
            advance_past(wm)
        } else if has_new_child_attn {
            advance_past(prev_ms.max(wm))
        } else {
            prev_ms
        };
        self.set_status_since(addr, next_ms);
        if data_ms > 0 {
            self.set_wire_status_ms(addr, data_ms);
        } else if new_word.is_empty() {
            self.set_wire_status_ms(addr, 0);
        }

        if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
            for field in ["status", "records", "reported"] {
                match data.get(field) {
                    Some(v) if !v.is_null() => {
                        t.insert(field.to_owned(), v.clone());
                    }
                    _ => {
                        t.remove(field);
                    }
                }
            }
            if next_ms > 0 {
                t.insert("status_ms".to_owned(), json!(next_ms));
            } else {
                t.remove("status_ms");
            }
        }
        self.check_attention(addr, out);
    }

    pub fn handle_message_at(
        &mut self,
        msg: &Value,
        is_reconnect: bool,
        now: Instant,
        now_ms: u64,
    ) -> Vec<EventAction> {
        let mut out = Vec::new();
        if msg.get("result").is_some() && msg.get("id").and_then(Value::as_u64) == Some(1) {
            let res = msg.get("result");
            let seq = res
                .and_then(|r| r.get("seq"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let terms = res
                .and_then(|r| r.get("terminals"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if is_reconnect {
                out.push(EventAction::DocsMissed);
            }
            self.seed_snapshot(terms, seq, is_reconnect, now, &mut out);
            out.push(EventAction::RefreshMachines);
            out.push(EventAction::UiDirty { bar: true });
            return out;
        }

        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params");
        if method == "missed" {
            let seq = params
                .and_then(|p| p.get("seq"))
                .and_then(Value::as_u64)
                .unwrap_or(self.seq);
            let terms = params
                .and_then(|p| p.get("terminals"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            out.push(EventAction::DocsMissed);
            self.seed_snapshot(terms, seq, true, now, &mut out);
            out.push(EventAction::RefreshMachines);
            out.push(EventAction::UiDirty { bar: true });
            return out;
        }
        if method != "event" {
            return out;
        }

        if let Some(ev_seq) = params.and_then(|p| p.get("seq")).and_then(Value::as_u64) {
            if ev_seq <= self.seq {
                return out;
            }
            self.seq = ev_seq;
        }

        let etype = params
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let addr = params
            .and_then(|p| p.get("terminal"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let empty = Value::Object(Default::default());
        let raw_data = params.and_then(|p| p.get("data"));
        let data = raw_data.filter(|v| v.is_object()).unwrap_or(&empty);

        let mut recovered = false;
        match etype {
            "doc" => {
                let doc_name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let machine = params
                    .and_then(|p| p.get("machine"))
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned);
                let version = data.get("version").and_then(Value::as_i64);
                if !doc_name.is_empty() {
                    out.push(EventAction::DocChanged {
                        name: doc_name,
                        machine,
                        version,
                    });
                }
            }
            "created" => {
                recovered = self.handle_created_event(addr, data, now, now_ms, &mut out);
            }
            "restarted" => {
                let effective_addr = if !addr.is_empty() {
                    addr
                } else {
                    data.get("address").and_then(Value::as_str).unwrap_or("")
                };
                if !effective_addr.is_empty() {
                    self.store_full_record(effective_addr, data, false, Some(now_ms));
                    self.note_restart(effective_addr, now, &mut out);
                    recovered = true;
                }
            }
            "labels" => self.handle_labels_event(addr, data, now_ms),
            "status" => self.handle_status_event(addr, data, now_ms, &mut out),
            "turn" => {
                if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                    if let Some(v) = data.get("turn") {
                        if v.is_null() {
                            t.remove("turn");
                        } else {
                            t.insert("turn".to_owned(), v.clone());
                        }
                    } else if let Some(raw) = raw_data {
                        if raw.is_null() {
                            t.remove("turn");
                        } else {
                            t.insert("turn".to_owned(), raw.clone());
                        }
                    }
                }
            }
            "title" => {
                if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut)
                    && let Some(v) = data.get("title")
                {
                    if v.is_null() {
                        t.remove("title");
                    } else {
                        t.insert("title".to_owned(), v.clone());
                    }
                }
            }
            "keep" => {
                if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut)
                    && let Some(v) = data.get("keep")
                {
                    t.insert("keep".to_owned(), v.clone());
                }
            }
            "size" => {
                if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                    if let Some(cols) = data.get("cols") {
                        t.insert("cols".to_owned(), cols.clone());
                    }
                    if let Some(rows) = data.get("rows") {
                        t.insert("rows".to_owned(), rows.clone());
                    }
                }
            }
            "foreground" => {
                if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                    if raw_data.is_none_or(Value::is_null)
                        || data.as_object().is_some_and(|o| o.is_empty())
                    {
                        t.remove("foreground");
                    } else {
                        t.insert("foreground".to_owned(), data.clone());
                    }
                }
            }
            "lost" => {
                if !addr.is_empty() {
                    if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                        t.insert("state".to_owned(), Value::String("live".to_owned()));
                        t.insert("pid".to_owned(), Value::Null);
                        t.remove("foreground");
                        copy_exit_metadata(t, data);
                    }
                    self.lost_at.insert(addr.to_owned(), now);
                }
            }
            "finished" => {
                if !addr.is_empty() {
                    if let Some(t) = self.terminals.get_mut(addr).and_then(Value::as_object_mut) {
                        t.insert("state".to_owned(), Value::String("finished".to_owned()));
                        t.remove("foreground");
                        copy_exit_metadata(t, data);
                    }
                    self.lost_at.remove(addr);
                    self.last_attention.remove(addr);
                    self.clear_retained_status(addr);
                }
            }
            "removed" if !addr.is_empty() => {
                self.forget_addr(addr, true);
            }
            _ => {}
        }

        if !recovered
            && addr_machine(addr).is_some()
            && matches!(etype, "foreground" | "status" | "title" | "size")
            && self.pending_recovery
        {
            out.push(EventAction::Resync);
        }

        out.push(EventAction::UiDirty {
            bar: is_bar_status_event(etype),
        });
        out
    }
}

#[cfg(test)]
mod tests;
