pub mod events;
pub mod plan;
pub mod put;
pub mod snapshot;
pub mod store;
pub mod transport;

use crate::daemon::events::{EventAction, EventTracker, now_epoch_ms};
use crate::daemon::plan::{
    build_session_plan, classify_startup_plan, collect_startup_candidates, pick_host_replacement,
    pick_new_session_name, rank_best_startup_candidate, single_created_session_plan,
    term_window_titles,
};
use crate::daemon::put::{PUT_FILE_TIMEOUT, put_files};
use crate::daemon::snapshot::{
    OpenWinInfo, build_status_snapshot, snapshot_counts, tab_info_from_snap,
};
use crate::daemon::store::{
    CAS_RETRIES, DetachedSnapsCache, FlushBatch, LABEL_HERDR_SEEN, LABEL_KITTY_SESSION, MirrorSync,
    SESSIONS_DOC, apply_batch, display_session, listing_machine_states, listing_terms_by_addr,
    parse_sessions_doc, qualify_all_snapshots, rewrite_snapshot_addresses, session_addresses,
    term_cwd, term_is_lost, term_is_restorable, term_is_task, term_session_name,
    validate_session_name,
};
use crate::daemon::transport::{
    DEFAULT_CALL_TIMEOUT, PeekStreamEvent, RpcError, TransportEvent, TransportHandle,
    spawn_transport,
};
use crate::protocol::{TabInfo, addr_machine};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use bytes::Bytes;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, LocalSet};
use tokio::time::{sleep, timeout};

const BOSS_WAKE_FRAME: &[u8] = b"\x1bP@kitty-cmd{\"w\":1}\x1b\\";
const STARTUP_REMOTE_DOC_TIMEOUT: Duration = Duration::from_millis(250);
const SNAPSHOT_PUSH_COOLDOWN: Duration = Duration::from_millis(40);
const PEEK_FLUSH_INTERVAL: Duration = Duration::from_millis(16);
const PEEK_FLUSH_BYTES: usize = 16 * 1024;
const PEEK_DEFAULT_HISTORY: u32 = 2000;

#[derive(Debug, Deserialize)]
struct BossRequest {
    #[serde(default)]
    id: Option<u64>,
    op: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    terminal: String,
    #[serde(default)]
    terminals: Vec<String>,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    old_name: String,
    #[serde(default)]
    new_name: String,
    #[serde(default)]
    line: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    snapshot: Value,
    #[serde(default)]
    touch: bool,
    #[serde(default)]
    open_sessions: Vec<String>,
    #[serde(default)]
    win_by_hc_id: HashMap<String, OpenWinInfo>,
    #[serde(default)]
    open_snaps: HashMap<String, Value>,
    #[serde(default)]
    hub_visible: bool,
    #[serde(default)]
    has_bars: bool,
    #[serde(default)]
    force_push: bool,
    #[serde(default)]
    shown: bool,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    target_wid: Option<i64>,
    #[serde(default)]
    addr: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    unlink_after: bool,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    target_id: Option<u64>,
}

#[derive(Default, PartialEq)]
struct KittyWindowState {
    initialized: bool,
    open_sessions: HashSet<String>,
    win_by_hc_id: HashMap<String, OpenWinInfo>,
    open_snaps: HashMap<String, Value>,
    hub_visible: bool,
    has_bars: bool,
}

#[derive(Default)]
struct SnapshotPushState {
    in_flight: bool,
    pending: bool,
    cooldown_active: bool,
    trailing: bool,
    shown: bool,
    view: Option<String>,
    target_wid: Option<i64>,
    cooldown_task: Option<JoinHandle<()>>,
    push_task: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct PeekRelayState {
    stream_id: u64,
    active: bool,
    addr: String,
    cols: u16,
    rows: u16,
    history: u32,
    first_sent: bool,
    buf: Vec<u8>,
    flush_task: Option<JoinHandle<()>>,
    fallback_task: Option<JoinHandle<()>>,
}

struct Shared {
    transport: TransportHandle,
    events: RefCell<EventTracker>,
    mirror: RefCell<MirrorSync>,
    detached_cache: RefCell<DetachedSnapsCache>,
    kitty_state: RefCell<KittyWindowState>,
    snap_push: RefCell<SnapshotPushState>,
    peek: RefCell<PeekRelayState>,
    out_tx: mpsc::UnboundedSender<Value>,
    in_flight: RefCell<HashMap<u64, JoinHandle<()>>>,
    flush_tasks: RefCell<HashMap<Option<String>, JoinHandle<()>>>,
}

impl Shared {
    fn send_reply(&self, boss_id: u64, res: Result<Value, RpcError>) {
        let msg = match res {
            Ok(result) => json!({"id": boss_id, "ok": true, "result": result}),
            Err(error) => json!({"id": boss_id, "ok": false, "error": error}),
        };
        let _ = self.out_tx.send(msg);
    }

    fn send_log(&self, msg: impl Into<String>) {
        let _ = self
            .out_tx
            .send(json!({"event": "log", "message": msg.into()}));
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.transport
            .call(method, params, DEFAULT_CALL_TIMEOUT)
            .await
    }

    async fn mutate_sessions_doc<F>(
        &self,
        machine: Option<&str>,
        mut mutate: F,
    ) -> Result<bool, RpcError>
    where
        F: FnMut(&mut Map<String, Value>) -> bool,
    {
        for attempt in 0..CAS_RETRIES {
            let cached = if !self.mirror.borrow().is_busy(machine) {
                self.mirror.borrow().cached_doc(machine)
            } else {
                None
            };
            let (mut sessions, version, gen_before) = match cached {
                Some((s, v)) => (s, v, self.mirror.borrow().invalidation_gen(machine)),
                None => {
                    let g = self.mirror.borrow().invalidation_gen(machine);
                    let doc = self
                        .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
                        .await?;
                    let (s, v) = parse_sessions_doc(&doc);
                    (s, v, g)
                }
            };
            if !mutate(&mut sessions) {
                self.mirror
                    .borrow_mut()
                    .set_cached_doc(machine, sessions, version, gen_before);
                return Ok(false);
            }
            let doc_val = if sessions.is_empty() {
                Value::Null
            } else {
                Value::Object(sessions.clone())
            };
            let set_gen_before = self.mirror.borrow().invalidation_gen(machine);
            match self
                .rpc(
                    "doc.set",
                    json!({
                        "name": SESSIONS_DOC,
                        "value": doc_val,
                        "version": version,
                        "on": machine,
                    }),
                )
                .await
            {
                Ok(reply) => {
                    let new_ver = reply
                        .get("version")
                        .and_then(Value::as_i64)
                        .unwrap_or(version + 1);
                    let qualified = qualify_all_snapshots(&sessions, machine);
                    self.detached_cache
                        .borrow_mut()
                        .put(machine, qualified, Instant::now());
                    self.mirror.borrow_mut().set_cached_doc(
                        machine,
                        sessions,
                        new_ver,
                        set_gen_before,
                    );
                    return Ok(true);
                }
                Err(err)
                    if err.class == "rpc"
                        && err.kind == "conflict"
                        && attempt + 1 < CAS_RETRIES =>
                {
                    self.mirror.borrow_mut().invalidate(machine);
                    continue;
                }
                Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                    self.mirror.borrow_mut().invalidate(machine);
                    return Err(RpcError::runtime(format!(
                        "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                        machine.unwrap_or("local")
                    )));
                }
                Err(err) => {
                    self.mirror.borrow_mut().invalidate(machine);
                    return Err(err);
                }
            }
        }
        unreachable!()
    }
}

fn norm_machine_key(machine: Option<&str>) -> Option<String> {
    machine.filter(|m| !m.is_empty()).map(str::to_owned)
}

fn extract_machines(val: &Value) -> Vec<Value> {
    val.get("machines")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .cloned()
        .unwrap_or_default()
}

fn notify_ui_dirty(shared: &Rc<Shared>, bar: bool) {
    let (initialized, wants_push) = {
        let ks = shared.kitty_state.borrow();
        (ks.initialized, ks.hub_visible || (bar && ks.has_bars))
    };
    if initialized {
        if wants_push {
            schedule_snapshot_push(shared, false, false, None, None);
        }
    } else {
        let _ = shared.out_tx.send(json!({"event": "ui_dirty", "bar": bar}));
    }
}

fn arm_snapshot_cooldown(shared: &Rc<Shared>) {
    let mut sp = shared.snap_push.borrow_mut();
    if sp.cooldown_active {
        return;
    }
    sp.cooldown_active = true;
    let shared_clone = Rc::clone(shared);
    sp.cooldown_task = Some(tokio::task::spawn_local(async move {
        sleep(SNAPSHOT_PUSH_COOLDOWN).await;
        let should_push = {
            let mut st = shared_clone.snap_push.borrow_mut();
            st.cooldown_active = false;
            st.cooldown_task = None;
            let trailing = st.trailing;
            st.trailing = false;
            trailing
        };
        if should_push {
            schedule_snapshot_push(&shared_clone, true, false, None, None);
            arm_snapshot_cooldown(&shared_clone);
        }
    }));
}

fn spawn_snapshot_push(shared: Rc<Shared>) {
    let (use_shown, use_view, use_target_wid, open_sessions, win_by_hc_id, open_snaps) = {
        let mut sp = shared.snap_push.borrow_mut();
        sp.in_flight = true;
        let shown = sp.shown;
        let view = sp.view.take();
        let target_wid = sp.target_wid.take();
        sp.shown = false;
        let ks = shared.kitty_state.borrow();
        (
            shown,
            view,
            target_wid,
            ks.open_sessions.clone(),
            ks.win_by_hc_id.clone(),
            ks.open_snaps.clone(),
        )
    };
    let shared_clone = Rc::clone(&shared);
    let handle = tokio::task::spawn_local(async move {
        let res =
            op_build_hub_snapshot(&shared_clone, open_sessions, win_by_hc_id, open_snaps).await;
        if let Ok(val) = res {
            let _ = shared_clone.out_tx.send(json!({
                "event": "hub_snapshot",
                "snapshot_json": val["snapshot_json"],
                "counts": val["counts"],
                "shown": use_shown,
                "view": use_view,
                "target_wid": use_target_wid,
            }));
        }
        let rerun = {
            let mut sp = shared_clone.snap_push.borrow_mut();
            sp.in_flight = false;
            sp.push_task = None;
            let pending = sp.pending;
            sp.pending = false;
            pending
        };
        if rerun {
            spawn_snapshot_push(shared_clone);
        }
    });
    shared.snap_push.borrow_mut().push_task = Some(handle);
}

fn schedule_snapshot_push(
    shared: &Rc<Shared>,
    immediate: bool,
    shown: bool,
    view: Option<String>,
    target_wid: Option<i64>,
) {
    let should_start = {
        let mut sp = shared.snap_push.borrow_mut();
        if shown {
            sp.shown = true;
            if target_wid.is_some() {
                sp.target_wid = target_wid;
            }
        }
        if view.is_some() {
            sp.view = view;
        }
        if !immediate && sp.cooldown_active {
            sp.trailing = true;
            return;
        }
        if sp.in_flight {
            sp.pending = true;
            false
        } else {
            true
        }
    };
    if should_start {
        spawn_snapshot_push(Rc::clone(shared));
        if !immediate {
            arm_snapshot_cooldown(shared);
        }
    }
}

fn apply_machines(shared: &Rc<Shared>, machines: Vec<Value>) {
    shared.mirror.borrow_mut().observe_machines(&machines);
    let changed = shared.events.borrow_mut().set_machines(machines);
    if changed {
        notify_ui_dirty(shared, false);
    }
}

async fn refresh_machines_now(shared: &Rc<Shared>) {
    if let Ok(val) = shared.rpc("machine.list", json!({})).await {
        apply_machines(shared, extract_machines(&val));
    }
}

fn spawn_refresh_machines(shared: Rc<Shared>) {
    tokio::task::spawn_local(async move {
        refresh_machines_now(&shared).await;
    });
}

