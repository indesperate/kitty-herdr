use crate::daemon::transport::RpcError;
use crate::protocol::addr_machine;
use crate::session::{LABEL_KITTY_SESSION, display_session};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub(super) const SESSIONS_DOC: &str = "kitty-sessions";
pub(super) const LABEL_HERDR_SEEN: &str = "herdr.seen";
const DETACHED_SNAPS_TTL: Duration = Duration::from_secs(10);

fn normalize_machine_key(machine: Option<&str>) -> Option<String> {
    machine.filter(|m| !m.is_empty()).map(str::to_owned)
}

fn strip_machine_prefix(address: &str, machine: Option<&str>) -> String {
    if let Some(m) = machine
        && !m.is_empty()
        && let Some(rest) = address.strip_prefix(m)
        && let Some(tail) = rest.strip_prefix('/')
    {
        return tail.to_owned();
    }
    address.to_owned()
}

pub(super) fn qualify_address(address: &str, machine: Option<&str>) -> String {
    if let Some(m) = machine
        && !address.is_empty()
        && !m.is_empty()
        && !address.contains('/')
    {
        return format!("{m}/{address}");
    }
    address.to_owned()
}

pub(super) fn term_cwd(term: &Value) -> String {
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

pub(super) fn term_label_session(term: &Value) -> Option<&str> {
    term.get("labels")
        .and_then(|l| l.get(LABEL_KITTY_SESSION))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub(super) fn parse_seen_label(labels: &Value) -> Option<u64> {
    let val = labels.get(LABEL_HERDR_SEEN)?;
    if let Some(s) = val.as_str() {
        s.trim().parse::<u64>().ok()
    } else {
        val.as_u64()
    }
}

pub(super) fn term_seen_ms(term: &Value) -> Option<u64> {
    term.get("labels").and_then(parse_seen_label)
}

pub(super) fn osc_state_urgency(state: &str) -> u8 {
    match state {
        "blocked" => 4,
        "error" => 3,
        "done" => 2,
        "working" => 1,
        _ => 0,
    }
}

/// Return the highest-urgency non-empty OSC 7501 status across root `status`
/// and keyed `records` (preferring root on ties, then lexicographically
/// smallest record id for determinism).
pub(super) fn term_effective_status(term: &Value) -> Option<(&str, &Map<String, Value>)> {
    type StatusCandidate<'a> = (u8, bool, &'a str, &'a str, &'a Map<String, Value>);
    let mut best: Option<StatusCandidate<'_>> = None;

    if let Some(root) = term.get("status").and_then(Value::as_object)
        && let Some(state) = root
            .get("state")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    {
        best = Some((osc_state_urgency(state), true, "", state, root));
    }

    if let Some(records) = term.get("records").and_then(Value::as_object) {
        for (rid, rec) in records {
            let Some(obj) = rec.as_object() else {
                continue;
            };
            let Some(state) = obj
                .get("state")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let urg = osc_state_urgency(state);
            let is_better = match best {
                None => true,
                Some((b_urg, b_root, b_rid, _, _)) => {
                    urg > b_urg || (urg == b_urg && !b_root && rid.as_str() < b_rid)
                }
            };
            if is_better {
                best = Some((urg, false, rid.as_str(), state, obj));
            }
        }
    }

    best.map(|(_, _, _, state, obj)| (state, obj))
}

pub(super) fn term_effective_state(term: &Value) -> &str {
    term_effective_status(term).map_or("", |(s, _)| s)
}

pub(super) fn term_is_restorable(term: &Value) -> bool {
    term.get("state").and_then(Value::as_str) == Some("live")
}

pub(super) fn term_is_live_with_pid(term: &Value) -> bool {
    term.get("state").and_then(Value::as_str) == Some("live")
        && term.get("pid").is_some_and(|p| !p.is_null())
}

pub(super) fn term_is_lost(term: &Value) -> bool {
    term.get("state").and_then(Value::as_str) == Some("live")
        && (term.get("pid").is_none_or(Value::is_null)
            || term.get("reason").is_some_and(|r| !r.is_null()))
}

pub(super) fn listing_terms_by_addr(listing: Option<&Value>) -> HashMap<String, &Value> {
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

pub(super) fn machine_states_from_slice(machines: &[Value]) -> HashMap<String, String> {
    let mut out = HashMap::with_capacity(machines.len());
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

pub(super) fn listing_machine_states(listing: Option<&Value>) -> HashMap<String, String> {
    listing
        .and_then(|v| v.get("machines"))
        .and_then(Value::as_array)
        .map(|machines| machine_states_from_slice(machines))
        .unwrap_or_default()
}

pub(super) fn is_machine_connected_or_unlisted(
    machine_states: &HashMap<String, String>,
    machine: Option<&str>,
) -> bool {
    machine.is_none_or(|name| {
        machine_states
            .get(name)
            .map(String::as_str)
            .unwrap_or("connected")
            == "connected"
    })
}

pub(super) fn term_session_name(
    addr: &str,
    terms_by_addr: &HashMap<String, &Value>,
) -> Option<String> {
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

pub(super) fn session_addresses(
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

pub(super) fn rewrite_snapshot_addresses(
    snapshot: &Value,
    machine: Option<&str>,
    qualify: bool,
) -> Value {
    let Some(m) = machine.filter(|m| !m.is_empty()) else {
        return snapshot.clone();
    };
    let rewrite = |s: &str| {
        if qualify {
            qualify_address(s, Some(m))
        } else {
            strip_machine_prefix(s, Some(m))
        }
    };
    let mut cloned = snapshot.clone();
    if let Some(tabs) = cloned.get_mut("tabs").and_then(Value::as_array_mut) {
        for tab in tabs {
            if let Some(active) = tab
                .get("active_hc_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(rewrite)
                && let Some(obj) = tab.as_object_mut()
            {
                obj.insert("active_hc_id".to_owned(), Value::String(active));
            }
            if let Some(wins) = tab.get_mut("windows").and_then(Value::as_array_mut) {
                for w in wins {
                    if let Some(hc) = w.get("hc_id").and_then(Value::as_str).map(rewrite)
                        && let Some(obj) = w.as_object_mut()
                    {
                        obj.insert("hc_id".to_owned(), Value::String(hc));
                    }
                }
            }
        }
    }
    cloned
}

fn same_layout(left: &Value, right: &Value) -> bool {
    left["active_tab_index"] == right["active_tab_index"] && left["tabs"] == right["tabs"]
}

pub(super) fn parse_sessions_doc(doc_reply: &Value) -> (Map<String, Value>, i64) {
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

pub(super) fn is_session_entry_hidden(val: &Value) -> bool {
    val.get("hidden").and_then(Value::as_bool) == Some(true)
}

pub(super) fn extract_hidden_sessions(
    sessions: &Map<String, Value>,
    machine: Option<&str>,
) -> HashSet<String> {
    let norm_m = machine.filter(|m| !m.is_empty());
    sessions
        .iter()
        .filter(|(name, val)| !name.starts_with('_') && is_session_entry_hidden(val))
        .map(|(name, _)| display_session(norm_m, name))
        .collect()
}

pub(super) fn qualify_all_snapshots(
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
pub(super) struct DetachedSnapsCache {
    entries: HashMap<Option<String>, (Instant, HashMap<String, Value>)>,
}

impl DetachedSnapsCache {
    pub(super) fn get(
        &self,
        machine: Option<&str>,
        now: Instant,
    ) -> Option<&HashMap<String, Value>> {
        let key = normalize_machine_key(machine);
        let (ts, snaps) = self.entries.get(&key)?;
        if key.is_none() || now.duration_since(*ts) < DETACHED_SNAPS_TTL {
            Some(snaps)
        } else {
            None
        }
    }

    pub(super) fn get_stale(&self, machine: Option<&str>) -> Option<&HashMap<String, Value>> {
        self.entries
            .get(&normalize_machine_key(machine))
            .map(|(_, snaps)| snaps)
    }

    pub(super) fn put(
        &mut self,
        machine: Option<&str>,
        snaps: HashMap<String, Value>,
        now: Instant,
    ) {
        self.entries
            .insert(normalize_machine_key(machine), (now, snaps));
    }

    pub(super) fn upsert(
        &mut self,
        machine: Option<&str>,
        name: &str,
        snap: Value,
        now: Instant,
    ) {
        let key = normalize_machine_key(machine);
        if let Some((ts, snaps)) = self.entries.get_mut(&key) {
            *ts = now;
            snaps.insert(name.to_owned(), snap);
        } else {
            let mut snaps = HashMap::new();
            snaps.insert(name.to_owned(), snap);
            self.entries.insert(key, (now, snaps));
        }
    }

    pub(super) fn remove(&mut self, machine: Option<&str>, name: &str) {
        if let Some((_, snaps)) = self.entries.get_mut(&normalize_machine_key(machine)) {
            snaps.remove(name);
        }
    }

    pub(super) fn invalidate(&mut self, machine: Option<&str>) {
        self.entries.remove(&normalize_machine_key(machine));
    }

    pub(super) fn invalidate_all(&mut self) {
        self.entries.clear();
    }
}

#[derive(Debug)]
enum SlotWaiter {
    Save {
        name: String,
        tx: oneshot::Sender<Result<Value, RpcError>>,
    },
    Drop {
        tx: oneshot::Sender<Result<Value, RpcError>>,
    },
}

impl SlotWaiter {
    fn resolve_ok(self, changed_keys: &HashSet<String>) {
        match self {
            Self::Save { name, tx } => {
                let _ = tx.send(Ok(Value::Bool(changed_keys.contains(&name))));
            }
            Self::Drop { tx } => {
                let _ = tx.send(Ok(Value::Null));
            }
        }
    }

    fn resolve_err(self, err: &RpcError) {
        match self {
            Self::Save { tx, .. } | Self::Drop { tx } => {
                let _ = tx.send(Err(err.clone()));
            }
        }
    }
}

#[derive(Default)]
struct MachineSlot {
    pending_saves: HashMap<String, (Value, bool)>,
    pending_drops: HashSet<String>,
    flushing: bool,
    cached_doc: Option<(Map<String, Value>, i64)>,
    connected_since: Option<Value>,
    waiters: Vec<SlotWaiter>,
    invalidation_gen: u64,
    last_doc_event_version: Option<i64>,
}

impl MachineSlot {
    fn has_pending(&self) -> bool {
        !self.pending_saves.is_empty() || !self.pending_drops.is_empty() || !self.waiters.is_empty()
    }

    fn invalidate(&mut self, event_version: Option<i64>) {
        self.cached_doc = None;
        self.invalidation_gen = self.invalidation_gen.wrapping_add(1);
        self.last_doc_event_version = event_version;
    }
}

pub(super) struct FlushBatch {
    saves: HashMap<String, (Value, bool)>,
    drops: HashSet<String>,
    waiters: Vec<SlotWaiter>,
}

impl FlushBatch {
    pub(super) fn resolve_ok(self, changed_keys: &HashSet<String>) {
        for w in self.waiters {
            w.resolve_ok(changed_keys);
        }
    }

    /// Resolve all waiting callers with `err`. Returns `true` if at least one waiter was notified.
    pub(super) fn resolve_err(self, err: &RpcError) -> bool {
        let had_waiters = !self.waiters.is_empty();
        for w in self.waiters {
            w.resolve_err(err);
        }
        had_waiters
    }
}

/// Apply a coalesced batch onto `base`, preserving all unrelated / unknown keys untouched.
/// Returns `(next_doc, changed_save_keys, doc_changed)`.
pub(super) fn apply_batch(
    base: &Map<String, Value>,
    batch: &FlushBatch,
) -> (Map<String, Value>, HashSet<String>, bool) {
    let mut next = base.clone();
    let mut changed_save_keys = HashSet::new();
    let mut doc_changed = false;

    for (name, (portable, touch)) in &batch.saves {
        let mut effective = portable.clone();
        match portable.get("hidden").and_then(Value::as_bool) {
            Some(false) => {
                if let Some(obj) = effective.as_object_mut() {
                    obj.remove("hidden");
                }
            }
            None if next.get(name).is_some_and(is_session_entry_hidden) => {
                if let Some(obj) = effective.as_object_mut() {
                    obj.insert("hidden".to_owned(), Value::Bool(true));
                }
            }
            _ => {}
        }
        let should_write = match next.get(name) {
            None => true,
            Some(existing) if existing == &effective => false,
            Some(existing) if !touch && same_layout(existing, &effective) => false,
            Some(_) => true,
        };
        if should_write {
            next.insert(name.clone(), effective);
            changed_save_keys.insert(name.clone());
            doc_changed = true;
        }
    }

    for name in &batch.drops {
        if next.remove(name).is_some() {
            doc_changed = true;
        }
    }

    (next, changed_save_keys, doc_changed)
}

#[derive(Default)]
pub(super) struct MirrorSync {
    slots: HashMap<Option<String>, MachineSlot>,
    global_gen: u64,
}

impl MirrorSync {
    /// Enqueue a session snapshot save into the machine's single coalescing slot.
    /// Returns `true` if no flush is currently running for this machine and the caller should start one.
    pub(super) fn enqueue_save(
        &mut self,
        machine: Option<&str>,
        name: &str,
        snapshot: &Value,
        touch: bool,
        waiter: Option<oneshot::Sender<Result<Value, RpcError>>>,
    ) -> bool {
        let key = normalize_machine_key(machine);
        let portable = rewrite_snapshot_addresses(snapshot, key.as_deref(), false);
        let slot = self.slots.entry(key).or_default();
        slot.pending_drops.remove(name);
        let merged_touch = slot
            .pending_saves
            .get(name)
            .map(|(_, prev_touch)| *prev_touch || touch)
            .unwrap_or(touch);
        slot.pending_saves
            .insert(name.to_owned(), (portable, merged_touch));
        if let Some(tx) = waiter {
            slot.waiters.push(SlotWaiter::Save {
                name: name.to_owned(),
                tx,
            });
        }
        if !slot.flushing {
            slot.flushing = true;
            true
        } else {
            false
        }
    }

    /// Enqueue a session snapshot drop into the machine's single coalescing slot.
    /// Returns `true` if no flush is currently running for this machine and the caller should start one.
    pub(super) fn enqueue_drop(
        &mut self,
        machine: Option<&str>,
        name: &str,
        waiter: Option<oneshot::Sender<Result<Value, RpcError>>>,
    ) -> bool {
        let key = normalize_machine_key(machine);
        let slot = self.slots.entry(key).or_default();
        slot.pending_saves.remove(name);
        slot.pending_drops.insert(name.to_owned());
        if let Some(tx) = waiter {
            slot.waiters.push(SlotWaiter::Drop { tx });
        }
        if !slot.flushing {
            slot.flushing = true;
            true
        } else {
            false
        }
    }

    /// Take the next pending batch for a machine's active flush loop.
    /// Clears `slot.flushing` and returns `None` when nothing remains.
    pub(super) fn take_batch(&mut self, machine: Option<&str>) -> Option<FlushBatch> {
        let key = normalize_machine_key(machine);
        let slot = self.slots.get_mut(&key)?;
        if !slot.has_pending() {
            slot.flushing = false;
            return None;
        }
        Some(FlushBatch {
            saves: std::mem::take(&mut slot.pending_saves),
            drops: std::mem::take(&mut slot.pending_drops),
            waiters: std::mem::take(&mut slot.waiters),
        })
    }

    pub(super) fn is_busy(&self, machine: Option<&str>) -> bool {
        let key = normalize_machine_key(machine);
        self.slots
            .get(&key)
            .is_some_and(|s| s.flushing || s.has_pending())
    }

    /// Overlay queued (not-yet-flushed) saves and drops onto a qualified snapshot map so
    /// completing an earlier batch never regresses optimistic local writes in `detached_cache`.
    pub(super) fn apply_pending_to_qualified(
        &self,
        machine: Option<&str>,
        snaps: &mut HashMap<String, Value>,
    ) {
        let key = normalize_machine_key(machine);
        let Some(slot) = self.slots.get(&key) else {
            return;
        };
        for name in &slot.pending_drops {
            snaps.remove(name);
        }
        for (name, (portable, _)) in &slot.pending_saves {
            if portable.as_object().is_some_and(|o| o.contains_key("tabs")) {
                snaps.insert(
                    name.clone(),
                    rewrite_snapshot_addresses(portable, key.as_deref(), true),
                );
            }
        }
    }

    pub(super) fn invalidation_gen(&self, machine: Option<&str>) -> u64 {
        let key = normalize_machine_key(machine);
        let slot_gen = self
            .slots
            .get(&key)
            .map(|s| s.invalidation_gen)
            .unwrap_or(0);
        self.global_gen.wrapping_add(slot_gen)
    }

    pub(super) fn cached_doc(&self, machine: Option<&str>) -> Option<(Map<String, Value>, i64)> {
        let key = normalize_machine_key(machine);
        self.slots.get(&key)?.cached_doc.clone()
    }

    pub(super) fn cached_sessions(&self, machine: Option<&str>) -> Option<&Map<String, Value>> {
        let key = normalize_machine_key(machine);
        self.slots
            .get(&key)?
            .cached_doc
            .as_ref()
            .map(|(sessions, _)| sessions)
    }

    /// Store a freshly read or written document in the slot cache if no concurrent invalidation
    /// superseded it. Recognizes our own `doc` event echo when `version` matches.
    pub(super) fn set_cached_doc(
        &mut self,
        machine: Option<&str>,
        sessions: Map<String, Value>,
        version: i64,
        gen_before: u64,
    ) {
        let key = normalize_machine_key(machine);
        let global = self.global_gen;
        let slot = self.slots.entry(key).or_default();
        let cur_gen = global.wrapping_add(slot.invalidation_gen);
        let is_own_echo =
            cur_gen == gen_before.wrapping_add(1) && slot.last_doc_event_version == Some(version);
        if cur_gen == gen_before || is_own_echo {
            slot.cached_doc = Some((sessions, version));
            slot.last_doc_event_version = None;
        }
    }

    /// Handle a `doc` event for `kitty-sessions` on `machine`.
    /// Returns `false` if the event echoes our already-cached version.
    pub(super) fn on_doc_changed(&mut self, machine: Option<&str>, version: Option<i64>) -> bool {
        let key = normalize_machine_key(machine);
        let slot = self.slots.entry(key).or_default();
        if let Some(v) = version
            && slot.cached_doc.as_ref().is_some_and(|(_, cv)| *cv == v)
        {
            return false;
        }
        slot.invalidate(version);
        true
    }

    pub(super) fn invalidate(&mut self, machine: Option<&str>) {
        let key = normalize_machine_key(machine);
        self.slots.entry(key).or_default().invalidate(None);
    }

    pub(super) fn invalidate_all(&mut self) {
        self.global_gen = self.global_gen.wrapping_add(1);
        for slot in self.slots.values_mut() {
            slot.cached_doc = None;
            slot.last_doc_event_version = None;
        }
    }

    /// Update tracked `connected_since` timestamps from `machine.list`.
    /// Any machine whose `connected_since` changed (or disappeared) has its cached doc invalidated.
    pub(super) fn observe_machines(&mut self, machines: &[Value]) {
        let mut seen = HashSet::new();
        for m in machines {
            let Some(name) = m
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            seen.insert(name.to_owned());
            let new_cs = m.get("connected_since").filter(|v| !v.is_null()).cloned();
            let key = Some(name.to_owned());
            if new_cs.is_none() && !self.slots.contains_key(&key) {
                continue;
            }
            let slot = self.slots.entry(key).or_default();
            if slot.connected_since != new_cs {
                if slot.connected_since.is_some() || slot.cached_doc.is_some() {
                    slot.invalidate(None);
                }
                slot.connected_since = new_cs;
            }
        }
        for (key, slot) in &mut self.slots {
            if let Some(name) = key
                && !seen.contains(name)
                && (slot.connected_since.is_some() || slot.cached_doc.is_some())
            {
                slot.connected_since = None;
                slot.invalidate(None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_snap(title: &str, hc_id: &str, updated_ms: i64) -> Value {
        json!({
            "active_tab_index": 0,
            "updated_ms": updated_ms,
            "tabs": [{
                "title": title,
                "layout": "splits",
                "enabled_layouts": ["splits"],
                "layout_state": null,
                "active_hc_id": hc_id,
                "windows": [{"hc_id": hc_id, "kitty_window_id": 1}]
            }]
        })
    }

    #[test]
    fn coalesces_rapid_saves_and_drops_latest_wins() {
        let mut sync = MirrorSync::default();
        let (tx1, _rx1) = oneshot::channel();
        let (tx2, _rx2) = oneshot::channel();

        // First enqueue starts flushing.
        assert!(sync.enqueue_save(
            Some("vps"),
            "dev",
            &sample_snap("first", "vps/t1", 100),
            true,
            Some(tx1),
        ));
        // Second enqueue on same machine coalesces; does NOT start a second flush.
        assert!(!sync.enqueue_save(
            Some("vps"),
            "dev",
            &sample_snap("second", "vps/t2", 200),
            false,
            Some(tx2),
        ));
        // Another session saved then dropped -> drop wins.
        assert!(!sync.enqueue_save(
            Some("vps"),
            "tmp",
            &sample_snap("tmp", "vps/t3", 300),
            false,
            None,
        ));
        assert!(!sync.enqueue_drop(Some("vps"), "tmp", None));

        let batch = sync.take_batch(Some("vps")).expect("batch expected");
        assert_eq!(batch.saves.len(), 1);
        let (snap, merged_touch) = &batch.saves["dev"];
        assert!(
            *merged_touch,
            "touch=true must survive coalescing with touch=false"
        );
        // Remote prefix stripped for portability.
        assert_eq!(snap["tabs"][0]["active_hc_id"], "t2");
        assert_eq!(snap["tabs"][0]["title"], "second");
        assert!(batch.drops.contains("tmp"));
        assert_eq!(batch.waiters.len(), 2);

        // No more pending -> clears flushing flag.
        assert!(sync.take_batch(Some("vps")).is_none());
        assert!(!sync.is_busy(Some("vps")));
    }

    #[test]
    fn apply_batch_preserves_unknown_keys_and_suppresses_noop_writes() {
        let mut base = Map::new();
        base.insert("_meta".to_owned(), json!({"schema": 2, "custom": [1, 2]}));
        base.insert("dev".to_owned(), sample_snap("main", "t1", 100));
        base.insert("old".to_owned(), sample_snap("old", "t9", 50));

        // Same layout, only updated_ms differs, touch=false -> should NOT write.
        let mut saves = HashMap::new();
        saves.insert("dev".to_owned(), (sample_snap("main", "t1", 999), false));
        let batch = FlushBatch {
            saves,
            drops: HashSet::new(),
            waiters: Vec::new(),
        };
        let (next, changed_keys, doc_changed) = apply_batch(&base, &batch);
        assert!(!doc_changed);
        assert!(changed_keys.is_empty());
        assert_eq!(next["_meta"], json!({"schema": 2, "custom": [1, 2]}));

        // With touch=true + drop("old") -> writes both and preserves _meta.
        let mut saves2 = HashMap::new();
        saves2.insert("dev".to_owned(), (sample_snap("main", "t1", 999), true));
        let mut drops2 = HashSet::new();
        drops2.insert("old".to_owned());
        let batch2 = FlushBatch {
            saves: saves2,
            drops: drops2,
            waiters: Vec::new(),
        };
        let (next2, changed2, doc_changed2) = apply_batch(&base, &batch2);
        assert!(doc_changed2);
        assert!(changed2.contains("dev"));
        assert_eq!(next2["dev"]["updated_ms"], 999);
        assert!(!next2.contains_key("old"));
        assert_eq!(next2["_meta"], json!({"schema": 2, "custom": [1, 2]}));

        // Hidden session keeps hidden=true across layout saves unless explicitly cleared with hidden=false.
        let mut base_hid = Map::new();
        let mut hid_snap = sample_snap("daemon", "t3", 100);
        hid_snap["hidden"] = json!(true);
        base_hid.insert("bg".to_owned(), hid_snap);
        base_hid.insert("stub".to_owned(), json!({"hidden": true}));
        assert_eq!(
            extract_hidden_sessions(&base_hid, Some("vps")),
            HashSet::from(["vps:bg".to_owned(), "vps:stub".to_owned()])
        );
        let mut saves_hid = HashMap::new();
        saves_hid.insert("bg".to_owned(), (sample_snap("daemon2", "t3", 200), true));
        let (next_hid, _, changed_hid) = apply_batch(
            &base_hid,
            &FlushBatch {
                saves: saves_hid,
                drops: HashSet::new(),
                waiters: Vec::new(),
            },
        );
        assert!(changed_hid);
        assert_eq!(next_hid["bg"]["hidden"], json!(true));
    }

    #[test]
    fn connected_since_change_and_doc_events_invalidate_cache() {
        let mut sync = MirrorSync::default();
        sync.observe_machines(&[
            json!({"name": "vps", "state": "connected", "connected_since": 1000}),
        ]);
        let gen1 = sync.invalidation_gen(Some("vps"));
        let mut doc = Map::new();
        doc.insert("dev".to_owned(), sample_snap("a", "t1", 1));
        sync.set_cached_doc(Some("vps"), doc.clone(), 5, gen1);
        assert!(sync.cached_sessions(Some("vps")).is_some());

        // Same connected_since does NOT invalidate cache.
        sync.observe_machines(&[
            json!({"name": "vps", "state": "connected", "connected_since": 1000}),
        ]);
        assert!(sync.cached_sessions(Some("vps")).is_some());

        // Own doc event echo with matching version does NOT invalidate cache.
        sync.on_doc_changed(Some("vps"), Some(5));
        assert!(sync.cached_sessions(Some("vps")).is_some());

        // External doc event with newer version invalidates cache.
        sync.on_doc_changed(Some("vps"), Some(6));
        assert!(sync.cached_sessions(Some("vps")).is_none());

        // Re-populate, then remote reconnect changes connected_since -> invalidates cache.
        let gen2 = sync.invalidation_gen(Some("vps"));
        sync.set_cached_doc(Some("vps"), doc.clone(), 6, gen2);
        assert!(sync.cached_sessions(Some("vps")).is_some());
        sync.observe_machines(&[
            json!({"name": "vps", "state": "connected", "connected_since": 2000}),
        ]);
        assert!(sync.cached_sessions(Some("vps")).is_none());

        // Own doc event arriving BEFORE set_cached_doc finishes still allows caching.
        let gen3 = sync.invalidation_gen(Some("vps"));
        sync.on_doc_changed(Some("vps"), Some(7));
        sync.set_cached_doc(Some("vps"), doc, 7, gen3);
        assert_eq!(sync.cached_doc(Some("vps")).map(|(_, v)| v), Some(7));

        // invalidate_all clears all machines.
        sync.invalidate_all();
        assert!(sync.cached_sessions(Some("vps")).is_none());
    }

    #[test]
    fn apply_pending_to_qualified_preserves_queued_saves_and_drops() {
        let mut sync = MirrorSync::default();
        assert!(sync.enqueue_save(
            Some("vps"),
            "alpha",
            &sample_snap("a", "vps/t1", 1),
            true,
            None
        ));
        let _batch1 = sync.take_batch(Some("vps")).expect("first batch");
        // Enqueue a second save + a drop while batch1 is in flight.
        assert!(!sync.enqueue_save(
            Some("vps"),
            "alpha",
            &sample_snap("b", "vps/t2", 2),
            true,
            None
        ));
        assert!(!sync.enqueue_drop(Some("vps"), "stale", None));

        let mut qualified = HashMap::from([
            ("alpha".to_owned(), sample_snap("a", "vps/t1", 1)),
            ("stale".to_owned(), sample_snap("x", "vps/t9", 9)),
            ("keep".to_owned(), sample_snap("k", "vps/t3", 3)),
        ]);
        sync.apply_pending_to_qualified(Some("vps"), &mut qualified);

        assert!(!qualified.contains_key("stale"));
        assert!(qualified.contains_key("keep"));
        assert_eq!(qualified["alpha"]["tabs"][0]["active_hc_id"], "vps/t2");
    }
}