fn spawn_mirror_flush(shared: Rc<Shared>, machine: Option<String>) {
    let key = machine.clone();
    let shared_clone = Rc::clone(&shared);
    let handle = tokio::task::spawn_local(async move {
        loop {
            let Some(batch) = shared_clone
                .mirror
                .borrow_mut()
                .take_batch(machine.as_deref())
            else {
                break;
            };
            flush_one_batch(&shared_clone, machine.as_deref(), batch).await;
        }
        shared_clone.flush_tasks.borrow_mut().remove(&machine);
    });
    shared.flush_tasks.borrow_mut().insert(key, handle);
}

async fn flush_one_batch(shared: &Shared, machine: Option<&str>, batch: FlushBatch) {
    let mut last_err: Option<RpcError> = None;
    for attempt in 0..CAS_RETRIES {
        let cached = shared.mirror.borrow().cached_doc(machine);
        let (base_sessions, version, gen_before) = match cached {
            Some((s, v)) => (s, v, shared.mirror.borrow().invalidation_gen(machine)),
            None => {
                let gen_before = shared.mirror.borrow().invalidation_gen(machine);
                match shared
                    .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
                    .await
                {
                    Ok(doc) => {
                        let (s, v) = parse_sessions_doc(&doc);
                        (s, v, gen_before)
                    }
                    Err(err) => {
                        last_err = Some(err);
                        break;
                    }
                }
            }
        };

        let (next_sessions, changed_keys, doc_changed) = apply_batch(&base_sessions, &batch);
        if !doc_changed {
            shared
                .mirror
                .borrow_mut()
                .set_cached_doc(machine, base_sessions, version, gen_before);
            for w in batch.waiters {
                w.resolve_ok(&changed_keys);
            }
            return;
        }

        let doc_val = if next_sessions.is_empty() {
            Value::Null
        } else {
            Value::Object(next_sessions.clone())
        };
        let set_gen_before = shared.mirror.borrow().invalidation_gen(machine);
        match shared
            .rpc(
                "doc.set",
                json!({
                    "name": SESSIONS_DOC,
                    "value": doc_val,
                    "version": version,
                    "on": machine,
                }),
            )
            .await
        {
            Ok(reply) => {
                let new_ver = reply
                    .get("version")
                    .and_then(Value::as_i64)
                    .unwrap_or(version + 1);
                let qualified = qualify_all_snapshots(&next_sessions, machine);
                shared
                    .detached_cache
                    .borrow_mut()
                    .put(machine, qualified, Instant::now());
                shared.mirror.borrow_mut().set_cached_doc(
                    machine,
                    next_sessions,
                    new_ver,
                    set_gen_before,
                );
                for w in batch.waiters {
                    w.resolve_ok(&changed_keys);
                }
                return;
            }
            Err(err)
                if err.class == "rpc" && err.kind == "conflict" && attempt + 1 < CAS_RETRIES =>
            {
                shared.mirror.borrow_mut().invalidate(machine);
                continue;
            }
            Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                shared.mirror.borrow_mut().invalidate(machine);
                last_err = Some(RpcError::runtime(format!(
                    "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                    machine.unwrap_or("local")
                )));
                break;
            }
            Err(err) => {
                shared.mirror.borrow_mut().invalidate(machine);
                last_err = Some(err);
                break;
            }
        }
    }

    let err = last_err.unwrap_or_else(|| RpcError::runtime("mirror flush failed"));
    if batch.waiters.is_empty() {
        shared.send_log(format!(
            "herdr mirror flush ({}) failed: {}",
            machine.unwrap_or("local"),
            err.display_message()
        ));
    } else {
        for w in batch.waiters {
            w.resolve_err(&err);
        }
    }
}

async fn op_terminal_rm(shared: &Shared, terminal: &str) -> Result<Value, RpcError> {
    match shared
        .rpc("terminal.rm", json!({"terminal": terminal}))
        .await
    {
        Ok(_) => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "not_found" => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "live" => Ok(Value::Null),
        Err(err) => Err(err),
    }
}

async fn op_terminal_kill(shared: &Shared, terminal: &str) -> Result<Value, RpcError> {
    match shared
        .rpc("terminal.kill", json!({"terminal": terminal}))
        .await
    {
        Ok(val) if val.get("state").and_then(Value::as_str) == Some("finished") => {
            op_terminal_rm(shared, terminal).await
        }
        Ok(_) => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "not_found" => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "finished" => {
            op_terminal_rm(shared, terminal).await
        }
        Err(err) => Err(err),
    }
}

async fn op_terminal_kill_many(shared: &Shared, terminals: &[String]) -> Result<Value, RpcError> {
    let mut seen = HashSet::new();
    let unique: Vec<&str> = terminals
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect();
    if unique.is_empty() {
        return Ok(Value::Null);
    }
    let results = join_all(
        unique
            .into_iter()
            .map(|addr| op_terminal_kill(shared, addr)),
    )
    .await;
    for res in results {
        res?;
    }
    Ok(Value::Null)
}

fn make_single_tab_value(hc_id: &str, title: &str) -> Value {
    json!({
        "title": title,
        "layout": "splits",
        "enabled_layouts": ["splits", "stack"],
        "layout_state": Value::Null,
        "active_hc_id": hc_id,
        "windows": [{"hc_id": hc_id, "kitty_window_id": 0}],
    })
}

fn enqueue_background_save(shared: &Rc<Shared>, machine: Option<&str>, name: &str, snap: &Value) {
    let key = norm_machine_key(machine);
    shared
        .detached_cache
        .borrow_mut()
        .upsert(key.as_deref(), name, snap.clone(), Instant::now());
    let start = shared
        .mirror
        .borrow_mut()
        .enqueue_save(key.as_deref(), name, snap, true, None);
    if start {
        spawn_mirror_flush(Rc::clone(shared), key);
    }
}

async fn op_create_session(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let clean = validate_session_name(name).map_err(RpcError::value)?;
    let disp = display_session(machine, &clean);
    if open_sessions.iter().any(|s| s == &disp) {
        return Err(RpcError::value(format!("Session {disp:?} already exists.")));
    }
    let listing = current_listing(shared).await?;
    let terms = listing_terms_by_addr(Some(&listing));
    let has_existing = terms.iter().any(|(addr, info)| {
        addr_machine(addr) == machine
            && term_is_restorable(info)
            && term_session_name(addr, &terms).as_deref() == Some(clean.as_str())
    });
    if has_existing {
        return Err(RpcError::value(format!("Session {disp:?} already exists.")));
    }

    let created = shared
        .rpc(
            "terminal.run",
            json!({
                "no_parent": true,
                "keep": true,
                "rm": true,
                "on": machine,
                "argv": [],
                "line": Value::Null,
                "cwd": Value::Null,
                "env": {},
                "labels": { LABEL_KITTY_SESSION: clean },
                "size": Value::Null,
            }),
        )
        .await?;
    shared.events.borrow_mut().apply_local_created(&created);
    let addr = created
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let snap = json!({
        "active_tab_index": 0,
        "tabs": [make_single_tab_value(&addr, "")],
        "updated_ms": now_epoch_ms(),
    });
    enqueue_background_save(shared, machine, &clean, &snap);
    Ok(json!({ "address": addr }))
}

async fn op_spawn_detached_tab(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    line: Option<&str>,
    cwd: Option<&str>,
) -> Result<Value, RpcError> {
    let is_task = line.is_some();
    let created = shared
        .rpc(
            "terminal.run",
            json!({
                "no_parent": true,
                "keep": !is_task,
                "rm": !is_task,
                "on": machine,
                "argv": [],
                "line": line,
                "cwd": cwd,
                "env": {},
                "labels": { LABEL_KITTY_SESSION: name },
                "size": Value::Null,
            }),
        )
        .await?;
    shared.events.borrow_mut().apply_local_created(&created);
    let addr = created
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let title: String = line
        .map(|s| s.chars().take(40).collect())
        .unwrap_or_default();
    let new_tab = make_single_tab_value(&addr, &title);

    let cached_snap = shared
        .detached_cache
        .borrow()
        .get(machine, Instant::now())
        .and_then(|m| m.get(name))
        .cloned()
        .or_else(|| {
            shared
                .mirror
                .borrow()
                .cached_sessions(machine)
                .and_then(|s| s.get(name))
                .map(|v| rewrite_snapshot_addresses(v, machine, true))
        });
    let existing = match cached_snap {
        Some(v) => v,
        None => op_store_get(shared, machine, name)
            .await
            .unwrap_or(Value::Null),
    };
    let mut tabs: Vec<Value> = existing
        .get("tabs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if tabs.is_empty()
        && let Ok(listing) = current_listing(shared).await
    {
        let terms = listing_terms_by_addr(Some(&listing));
        let mut prior: Vec<String> = terms
            .iter()
            .filter(|(a, info)| {
                a.as_str() != addr
                    && addr_machine(a) == machine
                    && term_is_restorable(info)
                    && term_session_name(a, &terms).as_deref() == Some(name)
            })
            .map(|(a, _)| a.clone())
            .collect();
        prior.sort();
        if !prior.is_empty() {
            let wins: Vec<Value> = prior
                .iter()
                .map(|a| json!({"hc_id": a, "kitty_window_id": 0}))
                .collect();
            tabs.push(json!({
                "title": "",
                "layout": "splits",
                "enabled_layouts": ["splits", "stack"],
                "layout_state": Value::Null,
                "active_hc_id": prior[0],
                "windows": wins,
            }));
        }
    }
    tabs.push(new_tab);
    let updated = json!({
        "active_tab_index": tabs.len().saturating_sub(1),
        "tabs": tabs,
        "updated_ms": now_epoch_ms(),
    });
    enqueue_background_save(shared, machine, name, &updated);
    Ok(json!({ "address": addr }))
}

async fn fetch_sessions_doc(
    shared: &Shared,
    machine: Option<&str>,
) -> Result<Map<String, Value>, RpcError> {
    if !shared.mirror.borrow().is_busy(machine)
        && let Some(cached) = shared.mirror.borrow().cached_sessions(machine).cloned()
    {
        return Ok(cached);
    }
    let gen_before = shared.mirror.borrow().invalidation_gen(machine);
    let doc = shared
        .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
        .await?;
    let (sessions, version) = parse_sessions_doc(&doc);
    if !shared.mirror.borrow().is_busy(machine) {
        shared
            .mirror
            .borrow_mut()
            .set_cached_doc(machine, sessions.clone(), version, gen_before);
    }
    Ok(sessions)
}

async fn op_store_get(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let sessions = fetch_sessions_doc(shared, machine).await?;
    Ok(sessions
        .get(name)
        .map(|s| rewrite_snapshot_addresses(s, machine, true))
        .unwrap_or(Value::Null))
}

async fn op_store_get_all(shared: &Shared, machine: Option<&str>) -> Result<Value, RpcError> {
    let sessions = fetch_sessions_doc(shared, machine).await?;
    let snaps = qualify_all_snapshots(&sessions, machine);
    Ok(serde_json::to_value(snaps).unwrap_or(json!({})))
}

async fn op_store_drop_sync(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let (tx, rx) = oneshot::channel();
    let key = norm_machine_key(machine);
    shared
        .detached_cache
        .borrow_mut()
        .remove(key.as_deref(), name);
    let start = shared
        .mirror
        .borrow_mut()
        .enqueue_drop(key.as_deref(), name, Some(tx));
    if start {
        spawn_mirror_flush(Rc::clone(shared), key);
    }
    rx.await
        .unwrap_or_else(|_| Err(RpcError::connection("mirror flush cancelled")))
}

async fn current_listing(shared: &Rc<Shared>) -> Result<Value, RpcError> {
    if shared.events.borrow().is_seeded() {
        if !shared.events.borrow().machines_loaded() {
            refresh_machines_now(shared).await;
        }
        return Ok(shared.events.borrow().live_listing());
    }
    shared.rpc("terminal.list", json!({"all": true})).await
}

async fn op_store_rename(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    old_name: &str,
    new_name: &str,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let clean_new = validate_session_name(new_name).map_err(RpcError::value)?;
    if clean_new == old_name {
        return Ok(Value::String(clean_new));
    }
    let new_disp = display_session(machine, &clean_new);
    if open_sessions.iter().any(|s| s == &new_disp) {
        return Err(RpcError::value(format!(
            "Session {new_disp:?} already exists."
        )));
    }

    let listing = current_listing(shared).await?;
    let terms = listing_terms_by_addr(Some(&listing));
    if !session_addresses(machine, &clean_new, &terms).is_empty() {
        return Err(RpcError::value(format!(
            "Session {new_disp:?} already exists."
        )));
    }
    let addrs = session_addresses(machine, old_name, &terms);

    let doc_fut = shared.mutate_sessions_doc(machine, |sessions| {
        if let Some(moved) = sessions.remove(old_name) {
            sessions.insert(clean_new.clone(), moved);
            true
        } else {
            false
        }
    });
    let label_futs = join_all(addrs.iter().map(|addr| {
        let new_label = clean_new.clone();
        async move {
            let res = shared
                .rpc(
                    "terminal.label",
                    json!({
                        "terminal": addr,
                        "labels": { LABEL_KITTY_SESSION: new_label },
                    }),
                )
                .await;
            if res.is_ok() {
                shared
                    .events
                    .borrow_mut()
                    .apply_local_session_label(addr, &new_label);
            }
            res
        }
    }));

    let (doc_res, label_results) = tokio::join!(doc_fut, label_futs);
    doc_res?;
    for res in label_results {
        res?;
    }
    notify_ui_dirty(shared, true);
    Ok(Value::String(clean_new))
}

async fn op_store_delete(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let (snap_res, listing_res) =
        tokio::join!(op_store_get(shared, machine, name), current_listing(shared));
    let snap = snap_res?;
    let listing = listing_res?;
    let terms = listing_terms_by_addr(Some(&listing));

    let mut handled = HashSet::new();
    let mut to_remove: Vec<(String, bool)> = Vec::new();
    for addr in session_addresses(machine, name, &terms) {
        let is_live = terms
            .get(&addr)
            .and_then(|t| t.get("state"))
            .and_then(Value::as_str)
            == Some("live");
        to_remove.push((addr.clone(), is_live));
        handled.insert(addr);
    }
    if let Some(tabs) = snap.get("tabs").and_then(Value::as_array) {
        for tab in tabs {
            if let Some(wins) = tab.get("windows").and_then(Value::as_array) {
                for w in wins {
                    if let Some(hc) = w
                        .get("hc_id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        && handled.insert(hc.to_owned())
                    {
                        to_remove.push((hc.to_owned(), false));
                    }
                }
            }
        }
    }

    let remove_futs = join_all(to_remove.iter().map(|(addr, is_live)| async move {
        if *is_live {
            op_terminal_kill(shared, addr).await
        } else {
            op_terminal_rm(shared, addr).await
        }
    }));
    let drop_fut = op_store_drop_sync(shared, machine, name);
    let (remove_results, drop_res) = tokio::join!(remove_futs, drop_fut);
    for res in remove_results {
        res?;
    }
    drop_res?;
    notify_ui_dirty(shared, true);
    Ok(Value::Null)
}

async fn fetch_qualified_snaps_with_cap(
    shared: &Shared,
    machine: Option<String>,
    remote_cap: Option<Duration>,
) -> (Option<String>, HashMap<String, Value>) {
    if let Some(sessions) = shared.mirror.borrow().cached_sessions(machine.as_deref()) {
        return (
            machine.clone(),
            qualify_all_snapshots(sessions, machine.as_deref()),
        );
    }
    if let Some(snaps) = shared
        .detached_cache
        .borrow()
        .get(machine.as_deref(), Instant::now())
        .cloned()
    {
        return (machine, snaps);
    }
    let gen_before = shared.mirror.borrow().invalidation_gen(machine.as_deref());
    let rpc_fut = shared.rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}));
    let fetched = match (machine.as_ref(), remote_cap) {
        (Some(_), Some(cap)) => match timeout(cap, rpc_fut).await {
            Ok(res) => res,
            Err(_) => Err(RpcError::timeout("remote doc.get startup cap exceeded")),
        },
        _ => rpc_fut.await,
    };
    let snaps = match fetched {
        Ok(doc_val) => {
            let (sessions, version) = parse_sessions_doc(&doc_val);
            let qualified = qualify_all_snapshots(&sessions, machine.as_deref());
            shared.mirror.borrow_mut().set_cached_doc(
                machine.as_deref(),
                sessions,
                version,
                gen_before,
            );
            shared.detached_cache.borrow_mut().put(
                machine.as_deref(),
                qualified.clone(),
                Instant::now(),
            );
            qualified
        }
        Err(_) => shared
            .detached_cache
            .borrow()
            .get_stale(machine.as_deref())
            .cloned()
            .unwrap_or_default(),
    };
    (machine, snaps)
}

async fn op_lookup_machine(shared: &Rc<Shared>, name: &str) -> Result<Value, RpcError> {
    if name.is_empty() {
        return Ok(Value::Null);
    }
    if !shared.events.borrow().machines_loaded() {
        refresh_machines_now(shared).await;
    }
    Ok(shared
        .events
        .borrow()
        .machine(name)
        .cloned()
        .unwrap_or(Value::Null))
}

async fn op_terminal_info(
    shared: &Shared,
    addr: &str,
    fallback_title: &str,
) -> Result<Value, RpcError> {
    if addr.is_empty() {
        return Ok(Value::Null);
    }
    let term = if let Some(t) = shared.events.borrow().terminal(addr).cloned() {
        Some(t)
    } else {
        shared
            .transport
            .call(
                "terminal.get",
                json!({"terminal": addr}),
                Duration::from_secs(2),
            )
            .await
            .ok()
    };
    let Some(t) = term else {
        return Ok(Value::Null);
    };
    let (default_title, initial_title) = term_window_titles(Some(&t), fallback_title);
    Ok(json!({
        "terminal": t,
        "is_task": term_is_task(&t),
        "cwd": term_cwd(&t),
        "default_title": default_title,
        "initial_title": initial_title,
    }))
}

async fn op_is_stream_loss(
    shared: &Shared,
    machine: Option<&str>,
    addr: &str,
) -> Result<Value, RpcError> {
    let norm_m = machine.filter(|s| !s.is_empty());
    if let Some(ans) = shared
        .events
        .borrow_mut()
        .is_stream_loss(norm_m, addr, Instant::now())
    {
        return Ok(Value::Bool(ans));
    }
    if let Some(m) = norm_m {
        return match shared.rpc("terminal.list", json!({"all": true})).await {
            Ok(listing) => {
                let machines = listing_machine_states(Some(&listing));
                if machines.get(m).map(String::as_str) != Some("connected") {
                    return Ok(Value::Bool(true));
                }
                let terms = listing_terms_by_addr(Some(&listing));
                Ok(Value::Bool(
                    terms.get(addr).is_some_and(|t| term_is_lost(t)),
                ))
            }
            Err(_) => Ok(Value::Bool(true)),
        };
    }
    match shared
        .transport
        .call(
            "terminal.get",
            json!({"terminal": addr}),
            Duration::from_secs(2),
        )
        .await
    {
        Ok(term) => Ok(Value::Bool(term_is_lost(&term))),
        Err(err) if err.class == "rpc" => Ok(Value::Bool(false)),
        Err(_) => Ok(Value::Bool(true)),
    }
}

async fn op_pick_new_session_key(
    shared: &Shared,
    machine: Option<&str>,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let listing = if shared.events.borrow().is_seeded() {
        Some(shared.events.borrow().live_listing())
    } else {
        shared.rpc("terminal.list", json!({"all": true})).await.ok()
    };
    let terms = listing_terms_by_addr(listing.as_ref());
    let norm_m = norm_machine_key(machine);
    let name = pick_new_session_name(norm_m.as_deref(), open_sessions, &terms);
    let disp = display_session(norm_m.as_deref(), &name);
    Ok(json!({
        "machine": norm_m,
        "name": name,
        "session": disp,
    }))
}

async fn op_plan_host_replacement(
    shared: &Rc<Shared>,
    closing_session: Option<&str>,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let listing = current_listing(shared).await?;
    let picked = pick_host_replacement(closing_session, open_sessions, &listing);
    Ok(json!({"session": picked}))
}

async fn op_plan_open_session(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let norm_m = norm_machine_key(machine);
    let (listing_res, doc_res) = tokio::join!(
        current_listing(shared),
        fetch_sessions_doc(shared, norm_m.as_deref()),
    );
    let listing = listing_res?;
    let sessions_doc = doc_res.unwrap_or_default();
    let snapshot = sessions_doc
        .get(name)
        .map(|s| rewrite_snapshot_addresses(s, norm_m.as_deref(), true));
    let terms = listing_terms_by_addr(Some(&listing));
    let plan = build_session_plan(norm_m.as_deref(), name, snapshot.as_ref(), &terms);
    if plan.pane_count > 0 {
        return Ok(serde_json::to_value(plan).unwrap_or(Value::Null));
    }
    let created = shared
        .rpc(
            "terminal.run",
            json!({
                "no_parent": true,
                "keep": true,
                "rm": true,
                "on": norm_m,
                "argv": [],
                "line": Value::Null,
                "cwd": Value::Null,
                "env": {},
                "labels": { LABEL_KITTY_SESSION: name },
                "size": Value::Null,
            }),
        )
        .await?;
    shared.events.borrow_mut().apply_local_created(&created);
    notify_ui_dirty(shared, true);
    let plan = single_created_session_plan(norm_m.as_deref(), name, &created);
    Ok(serde_json::to_value(plan).unwrap_or(Value::Null))
}

async fn op_claim_startup(shared: &Rc<Shared>) -> Result<Value, RpcError> {
    let listing = match current_listing(shared).await {
        Ok(l) => l,
        Err(_) => return Ok(Value::Null),
    };
    if !shared.events.borrow().machines_loaded() {
        let machines = extract_machines(&listing);
        if !machines.is_empty() {
            shared.mirror.borrow_mut().observe_machines(&machines);
            shared.events.borrow_mut().set_machines(machines);
        }
    }
    let candidates = collect_startup_candidates(&listing);
    if candidates.is_empty() {
        return Ok(Value::Null);
    }
    let unique_machines: Vec<Option<String>> = candidates
        .keys()
        .map(|k| k.machine.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let fetched = join_all(
        unique_machines
            .into_iter()
            .map(|m| fetch_qualified_snaps_with_cap(shared, m, Some(STARTUP_REMOTE_DOC_TIMEOUT))),
    )
    .await;
    let snaps_by_machine: HashMap<Option<String>, HashMap<String, Value>> =
        fetched.into_iter().collect();
    let Some(best) = rank_best_startup_candidate(&candidates, &snaps_by_machine) else {
        return Ok(Value::Null);
    };
    let best_snap = snaps_by_machine
        .get(&best.machine)
        .and_then(|m| m.get(&best.name));
    let terms = listing_terms_by_addr(Some(&listing));
    let plan = build_session_plan(best.machine.as_deref(), &best.name, best_snap, &terms);
    match classify_startup_plan(plan) {
        Some(claim) => Ok(serde_json::to_value(claim).unwrap_or(Value::Null)),
        None => Ok(Value::Null),
    }
}

async fn op_build_hub_snapshot(
    shared: &Rc<Shared>,
    open_sessions: HashSet<String>,
    win_by_hc_id: HashMap<String, OpenWinInfo>,
    open_snaps: HashMap<String, Value>,
) -> Result<Value, RpcError> {
    let listing = match current_listing(shared).await {
        Ok(l) => l,
        Err(err) => {
            let err_str = format!("hc: {}", err.display_message());
            let session_tabs = build_session_tabs(&open_snaps, None);
            let snap = build_status_snapshot(
                &open_sessions,
                &win_by_hc_id,
                None,
                session_tabs,
                err_str,
                None,
                None,
            );
            let counts = snapshot_counts(&snap);
            let snapshot_json = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_owned());
            return Ok(json!({"snapshot_json": snapshot_json, "counts": counts}));
        }
    };

    let terms_by_addr = listing_terms_by_addr(Some(&listing));
    let machine_states = listing_machine_states(Some(&listing));

    let mut detached_machines: Vec<Option<String>> = Vec::new();
    let mut seen_m: HashSet<Option<String>> = HashSet::new();
    for (addr, info) in &terms_by_addr {
        if !term_is_restorable(info) {
            continue;
        }
        if let Some(sname) = term_session_name(addr, &terms_by_addr) {
            let m = addr_machine(addr).map(str::to_owned);
            let disp = display_session(m.as_deref(), &sname);
            if !open_snaps.contains_key(&disp) && seen_m.insert(m.clone()) {
                let connected = m.as_deref().is_none_or(|name| {
                    machine_states
                        .get(name)
                        .map(String::as_str)
                        .unwrap_or("connected")
                        == "connected"
                });
                if connected {
                    detached_machines.push(m);
                }
            }
        }
    }

    let mut all_snaps = open_snaps;
    let fetched = join_all(
        detached_machines
            .into_iter()
            .map(|m| fetch_qualified_snaps_with_cap(shared, m, None)),
    )
    .await;
    for (m, snaps) in fetched {
        for (name, snap) in snaps {
            let disp = display_session(m.as_deref(), &name);
            all_snaps.entry(disp).or_insert(snap);
        }
    }

    let restorable: HashSet<String> = terms_by_addr
        .iter()
        .filter(|(_, info)| term_is_restorable(info))
        .map(|(addr, _)| addr.clone())
        .collect();
    let session_tabs = build_session_tabs(&all_snaps, Some(&restorable));
    let ev = shared.events.borrow();
    let snap = build_status_snapshot(
        &open_sessions,
        &win_by_hc_id,
        Some(&listing),
        session_tabs,
        String::new(),
        Some(ev.status_since_map()),
        Some(ev.seen_watermarks()),
    );
    drop(ev);
    let counts = snapshot_counts(&snap);
    let snapshot_json = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_owned());
    Ok(json!({"snapshot_json": snapshot_json, "counts": counts}))
}

fn build_session_tabs(
    all_snaps: &HashMap<String, Value>,
    live_hc_ids: Option<&HashSet<String>>,
) -> HashMap<String, Vec<TabInfo>> {
    let mut out = HashMap::new();
    for (sname, snap) in all_snaps {
        let Some(raw_tabs) = snap.get("tabs").and_then(Value::as_array) else {
            continue;
        };
        let tabs: Vec<TabInfo> = raw_tabs
            .iter()
            .filter_map(|t| tab_info_from_snap(t, live_hc_ids))
            .collect();
        if !tabs.is_empty() {
            out.insert(sname.clone(), tabs);
        }
    }
    out
}

async fn execute_op(shared: Rc<Shared>, req: BossRequest) -> Result<Value, RpcError> {
    match req.op.as_str() {
        "rpc" => {
            let method = req.method;
            let params = if req.params.is_null() {
                json!({})
            } else {
                req.params
            };
            let dur = req
                .timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_CALL_TIMEOUT);
            let res = shared.transport.call(&method, params.clone(), dur).await;
            if let Ok(ref val) = res {
                match method.as_str() {
                    "terminal.run" => {
                        shared.events.borrow_mut().apply_local_created(val);
                        notify_ui_dirty(&shared, true);
                    }
                    "machine.list" => {
                        apply_machines(&shared, extract_machines(val));
                    }
                    "machine.rm" => {
                        if let Some(m) = params
                            .get("machine")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            shared.events.borrow_mut().apply_local_machine_removed(m);
                            shared.mirror.borrow_mut().invalidate(Some(m));
                            shared.detached_cache.borrow_mut().invalidate(Some(m));
                            notify_ui_dirty(&shared, true);
                        }
                        spawn_refresh_machines(Rc::clone(&shared));
                    }
                    "machine.rename" => {
                        let old = params.get("machine").and_then(Value::as_str).unwrap_or("");
                        let new = val
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| params.get("new_name").and_then(Value::as_str))
                            .unwrap_or("");
                        if !old.is_empty() && !new.is_empty() {
                            shared
                                .events
                                .borrow_mut()
                                .apply_local_machine_renamed(old, new);
                            shared.mirror.borrow_mut().invalidate(Some(old));
                            shared.mirror.borrow_mut().invalidate(Some(new));
                            shared.detached_cache.borrow_mut().invalidate(Some(old));
                            shared.detached_cache.borrow_mut().invalidate(Some(new));
                            notify_ui_dirty(&shared, true);
                        }
                        spawn_refresh_machines(Rc::clone(&shared));
                    }
                    "machine.add" => {
                        refresh_machines_now(&shared).await;
                    }
                    m if m.starts_with("machine.") => {
                        spawn_refresh_machines(Rc::clone(&shared));
                    }
                    _ => {}
                }
            }
            res
        }
        "terminal_kill" => {
            let r = op_terminal_kill(&shared, &req.terminal).await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "terminal_kill_many" => {
            let r = op_terminal_kill_many(&shared, &req.terminals).await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "terminal_rm" => {
            let r = op_terminal_rm(&shared, &req.terminal).await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "create_session" => {
            let r = op_create_session(
                &shared,
                req.machine.as_deref(),
                &req.name,
                &req.open_sessions,
            )
            .await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "spawn_detached_tab" => {
            let r = op_spawn_detached_tab(
                &shared,
                req.machine.as_deref(),
                &req.name,
                req.line.as_deref(),
                req.cwd.as_deref(),
            )
            .await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "lookup_machine" => {
            let target = if !req.name.is_empty() {
                req.name.as_str()
            } else {
                req.machine.as_deref().unwrap_or("")
            };
            op_lookup_machine(&shared, target).await
        }
        "terminal_info" => {
            let addr = if !req.addr.is_empty() {
                req.addr.as_str()
            } else {
                req.terminal.as_str()
            };
            op_terminal_info(&shared, addr, &req.session).await
        }
        "is_stream_loss" => {
            let addr = if !req.addr.is_empty() {
                req.addr.as_str()
            } else {
                req.terminal.as_str()
            };
            op_is_stream_loss(&shared, req.machine.as_deref(), addr).await
        }
        "pick_new_session_key" => {
            op_pick_new_session_key(&shared, req.machine.as_deref(), &req.open_sessions).await
        }
        "plan_host_replacement" => {
            let closing = if !req.session.is_empty() {
                Some(req.session.as_str())
            } else {
                None
            };
            op_plan_host_replacement(&shared, closing, &req.open_sessions).await
        }
        "plan_open_session" => {
            op_plan_open_session(&shared, req.machine.as_deref(), &req.name).await
        }
        "claim_startup" => op_claim_startup(&shared).await,
        "store_get_snapshot" => op_store_get(&shared, req.machine.as_deref(), &req.name).await,
        "store_get_all_snapshots" => op_store_get_all(&shared, req.machine.as_deref()).await,
        "store_rename" => {
            op_store_rename(
                &shared,
                req.machine.as_deref(),
                &req.old_name,
                &req.new_name,
                &req.open_sessions,
            )
            .await
        }
        "store_delete" => op_store_delete(&shared, req.machine.as_deref(), &req.name).await,
        "build_hub_snapshot" => {
            op_build_hub_snapshot(
                &shared,
                req.open_sessions.into_iter().collect(),
                req.win_by_hc_id,
                req.open_snaps,
            )
            .await
        }
        "put_files" => put_files(&shared.transport, &req.addr, &req.paths, req.unlink_after).await,
        other => Err(RpcError::value(format!("Unknown daemon op {other:?}"))),
    }
}

fn stop_active_peek(shared: &Shared) {
    let old_stream = {
        let mut p = shared.peek.borrow_mut();
        if let Some(h) = p.flush_task.take() {
            h.abort();
        }
        if let Some(h) = p.fallback_task.take() {
            h.abort();
        }
        p.buf.clear();
        p.active = false;
        let id = p.stream_id;
        p.stream_id = p.stream_id.wrapping_add(1);
        id
    };
    if old_stream > 0 {
        shared.transport.peek_stop(old_stream);
    }
}

fn flush_peek_buf(shared: &Shared) {
    let (addr, bytes) = {
        let mut p = shared.peek.borrow_mut();
        if let Some(h) = p.flush_task.take() {
            h.abort();
        }
        if !p.active || p.buf.is_empty() {
            p.buf.clear();
            return;
        }
        p.first_sent = true;
        (p.addr.clone(), std::mem::take(&mut p.buf))
    };
    let _ = shared.out_tx.send(json!({
        "event": "peek",
        "hc_id": addr,
        "op": "data",
        "data_b64": B64.encode(&bytes),
    }));
}

fn normalize_crlf(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / 16);
    let mut prev_cr = false;
    for b in text.bytes() {
        if b == b'\n' && !prev_cr {
            out.push(b'\r');
        }
        out.push(b);
        prev_cr = b == b'\r';
    }
    out
}

fn extract_read_text(val: &Value) -> String {
    for key in ["output", "text", "data"] {
        if let Some(s) = val.get(key).and_then(Value::as_str) {
            return s.to_owned();
        }
    }
    if let Some(arr) = val.get("lines").and_then(Value::as_array) {
        let lines: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
        return lines.join("\n");
    }
    val.as_str().unwrap_or("").to_owned()
}

fn handle_peek_stream_event(shared: &Rc<Shared>, ev: PeekStreamEvent) {
    match ev {
        PeekStreamEvent::Opened {
            stream_id,
            addr,
            cols,
            rows,
            interactive,
        } => {
            {
                let mut p = shared.peek.borrow_mut();
                if !p.active || p.stream_id != stream_id {
                    return;
                }
                p.cols = cols;
                p.rows = rows;
                p.first_sent = false;
                p.buf.clear();
            }
            let _ = shared.out_tx.send(json!({
                "event": "peek",
                "hc_id": addr,
                "op": "reset",
                "cols": cols,
                "rows": rows,
                "interactive": interactive,
            }));
        }
        PeekStreamEvent::Data { stream_id, bytes } => {
            let flush_now = {
                let mut p = shared.peek.borrow_mut();
                if !p.active || p.stream_id != stream_id {
                    return;
                }
                p.buf.extend_from_slice(&bytes);
                !p.first_sent || p.buf.len() >= PEEK_FLUSH_BYTES
            };
            if flush_now {
                flush_peek_buf(shared);
            } else {
                let mut p = shared.peek.borrow_mut();
                if p.flush_task.is_none() {
                    let shared_clone = Rc::clone(shared);
                    p.flush_task = Some(tokio::task::spawn_local(async move {
                        sleep(PEEK_FLUSH_INTERVAL).await;
                        shared_clone.peek.borrow_mut().flush_task = None;
                        flush_peek_buf(&shared_clone);
                    }));
                }
            }
        }
        PeekStreamEvent::Resize {
            stream_id,
            cols,
            rows,
        } => {
            let addr = {
                let p = shared.peek.borrow();
                if !p.active || p.stream_id != stream_id {
                    return;
                }
                p.addr.clone()
            };
            flush_peek_buf(shared);
            {
                let mut p = shared.peek.borrow_mut();
                p.cols = cols;
                p.rows = rows;
            }
            let _ = shared.out_tx.send(json!({
                "event": "peek",
                "hc_id": addr,
                "op": "resize",
                "cols": cols,
                "rows": rows,
            }));
        }
        PeekStreamEvent::Closed { stream_id, reason } => {
            let addr = {
                let p = shared.peek.borrow();
                if !p.active || p.stream_id != stream_id {
                    return;
                }
                p.addr.clone()
            };
            flush_peek_buf(shared);
            shared.peek.borrow_mut().active = false;
            let _ = shared.out_tx.send(json!({
                "event": "peek",
                "hc_id": addr,
                "op": "closed",
                "reason": reason,
                "finished": false,
            }));
        }
        PeekStreamEvent::AttachFailed {
            stream_id,
            addr,
            error,
        } => {
            let (cols, rows, history) = {
                let p = shared.peek.borrow();
                if !p.active || p.stream_id != stream_id {
                    return;
                }
                (p.cols, p.rows, p.history)
            };
            if error.class == "rpc" && error.kind == "finished" {
                let shared_clone = Rc::clone(shared);
                let addr_clone = addr.clone();
                let handle = tokio::task::spawn_local(async move {
                    let res = shared_clone
                        .rpc(
                            "terminal.read",
                            json!({"terminal": addr_clone, "lines": history}),
                        )
                        .await;
                    let still_same = {
                        let mut p = shared_clone.peek.borrow_mut();
                        p.fallback_task = None;
                        p.active && p.stream_id == stream_id
                    };
                    if !still_same {
                        return;
                    }
                    shared_clone.peek.borrow_mut().active = false;
                    match res {
                        Ok(val) => {
                            let text = extract_read_text(&val);
                            let bytes = normalize_crlf(&text);
                            let _ = shared_clone.out_tx.send(json!({
                                "event": "peek",
                                "hc_id": addr_clone,
                                "op": "reset",
                                "cols": cols,
                                "rows": rows,
                                "interactive": false,
                            }));
                            if !bytes.is_empty() {
                                let _ = shared_clone.out_tx.send(json!({
                                    "event": "peek",
                                    "hc_id": addr_clone,
                                    "op": "data",
                                    "data_b64": B64.encode(&bytes),
                                }));
                            }
                            let _ = shared_clone.out_tx.send(json!({
                                "event": "peek",
                                "hc_id": addr_clone,
                                "op": "closed",
                                "reason": "finished",
                                "finished": true,
                            }));
                        }
                        Err(read_err) => {
                            let _ = shared_clone.out_tx.send(json!({
                                "event": "peek",
                                "hc_id": addr_clone,
                                "op": "error",
                                "message": read_err.display_message(),
                            }));
                        }
                    }
                });
                shared.peek.borrow_mut().fallback_task = Some(handle);
            } else {
                shared.peek.borrow_mut().active = false;
                let _ = shared.out_tx.send(json!({
                    "event": "peek",
                    "hc_id": addr,
                    "op": "error",
                    "message": error.display_message(),
                }));
            }
        }
    }
}

fn dispatch_line(shared: &Rc<Shared>, line: &str) {
    if line.is_empty() {
        return;
    }
    let req: BossRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            shared.send_log(format!("daemon invalid request JSON: {e}"));
            return;
        }
    };

    match req.op.as_str() {
        "sync_kitty_windows" => {
            let next = KittyWindowState {
                initialized: true,
                open_sessions: req.open_sessions.into_iter().collect(),
                win_by_hc_id: req.win_by_hc_id,
                open_snaps: req.open_snaps,
                hub_visible: req.hub_visible,
                has_bars: req.has_bars,
            };
            let wants_live = next.hub_visible || next.has_bars;
            let changed = {
                let mut cur = shared.kitty_state.borrow_mut();
                let diff = *cur != next;
                *cur = next;
                diff
            };
            if req.force_push || req.shown {
                schedule_snapshot_push(shared, true, req.shown, req.view, req.target_wid);
            } else if changed && wants_live {
                schedule_snapshot_push(shared, false, false, None, None);
            }
            return;
        }
        "peek_start" => {
            let addr = if !req.addr.is_empty() {
                req.addr
            } else {
                req.terminal
            };
            if addr.is_empty() {
                return;
            }
            let history = req
                .params
                .get("history")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0)
                .unwrap_or(PEEK_DEFAULT_HISTORY);
            let (cols, rows, use_size_control) = {
                let ev = shared.events.borrow();
                let (c, r) = ev.terminal_size(&addr).unwrap_or((80, 24));
                (c, r, ev.supports_feature("size_control"))
            };
            stop_active_peek(shared);
            let stream_id = {
                let mut p = shared.peek.borrow_mut();
                p.stream_id = p.stream_id.wrapping_add(1).max(1);
                p.active = true;
                p.addr = addr.clone();
                p.cols = cols;
                p.rows = rows;
                p.history = history;
                p.first_sent = false;
                p.buf.clear();
                p.stream_id
            };
            shared
                .transport
                .peek_start(stream_id, addr, cols, rows, history, use_size_control);
            return;
        }
        "peek_input" => {
            if let Some(b64) = req.params.get("data_b64").and_then(Value::as_str)
                && let Ok(raw) = B64.decode(b64)
                && !raw.is_empty()
            {
                let (active, stream_id) = {
                    let p = shared.peek.borrow();
                    (p.active, p.stream_id)
                };
                if active {
                    shared.transport.peek_input(stream_id, Bytes::from(raw));
                }
            }
            return;
        }
        "peek_stop" => {
            stop_active_peek(shared);
            return;
        }
        "invalidate_detached_cache" => {
            if req.all {
                shared.mirror.borrow_mut().invalidate_all();
                shared.detached_cache.borrow_mut().invalidate_all();
            } else {
                shared
                    .mirror
                    .borrow_mut()
                    .invalidate(req.machine.as_deref());
                shared
                    .detached_cache
                    .borrow_mut()
                    .invalidate(req.machine.as_deref());
            }
            return;
        }
        "set_pending_recovery" => {
            shared.events.borrow_mut().pending_recovery = req.pending;
            return;
        }
        "mark_seen" => {
            let bumped = shared.events.borrow_mut().mark_seen(&req.addr);
            if let Some(ms) = bumped {
                shared.transport.call_fire_and_forget(
                    "terminal.label",
                    json!({
                        "terminal": req.addr,
                        "labels": { LABEL_HERDR_SEEN: ms.to_string() },
                    }),
                );
                notify_ui_dirty(shared, true);
            }
            if let Some(boss_id) = req.id {
                shared.send_reply(boss_id, Ok(json!(bumped)));
            }
            return;
        }
        "cancel" => {
            if let Some(target) = req.target_id.or(req.id)
                && let Some(handle) = shared.in_flight.borrow_mut().remove(&target)
            {
                handle.abort();
            }
            return;
        }
        "store_save_snapshot" => {
            let key = norm_machine_key(req.machine.as_deref());
            let (tx, maybe_rx) = match req.id {
                Some(_) => {
                    let (tx, rx) = oneshot::channel();
                    (Some(tx), Some(rx))
                }
                None => (None, None),
            };
            let start = shared.mirror.borrow_mut().enqueue_save(
                key.as_deref(),
                &req.name,
                &req.snapshot,
                req.touch,
                tx,
            );
            if start {
                spawn_mirror_flush(Rc::clone(shared), key);
            }
            if let (Some(boss_id), Some(rx)) = (req.id, maybe_rx) {
                let op_timeout = req
                    .timeout_ms
                    .map(Duration::from_millis)
                    .unwrap_or(DEFAULT_CALL_TIMEOUT);
                let shared_clone = Rc::clone(shared);
                let handle = tokio::task::spawn_local(async move {
                    let res = match timeout(op_timeout, rx).await {
                        Ok(Ok(r)) => r,
                        Ok(Err(_)) => Err(RpcError::connection("mirror flush cancelled")),
                        Err(_) => Err(RpcError::timeout(
                            "herdr daemon store_save_snapshot timed out",
                        )),
                    };
                    shared_clone.in_flight.borrow_mut().remove(&boss_id);
                    shared_clone.send_reply(boss_id, res);
                });
                shared.in_flight.borrow_mut().insert(boss_id, handle);
            }
            return;
        }
        "store_drop_snapshot" => {
            let key = norm_machine_key(req.machine.as_deref());
            shared
                .detached_cache
                .borrow_mut()
                .remove(key.as_deref(), &req.name);
            let (tx, maybe_rx) = match req.id {
                Some(_) => {
                    let (tx, rx) = oneshot::channel();
                    (Some(tx), Some(rx))
                }
                None => (None, None),
            };
            let start = shared
                .mirror
                .borrow_mut()
                .enqueue_drop(key.as_deref(), &req.name, tx);
            if start {
                spawn_mirror_flush(Rc::clone(shared), key);
            }
            if let (Some(boss_id), Some(rx)) = (req.id, maybe_rx) {
                let op_timeout = req
                    .timeout_ms
                    .map(Duration::from_millis)
                    .unwrap_or(DEFAULT_CALL_TIMEOUT);
                let shared_clone = Rc::clone(shared);
                let handle = tokio::task::spawn_local(async move {
                    let res = match timeout(op_timeout, rx).await {
                        Ok(Ok(r)) => r,
                        Ok(Err(_)) => Err(RpcError::connection("mirror flush cancelled")),
                        Err(_) => Err(RpcError::timeout(
                            "herdr daemon store_drop_snapshot timed out",
                        )),
                    };
                    shared_clone.in_flight.borrow_mut().remove(&boss_id);
                    shared_clone.send_reply(boss_id, res);
                });
                shared.in_flight.borrow_mut().insert(boss_id, handle);
            }
            return;
        }
        _ => {}
    }

    let Some(boss_id) = req.id else {
        return;
    };

    if req.op == "event_state" {
        let mut ev = shared.events.borrow_mut();
        let seeded = ev.is_seeded();
        let session = ev.session_for_addr(&req.addr).map(str::to_owned);
        let lost_or_restarted = ev.is_lost_or_restarted(&req.addr, Instant::now());
        let cwd = ev.terminal_cwd(&req.addr);
        shared.send_reply(
            boss_id,
            Ok(json!({
                "seeded": seeded,
                "session": session,
                "lost_or_restarted": lost_or_restarted,
                "cwd": cwd,
            })),
        );
        return;
    }

    let default_timeout = if req.op == "put_files" {
        PUT_FILE_TIMEOUT.saturating_mul(req.paths.len().max(1) as u32)
    } else {
        DEFAULT_CALL_TIMEOUT
    };
    let op_timeout = req
        .timeout_ms
        .map(Duration::from_millis)
        .unwrap_or(default_timeout);
    let op_name = req.op.clone();
    let shared_clone = Rc::clone(shared);

    let handle = tokio::task::spawn_local(async move {
        let res = match timeout(op_timeout, execute_op(Rc::clone(&shared_clone), req)).await {
            Ok(r) => r,
            Err(_) => Err(RpcError::timeout(format!(
                "herdr daemon {op_name} timed out"
            ))),
        };
        shared_clone.in_flight.borrow_mut().remove(&boss_id);
        shared_clone.send_reply(boss_id, res);
    });
    shared.in_flight.borrow_mut().insert(boss_id, handle);
}

async fn run_event_processor(
    shared: Rc<Shared>,
    mut ev_rx: mpsc::UnboundedReceiver<TransportEvent>,
) {
    while let Some(ev) = ev_rx.recv().await {
        match ev {
            TransportEvent::Log(msg) => shared.send_log(msg),
            TransportEvent::Peek(peek_ev) => handle_peek_stream_event(&shared, peek_ev),
            TransportEvent::Connected {
                hello,
                is_reconnect,
            } => {
                shared.events.borrow_mut().set_hello(&hello);
                if is_reconnect {
                    shared.mirror.borrow_mut().invalidate_all();
                    shared.detached_cache.borrow_mut().invalidate_all();
                }
                spawn_refresh_machines(Rc::clone(&shared));
            }
            TransportEvent::Event { msg, is_reconnect } => {
                let actions =
                    shared
                        .events
                        .borrow_mut()
                        .handle_message(&msg, is_reconnect, Instant::now());
                for action in actions {
                    match action {
                        EventAction::Bell(addr) => {
                            let _ = shared.out_tx.send(json!({"event": "bell", "addr": addr}));
                        }
                        EventAction::Restarted(addr) => {
                            let _ = shared
                                .out_tx
                                .send(json!({"event": "restarted", "addr": addr}));
                        }
                        EventAction::Resync => {
                            let _ = shared.out_tx.send(json!({"event": "resync"}));
                        }
                        EventAction::UiDirty { bar } => {
                            notify_ui_dirty(&shared, bar);
                        }
                        EventAction::DocChanged {
                            name,
                            machine,
                            version,
                        } => {
                            if name == SESSIONS_DOC
                                && shared
                                    .mirror
                                    .borrow_mut()
                                    .on_doc_changed(machine.as_deref(), version)
                            {
                                shared
                                    .detached_cache
                                    .borrow_mut()
                                    .invalidate(machine.as_deref());
                                notify_ui_dirty(&shared, false);
                            }
                        }
                        EventAction::DocsMissed => {
                            shared.mirror.borrow_mut().invalidate_all();
                            shared.detached_cache.borrow_mut().invalidate_all();
                        }
                        EventAction::RefreshMachines => {
                            spawn_refresh_machines(Rc::clone(&shared));
                        }
                        EventAction::AutoLabel { addr, session } => {
                            shared.transport.call_fire_and_forget(
                                "terminal.label",
                                json!({
                                    "terminal": addr,
                                    "labels": { LABEL_KITTY_SESSION: session },
                                }),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn append_ndjson(buf: &mut Vec<u8>, msg: &Value) {
    let start = buf.len();
    if serde_json::to_writer(&mut *buf, msg).is_ok() {
        buf.push(b'\n');
    } else {
        buf.truncate(start);
    }
}

async fn run_stdout_writer<W: AsyncWrite + Unpin>(
    mut out_rx: mpsc::UnboundedReceiver<Value>,
    mut writer: W,
    mut notify_stream: Option<UnixStream>,
) {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut wake_off: usize = 0;

    while let Some(first) = out_rx.recv().await {
        buf.clear();
        append_ndjson(&mut buf, &first);
        while let Ok(next) = out_rx.try_recv() {
            append_ndjson(&mut buf, &next);
        }
        if buf.is_empty() {
            continue;
        }
        if writer.write_all(&buf).await.is_err() || writer.flush().await.is_err() {
            break;
        }
        if let Some(stream) = notify_stream.as_ref() {
            let slice = &BOSS_WAKE_FRAME[wake_off..];
            match stream.try_write(slice) {
                Ok(0) => {
                    notify_stream = None;
                    wake_off = 0;
                }
                Ok(n) if n >= slice.len() => {
                    wake_off = 0;
                }
                Ok(n) => {
                    wake_off += n;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => {
                    notify_stream = None;
                    wake_off = 0;
                }
            }
        }
    }
}

pub fn run(socket_path: Option<PathBuf>, notify_sock: Option<PathBuf>) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = LocalSet::new();

    rt.block_on(local.run_until(async move {
        let notify_stream = match notify_sock {
            Some(path) => UnixStream::connect(&path).await.ok(),
            None => None,
        };

        let (out_tx, out_rx) = mpsc::unbounded_channel::<Value>();
        let writer_handle = tokio::task::spawn_local(run_stdout_writer(
            out_rx,
            tokio::io::stdout(),
            notify_stream,
        ));

        let (transport, ev_rx) = spawn_transport(socket_path, true);
        let shared = Rc::new(Shared {
            transport,
            events: RefCell::new(EventTracker::default()),
            mirror: RefCell::new(MirrorSync::default()),
            detached_cache: RefCell::new(DetachedSnapsCache::default()),
            kitty_state: RefCell::new(KittyWindowState::default()),
            snap_push: RefCell::new(SnapshotPushState::default()),
            peek: RefCell::new(PeekRelayState::default()),
            out_tx,
            in_flight: RefCell::new(HashMap::new()),
            flush_tasks: RefCell::new(HashMap::new()),
        });

        let ev_handle = tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            dispatch_line(&shared, &line);
        }

        // Shutdown cleanly on stdin EOF.
        ev_handle.abort();
        stop_active_peek(&shared);
        {
            let mut sp = shared.snap_push.borrow_mut();
            if let Some(h) = sp.cooldown_task.take() {
                h.abort();
            }
            if let Some(h) = sp.push_task.take() {
                h.abort();
            }
        }
        for (_, h) in shared.in_flight.borrow_mut().drain() {
            h.abort();
        }
        for (_, h) in shared.flush_tasks.borrow_mut().drain() {
            h.abort();
        }
        drop(shared);
        let _ = writer_handle.await;
        Ok(())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::transport::{
        Frame, FrameCodec, KIND_CLOSE, KIND_DATA, KIND_FACTS, KIND_RESIZE, KIND_SIZE_CONTROL,
    };
    use futures_util::{SinkExt, StreamExt};
    use std::cell::Cell;
    use std::fs;
    use tempfile::tempdir;
    use tokio::io::AsyncReadExt;
    use tokio::net::UnixListener;
    use tokio_util::codec::{Framed, FramedParts};

    async fn next_matching(
        rx: &mut mpsc::UnboundedReceiver<Value>,
        pred: impl Fn(&Value) -> bool,
    ) -> Value {
        timeout(Duration::from_secs(3), async {
            while let Some(v) = rx.recv().await {
                if pred(&v) {
                    return v;
                }
            }
            panic!("outbox closed before matching message arrived");
        })
        .await
        .expect("timed out waiting for daemon message")
    }

    #[test]
    fn stdout_writer_batches_ndjson_and_emits_single_boss_wake_frame() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let wake_path = td.path().join("wake.sock");
            let listener = UnixListener::bind(&wake_path).unwrap();

            let (client_res, server_res) =
                tokio::join!(UnixStream::connect(&wake_path), listener.accept());
            let notify_client = client_res.unwrap();
            let (mut notify_server, _) = server_res.unwrap();

            let (out_tx, out_rx) = mpsc::unbounded_channel();
            let (mut stdout_rx, stdout_tx) = tokio::io::duplex(4096);

            let writer =
                tokio::task::spawn_local(run_stdout_writer(out_rx, stdout_tx, Some(notify_client)));

            // Queue 3 messages before yielding so writer drains them in a single batch.
            out_tx.send(json!({"id": 1, "ok": true})).unwrap();
            out_tx.send(json!({"id": 2, "ok": true})).unwrap();
            out_tx
                .send(json!({"event": "ui_dirty", "bar": true}))
                .unwrap();
            drop(out_tx);

            writer.await.unwrap();

            let mut out_bytes = Vec::new();
            stdout_rx.read_to_end(&mut out_bytes).await.unwrap();
            let lines: Vec<&str> = std::str::from_utf8(&out_bytes).unwrap().lines().collect();
            assert_eq!(lines.len(), 3);
            assert_eq!(serde_json::from_str::<Value>(lines[0]).unwrap()["id"], 1);
            assert_eq!(
                serde_json::from_str::<Value>(lines[2]).unwrap()["bar"],
                true
            );

            let mut wake_bytes = Vec::new();
            notify_server.read_to_end(&mut wake_bytes).await.unwrap();
            assert_eq!(wake_bytes, BOSS_WAKE_FRAME);
        }));
    }

    #[test]
    fn stdout_writer_drops_broken_notify_socket_and_keeps_flushing() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let wake_path = td.path().join("wake_eof.sock");
            let listener = UnixListener::bind(&wake_path).unwrap();

            let (client_res, server_res) =
                tokio::join!(UnixStream::connect(&wake_path), listener.accept());
            let notify_client = client_res.unwrap();
            let (notify_server, _) = server_res.unwrap();
            // Immediately close peer so try_write hits EPIPE/ECONNRESET.
            drop(notify_server);

            let (out_tx, out_rx) = mpsc::unbounded_channel();
            let (mut stdout_rx, stdout_tx) = tokio::io::duplex(4096);

            let writer =
                tokio::task::spawn_local(run_stdout_writer(out_rx, stdout_tx, Some(notify_client)));

            out_tx.send(json!({"id": 10, "ok": true})).unwrap();
            tokio::task::yield_now().await;
            out_tx.send(json!({"id": 11, "ok": true})).unwrap();
            drop(out_tx);

            writer.await.unwrap();

            let mut out_bytes = Vec::new();
            stdout_rx.read_to_end(&mut out_bytes).await.unwrap();
            let lines: Vec<&str> = std::str::from_utf8(&out_bytes).unwrap().lines().collect();
            assert_eq!(lines.len(), 2);
            assert_eq!(serde_json::from_str::<Value>(lines[0]).unwrap()["id"], 10);
            assert_eq!(serde_json::from_str::<Value>(lines[1]).unwrap()["id"], 11);
        }));
    }

    #[test]
    fn end_to_end_live_mirror_zero_list_rpc_mirror_sync_mark_seen_and_put_files() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let sock_path = td.path().join("hc.sock");
            let listener = UnixListener::bind(&sock_path).unwrap();

            let terminal_list_calls = Rc::new(Cell::new(0usize));
            let doc_set_calls = Rc::new(Cell::new(0usize));
            let label_seen_calls = Rc::new(RefCell::new(Vec::<(String, Value)>::new()));
            let put_calls = Rc::new(RefCell::new(Vec::<(String, String, String)>::new()));

            let tl_srv = Rc::clone(&terminal_list_calls);
            let ds_srv = Rc::clone(&doc_set_calls);
            let ls_srv = Rc::clone(&label_seen_calls);
            let put_srv = Rc::clone(&put_calls);

            let server = tokio::task::spawn_local(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut hello_line = String::new();
                reader.read_line(&mut hello_line).await.unwrap();
                let hello: Value = serde_json::from_str(&hello_line).unwrap();
                assert_eq!(hello["method"], "hello");
                reader
                    .get_mut()
                    .write_all(
                        br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true,"core":{"id":"core-1","name":"laptop"}}}"#,
                    )
                    .await
                    .unwrap();
                reader.get_mut().write_all(b"\n").await.unwrap();

                let leftover = reader.buffer().to_vec();
                let mut parts = FramedParts::new(reader.into_inner(), FrameCodec);
                parts.read_buf.extend_from_slice(&leftover);
                let mut framed = Framed::from_parts(parts);

                let mut doc_version: i64 = 1;
                let mut doc_val: Value = json!({
                    "_unknown_key": {"keep": true},
                    "detached": {
                        "active_tab_index": 0,
                        "tabs": [{
                            "title": "editor",
                            "layout": "splits",
                            "enabled_layouts": ["splits", "stack"],
                            "layout_state": null,
                            "active_hc_id": "t2",
                            "windows": [{"hc_id": "t2", "kitty_window_id": 10}]
                        }]
                    }
                });
                let mut conflict_once = true;

                while let Some(Ok(frame)) = framed.next().await {
                    if frame.channel != 0 || frame.kind != KIND_DATA {
                        continue;
                    }
                    let req: Value = serde_json::from_slice(&frame.payload).unwrap();
                    let id = req["id"].as_u64().unwrap();
                    let method = req["method"].as_str().unwrap();
                    let params = &req["params"];

                    if method == "events.subscribe" {
                        let r = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "channel": 7,
                                "seq": 10,
                                "terminals": [
                                    {
                                        "address": "t1",
                                        "state": "live",
                                        "pid": 123,
                                        "rm": true,
                                        "cwd": "/tmp/work",
                                        "argv": ["nvim"],
                                        "labels": {"kitty_session": "dev"}
                                    },
                                    {
                                        "address": "t2",
                                        "state": "live",
                                        "pid": 456,
                                        "rm": true,
                                        "cwd": "/tmp/other",
                                        "argv": ["fish"],
                                        "parent": "core-1/t0",
                                        "labels": {"kitty_session": "detached"}
                                    }
                                ]
                            }
                        });
                        framed
                            .send(Frame {
                                channel: 0,
                                kind: KIND_DATA,
                                payload: Bytes::from(serde_json::to_vec(&r).unwrap()),
                            })
                            .await
                            .unwrap();
                        let ev = json!({
                            "jsonrpc": "2.0",
                            "method": "event",
                            "params": {
                                "seq": 11,
                                "type": "status",
                                "terminal": "t1",
                                "data": {
                                    "status": {"state": "blocked", "app": "claude", "title": "Need approval"},
                                    "status_ms": 5000
                                }
                            }
                        });
                        let mut line = serde_json::to_vec(&ev).unwrap();
                        line.push(b'\n');
                        framed
                            .send(Frame {
                                channel: 7,
                                kind: KIND_DATA,
                                payload: Bytes::from(line),
                            })
                            .await
                            .unwrap();
                        continue;
                    }

                    let reply = match method {
                        "machine.list" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "machines": [{
                                    "name": "vps",
                                    "id": "m-vps",
                                    "host": "vps.local",
                                    "state": "connected",
                                    "connected_since": 100
                                }]
                            }
                        }),
                        "terminal.list" => {
                            tl_srv.set(tl_srv.get() + 1);
                            json!({"jsonrpc": "2.0", "id": id, "result": {"machines": [], "terminals": []}})
                        }
                        "terminal.label" => {
                            ls_srv.borrow_mut().push((
                                params["terminal"].as_str().unwrap_or("").to_owned(),
                                params["labels"].clone(),
                            ));
                            json!({"jsonrpc": "2.0", "id": id, "result": {}})
                        }
                        "terminal.put" => {
                            let term = params["terminal"].as_str().unwrap().to_owned();
                            let name = params["name"].as_str().unwrap().to_owned();
                            let data = params["data"].as_str().unwrap().to_owned();
                            put_srv.borrow_mut().push((term, name.clone(), data));
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"path": format!("/tmp/remote put/{name}")}
                            })
                        }
                        "doc.get" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {"version": doc_version, "value": doc_val}
                        }),
                        "doc.set" => {
                            ds_srv.set(ds_srv.get() + 1);
                            if conflict_once {
                                conflict_once = false;
                                doc_version += 1;
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32000,
                                        "message": "version mismatch",
                                        "data": {"kind": "conflict", "hint": "retry"}
                                    }
                                })
                            } else {
                                assert_eq!(params["version"].as_i64(), Some(doc_version));
                                doc_version += 1;
                                doc_val = params["value"].clone();
                                // Verify unknown key preserved across CAS write!
                                assert_eq!(doc_val["_unknown_key"], json!({"keep": true}));
                                json!({"jsonrpc": "2.0", "id": id, "result": {"version": doc_version}})
                            }
                        }
                        _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                    };
                    framed
                        .send(Frame {
                            channel: 0,
                            kind: KIND_DATA,
                            payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                        })
                        .await
                        .unwrap();
                }
            });

            let (out_tx, mut out_rx) = mpsc::unbounded_channel();
            let (transport, ev_rx) = spawn_transport(Some(sock_path.clone()), false);
            let shared = Rc::new(Shared {
                transport,
                events: RefCell::new(EventTracker::default()),
                mirror: RefCell::new(MirrorSync::default()),
                detached_cache: RefCell::new(DetachedSnapsCache::default()),
                kitty_state: RefCell::new(KittyWindowState::default()),
                snap_push: RefCell::new(SnapshotPushState::default()),
                peek: RefCell::new(PeekRelayState::default()),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
                flush_tasks: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            // Wait for urgent bell event from status push
            let bell = next_matching(&mut out_rx, |v| v["event"] == "bell").await;
            assert_eq!(bell["addr"], "t1");

            // Instant in-memory event_state query includes seeded + cwd!
            dispatch_line(&shared, r#"{"id":1,"op":"event_state","addr":"t1"}"#);
            let ev_reply = next_matching(&mut out_rx, |v| v["id"] == 1).await;
            assert_eq!(ev_reply["result"]["seeded"], true);
            assert_eq!(ev_reply["result"]["session"], "dev");
            assert_eq!(ev_reply["result"]["lost_or_restarted"], false);
            assert_eq!(ev_reply["result"]["cwd"], "/tmp/work");

            // Build Hub snapshot straight from RAM: 0 terminal.list RPCs, pre-serialized snapshot_json!
            dispatch_line(
                &shared,
                r#"{"id":2,"op":"build_hub_snapshot","open_sessions":["dev"],"win_by_hc_id":{"t1":{"window_id":5,"tab_title":"code","window_title":"nvim","session":"dev"}},"open_snaps":{}}"#,
            );
            let snap_reply = next_matching(&mut out_rx, |v| v["id"] == 2).await;
            assert_eq!(snap_reply["ok"], true);
            assert_eq!(terminal_list_calls.get(), 0, "must perform 0 terminal.list RPCs");
            assert!(snap_reply["result"].get("snapshot").is_none());
            assert_eq!(snap_reply["result"]["counts"], json!([0, 1, 0, 0]));
            let parsed_snap: Value =
                serde_json::from_str(snap_reply["result"]["snapshot_json"].as_str().unwrap())
                    .unwrap();
            assert_eq!(parsed_snap["session_tabs"]["detached"][0]["title"], "editor");
            assert_eq!(parsed_snap["machines"], json!([["vps", "connected"]]));
            let t1_entry = parsed_snap["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["hc_id"] == "t1")
                .unwrap();
            assert_eq!(t1_entry["status_since_ms"], 5000);
            assert_eq!(t1_entry["unseen"], true);

            // RAM lookups & planning ops perform 0 terminal.list RPCs!
            dispatch_line(&shared, r#"{"id":10,"op":"lookup_machine","name":"vps"}"#);
            let m_reply = next_matching(&mut out_rx, |v| v["id"] == 10).await;
            assert_eq!(m_reply["result"]["host"], "vps.local");

            dispatch_line(&shared, r#"{"id":11,"op":"terminal_info","addr":"t1","session":"dev"}"#);
            let ti_reply = next_matching(&mut out_rx, |v| v["id"] == 11).await;
            assert_eq!(ti_reply["result"]["cwd"], "/tmp/work");
            assert_eq!(ti_reply["result"]["default_title"], "nvim");

            dispatch_line(&shared, r#"{"id":12,"op":"is_stream_loss","machine":null,"addr":"t1"}"#);
            let sl_reply = next_matching(&mut out_rx, |v| v["id"] == 12).await;
            assert_eq!(sl_reply["result"], false);

            dispatch_line(&shared, r#"{"id":13,"op":"plan_host_replacement","session":"dev","open_sessions":["dev"]}"#);
            let hr_reply = next_matching(&mut out_rx, |v| v["id"] == 13).await;
            assert_eq!(hr_reply["result"]["session"], "detached");

            dispatch_line(&shared, r#"{"id":14,"op":"plan_open_session","machine":null,"name":"detached"}"#);
            let po_reply = next_matching(&mut out_rx, |v| v["id"] == 14).await;
            assert_eq!(po_reply["result"]["pane_count"], 1);
            assert_eq!(po_reply["result"]["tabs"][0]["title"], "editor");
            assert_eq!(po_reply["result"]["tabs"][0]["panes"][0]["hc_id"], "t2");
            assert_eq!(terminal_list_calls.get(), 0, "planning/lookup ops must perform 0 terminal.list RPCs");

            // Fire-and-forget mark_seen clears unseen and triggers terminal.label + ui_dirty{bar:true}
            // (before sync_kitty_windows initializes 1-hop mode)
            dispatch_line(&shared, r#"{"op":"mark_seen","addr":"t1"}"#);
            let dirty = next_matching(&mut out_rx, |v| v["event"] == "ui_dirty" && v["bar"] == true).await;
            assert_eq!(dirty["bar"], true);

            // S2: sync_kitty_windows switches daemon to 1-hop hub_snapshot pushes!
            dispatch_line(
                &shared,
                r#"{"op":"sync_kitty_windows","open_sessions":["dev"],"win_by_hc_id":{"t1":{"window_id":5,"tab_title":"code","window_title":"nvim","session":"dev"}},"open_snaps":{},"hub_visible":true,"has_bars":true,"force_push":true,"shown":true,"view":"tree","target_wid":99}"#,
            );
            let pushed = next_matching(&mut out_rx, |v| v["event"] == "hub_snapshot").await;
            assert_eq!(pushed["shown"], true);
            assert_eq!(pushed["view"], "tree");
            assert_eq!(pushed["target_wid"], 99);
            assert_eq!(pushed["counts"], json!([0, 1, 0, 0]));
            let pushed_snap: Value =
                serde_json::from_str(pushed["snapshot_json"].as_str().unwrap()).unwrap();
            assert_eq!(pushed_snap["machines"], json!([["vps", "connected"]]));

            // Rapid coalesced MirrorSync saves: fire-and-forget + sync coalesce into ONE CAS write (with 1 conflict retry -> 2 doc.set total).
            dispatch_line(
                &shared,
                r#"{"op":"store_save_snapshot","machine":null,"name":"dev","snapshot":{"active_tab_index":0,"tabs":[{"title":"stale","layout":"splits","enabled_layouts":["splits"],"layout_state":null,"active_hc_id":"t1","windows":[{"hc_id":"t1","kitty_window_id":5}]}]},"touch":true}"#,
            );
            dispatch_line(
                &shared,
                r#"{"id":3,"op":"store_save_snapshot","machine":null,"name":"dev","snapshot":{"active_tab_index":0,"tabs":[{"title":"latest","layout":"splits","enabled_layouts":["splits"],"layout_state":null,"active_hc_id":"t1","windows":[{"hc_id":"t1","kitty_window_id":5}]}]},"touch":true}"#,
            );
            let save_reply = next_matching(&mut out_rx, |v| v["id"] == 3).await;
            assert_eq!(save_reply["ok"], true);
            assert_eq!(save_reply["result"], json!(true));
            assert_eq!(doc_set_calls.get(), 2, "1 conflict + 1 retry for coalesced batch");
            assert!(!label_seen_calls.borrow().is_empty());
            assert!(
                label_seen_calls.borrow()[0].1.get(LABEL_HERDR_SEEN).is_some(),
                "mark_seen must call terminal.label with herdr.seen"
            );

            // put_files: valid temp file (unlinked after) + refused directory.
            let ok_file = td.path().join("shot.png");
            fs::write(&ok_file, b"PNGDATA").unwrap();
            let dir_path = td.path().join("folder");
            fs::create_dir(&dir_path).unwrap();
            let put_req = json!({
                "id": 4,
                "op": "put_files",
                "addr": "vps/t1",
                "paths": [ok_file.to_string_lossy(), dir_path.to_string_lossy()],
                "unlink_after": true,
            });
            dispatch_line(&shared, &serde_json::to_string(&put_req).unwrap());
            let put_reply = next_matching(&mut out_rx, |v| v["id"] == 4).await;
            assert_eq!(put_reply["ok"], true);
            assert_eq!(
                put_reply["result"]["paths"],
                json!(["/tmp/remote put/shot.png"])
            );
            assert_eq!(
                put_reply["result"]["quoted"],
                "'/tmp/remote put/shot.png' "
            );
            assert_eq!(put_reply["result"]["refused"].as_array().unwrap().len(), 1);
            assert!(!ok_file.exists(), "unlink_after must delete uploaded temp file");
            assert_eq!(put_calls.borrow().len(), 1);
            assert_eq!(put_calls.borrow()[0].2, B64.encode(b"PNGDATA"));

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }

    #[test]
    fn claim_startup_caps_slow_remote_doc_at_250ms_and_picks_local_fast() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let sock_path = td.path().join("hc_startup.sock");
            let listener = UnixListener::bind(&sock_path).unwrap();

            let server = tokio::task::spawn_local(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut hello_line = String::new();
                reader.read_line(&mut hello_line).await.unwrap();
                reader
                    .get_mut()
                    .write_all(
                        br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true,"core":{"id":"c1","name":"local"}}}"#,
                    )
                    .await
                    .unwrap();
                reader.get_mut().write_all(b"\n").await.unwrap();

                let leftover = reader.buffer().to_vec();
                let mut parts = FramedParts::new(reader.into_inner(), FrameCodec);
                parts.read_buf.extend_from_slice(&leftover);
                let mut framed = Framed::from_parts(parts);

                while let Some(Ok(frame)) = framed.next().await {
                    if frame.channel != 0 || frame.kind != KIND_DATA {
                        continue;
                    }
                    let req: Value = serde_json::from_slice(&frame.payload).unwrap();
                    let id = req["id"].as_u64().unwrap();
                    let method = req["method"].as_str().unwrap();
                    let params = &req["params"];

                    let reply = match method {
                        "events.subscribe" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "channel": 7,
                                "seq": 1,
                                "terminals": [
                                    {"address": "t1", "state": "live", "pid": 10, "rm": true, "cwd": "/repo", "argv": ["zsh"], "created_ms": 100, "labels": {"kitty_session": "local-dev"}},
                                    {"address": "slow/t2", "state": "live", "pid": 20, "rm": true, "cwd": "/srv", "argv": ["bash"], "created_ms": 50, "labels": {"kitty_session": "remote-dev"}}
                                ]
                            }
                        }),
                        "machine.list" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "machines": [{"name": "slow", "state": "connected", "connected_since": 1}]
                            }
                        }),
                        "doc.get" => {
                            if params.get("on").and_then(Value::as_str) == Some("slow") {
                                // Intentionally never reply within startup cap!
                                continue;
                            }
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "version": 1,
                                    "value": {
                                        "local-dev": {
                                            "active_tab_index": 0,
                                            "updated_ms": 5000,
                                            "tabs": [{
                                                "title": "",
                                                "layout": "splits",
                                                "enabled_layouts": ["splits", "stack"],
                                                "layout_state": null,
                                                "active_hc_id": "t1",
                                                "windows": [{"hc_id": "t1", "kitty_window_id": 1}]
                                            }]
                                        }
                                    }
                                }
                            })
                        }
                        _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                    };
                    framed
                        .send(Frame {
                            channel: 0,
                            kind: KIND_DATA,
                            payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                        })
                        .await
                        .unwrap();
                }
            });

            let (out_tx, mut out_rx) = mpsc::unbounded_channel();
            let (transport, ev_rx) = spawn_transport(Some(sock_path.clone()), false);
            let shared = Rc::new(Shared {
                transport,
                events: RefCell::new(EventTracker::default()),
                mirror: RefCell::new(MirrorSync::default()),
                detached_cache: RefCell::new(DetachedSnapsCache::default()),
                kitty_state: RefCell::new(KittyWindowState::default()),
                snap_push: RefCell::new(SnapshotPushState::default()),
                peek: RefCell::new(PeekRelayState::default()),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
                flush_tasks: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            // Wait for seed + machine refresh.
            let _ = next_matching(&mut out_rx, |v| v["event"] == "ui_dirty").await;
            let started = Instant::now();
            dispatch_line(&shared, r#"{"id":99,"op":"claim_startup"}"#);
            let reply = next_matching(&mut out_rx, |v| v["id"] == 99).await;
            let elapsed = started.elapsed();

            assert!(
                elapsed < Duration::from_millis(700),
                "claim_startup must cap slow remote doc at 250ms, took {elapsed:?}"
            );
            assert_eq!(reply["ok"], true);
            assert_eq!(reply["result"]["kind"], "single");
            assert_eq!(reply["result"]["session"], "local-dev");
            assert_eq!(reply["result"]["pane"]["hc_id"], "t1");

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }

    #[test]
    fn multiplexed_zero_resize_peek_and_finished_read_fallback() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let sock_path = td.path().join("hc_peek.sock");
            let listener = UnixListener::bind(&sock_path).unwrap();

            let saw_resize = Rc::new(Cell::new(false));
            let saw_facts = Rc::new(RefCell::new(Vec::<Value>::new()));
            let saw_input = Rc::new(RefCell::new(Vec::<Vec<u8>>::new()));
            let saw_close = Rc::new(Cell::new(false));
            let attach_params = Rc::new(RefCell::new(Vec::<Value>::new()));

            let sr_srv = Rc::clone(&saw_resize);
            let sf_srv = Rc::clone(&saw_facts);
            let si_srv = Rc::clone(&saw_input);
            let sc_srv = Rc::clone(&saw_close);
            let ap_srv = Rc::clone(&attach_params);

            let server = tokio::task::spawn_local(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut hello_line = String::new();
                reader.read_line(&mut hello_line).await.unwrap();
                reader
                    .get_mut()
                    .write_all(
                        br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true,"features":["size_control","resize_notifications"],"core":{"id":"c1","name":"local"}}}"#,
                    )
                    .await
                    .unwrap();
                reader.get_mut().write_all(b"\n").await.unwrap();

                let leftover = reader.buffer().to_vec();
                let mut parts = FramedParts::new(reader.into_inner(), FrameCodec);
                parts.read_buf.extend_from_slice(&leftover);
                let mut framed = Framed::from_parts(parts);

                while let Some(Ok(frame)) = framed.next().await {
                    if frame.channel == 12 {
                        match frame.kind {
                            KIND_RESIZE => sr_srv.set(true),
                            KIND_FACTS => {
                                if let Ok(v) = serde_json::from_slice::<Value>(&frame.payload) {
                                    sf_srv.borrow_mut().push(v);
                                }
                            }
                            KIND_DATA => si_srv.borrow_mut().push(frame.payload.to_vec()),
                            KIND_CLOSE => sc_srv.set(true),
                            _ => {}
                        }
                        continue;
                    }
                    if frame.channel != 0 || frame.kind != KIND_DATA {
                        continue;
                    }
                    let req: Value = serde_json::from_slice(&frame.payload).unwrap();
                    let id = req["id"].as_u64().unwrap();
                    let method = req["method"].as_str().unwrap();
                    let params = &req["params"];

                    match method {
                        "events.subscribe" => {
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "channel": 7,
                                    "seq": 1,
                                    "terminals": [
                                        {"address": "t_live", "state": "live", "pid": 10, "rm": true, "cols": 132, "rows": 42, "labels": {"kitty_session": "dev"}},
                                        {"address": "t_done", "state": "finished", "rm": false, "exit_code": 0, "cols": 100, "rows": 30, "labels": {"kitty_session": "dev"}}
                                    ]
                                }
                            });
                            framed
                                .send(Frame {
                                    channel: 0,
                                    kind: KIND_DATA,
                                    payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                                })
                                .await
                                .unwrap();
                        }
                        "machine.list" => {
                            let reply = json!({"jsonrpc": "2.0", "id": id, "result": {"machines": []}});
                            framed
                                .send(Frame {
                                    channel: 0,
                                    kind: KIND_DATA,
                                    payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                                })
                                .await
                                .unwrap();
                        }
                        "terminal.attach" => {
                            ap_srv.borrow_mut().push(params.clone());
                            if params["terminal"] == "t_live" {
                                // Send attach reply with channel 12, then DATA + SIZE_CONTROL!
                                let reply = json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {"channel": 12, "cols": 132, "rows": 42}
                                });
                                framed
                                    .send(Frame {
                                        channel: 0,
                                        kind: KIND_DATA,
                                        payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                                    })
                                    .await
                                    .unwrap();
                                framed
                                    .send(Frame {
                                        channel: 12,
                                        kind: KIND_DATA,
                                        payload: Bytes::from_static(b"\x1b[32mhello peek\x1b[0m\r\n"),
                                    })
                                    .await
                                    .unwrap();
                                // Server notifies leader resized to 140x50.
                                let mut sc_payload = Vec::with_capacity(5);
                                sc_payload.extend_from_slice(&140u16.to_le_bytes());
                                sc_payload.extend_from_slice(&50u16.to_le_bytes());
                                sc_payload.push(0u8);
                                framed
                                    .send(Frame {
                                        channel: 12,
                                        kind: KIND_SIZE_CONTROL,
                                        payload: Bytes::from(sc_payload),
                                    })
                                    .await
                                    .unwrap();
                            } else {
                                let reply = json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32000,
                                        "message": "terminal finished",
                                        "data": {"kind": "finished"}
                                    }
                                });
                                framed
                                    .send(Frame {
                                        channel: 0,
                                        kind: KIND_DATA,
                                        payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                                    })
                                    .await
                                    .unwrap();
                            }
                        }
                        "terminal.read" => {
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"output": "build ok\ndone\n"}
                            });
                            framed
                                .send(Frame {
                                    channel: 0,
                                    kind: KIND_DATA,
                                    payload: Bytes::from(serde_json::to_vec(&reply).unwrap()),
                                })
                                .await
                                .unwrap();
                        }
                        _ => {}
                    }
                }
            });

            let (out_tx, mut out_rx) = mpsc::unbounded_channel();
            let (transport, ev_rx) = spawn_transport(Some(sock_path.clone()), false);
            let shared = Rc::new(Shared {
                transport,
                events: RefCell::new(EventTracker::default()),
                mirror: RefCell::new(MirrorSync::default()),
                detached_cache: RefCell::new(DetachedSnapsCache::default()),
                kitty_state: RefCell::new(KittyWindowState::default()),
                snap_push: RefCell::new(SnapshotPushState::default()),
                peek: RefCell::new(PeekRelayState::default()),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
                flush_tasks: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            let _ = next_matching(&mut out_rx, |v| v["event"] == "ui_dirty").await;

            // 1. Live zero-resize peek on t_live (132x42, size_control+resumed).
            dispatch_line(
                &shared,
                r#"{"op":"peek_start","addr":"t_live","params":{"history":2000}}"#,
            );
            let reset =
                next_matching(&mut out_rx, |v| v["event"] == "peek" && v["op"] == "reset").await;
            assert_eq!(reset["hc_id"], "t_live");
            assert_eq!(reset["cols"], 132);
            assert_eq!(reset["rows"], 42);
            assert_eq!(reset["interactive"], true);

            let data =
                next_matching(&mut out_rx, |v| v["event"] == "peek" && v["op"] == "data").await;
            let raw = B64.decode(data["data_b64"].as_str().unwrap()).unwrap();
            assert_eq!(raw, b"\x1b[32mhello peek\x1b[0m\r\n");

            let rsz =
                next_matching(&mut out_rx, |v| v["event"] == "peek" && v["op"] == "resize").await;
            assert_eq!(rsz["cols"], 140);
            assert_eq!(rsz["rows"], 50);

            // Forward interactive keystroke on multiplexed channel (0 SIGWINCH).
            let inp = json!({"op": "peek_input", "params": {"data_b64": B64.encode(b"ls\r")}});
            dispatch_line(&shared, &serde_json::to_string(&inp).unwrap());
            // Stop peek -> sends KIND_CLOSE.
            sleep(Duration::from_millis(20)).await;
            dispatch_line(&shared, r#"{"op":"peek_stop"}"#);
            sleep(Duration::from_millis(20)).await;

            assert!(!saw_resize.get(), "Peek must NEVER send KIND_RESIZE (0 SIGWINCH)");
            assert_eq!(saw_facts.borrow().len(), 1);
            assert_eq!(saw_facts.borrow()[0]["size"], json!({"cols": 140, "rows": 50}));
            assert_eq!(saw_input.borrow().as_slice(), &[b"ls\r".to_vec()]);
            assert!(saw_close.get(), "peek_stop must send KIND_CLOSE");
            assert_eq!(attach_params.borrow()[0]["size_control"], true);
            assert_eq!(attach_params.borrow()[0]["resumed"], true);
            assert_eq!(attach_params.borrow()[0]["cols"], 132);
            assert_eq!(attach_params.borrow()[0]["rows"], 42);

            // 2. Finished task falls back cleanly to terminal.read with CRLF normalization!
            dispatch_line(
                &shared,
                r#"{"op":"peek_start","addr":"t_done","params":{"history":2000}}"#,
            );
            let done_reset = next_matching(&mut out_rx, |v| {
                v["event"] == "peek" && v["hc_id"] == "t_done" && v["op"] == "reset"
            })
            .await;
            assert_eq!(done_reset["interactive"], false);
            let done_data = next_matching(&mut out_rx, |v| {
                v["event"] == "peek" && v["hc_id"] == "t_done" && v["op"] == "data"
            })
            .await;
            let done_raw = B64.decode(done_data["data_b64"].as_str().unwrap()).unwrap();
            assert_eq!(done_raw, b"build ok\r\ndone\r\n");
            let done_closed = next_matching(&mut out_rx, |v| {
                v["event"] == "peek" && v["hc_id"] == "t_done" && v["op"] == "closed"
            })
            .await;
            assert_eq!(done_closed["finished"], true);

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }
}
