pub mod events;
pub mod put;
pub mod snapshot;
pub mod store;
pub mod transport;

use crate::daemon::events::{EventAction, EventTracker};
use crate::daemon::put::{MAX_PUT_BYTES, read_local_file_for_put};
use crate::daemon::snapshot::{
    OpenWinInfo, build_status_snapshot, snapshot_counts, tab_info_from_snap,
};
use crate::daemon::store::{
    CAS_RETRIES, DetachedSnapsCache, LABEL_KITTY_SESSION, SESSIONS_DOC, display_session,
    listing_machine_states, listing_terms_by_addr, parse_sessions_doc, qualify_all_snapshots,
    rewrite_snapshot_addresses, session_addresses, snapshot_layout_payload, term_is_restorable,
    term_session_name, validate_session_name,
};
use crate::daemon::transport::{
    DEFAULT_CALL_TIMEOUT, RpcError, TransportEvent, TransportHandle, spawn_transport,
};
use crate::protocol::{TabInfo, addr_machine};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, LocalSet};
use tokio::time::timeout;

const DEFAULT_PUT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Serialize)]
struct PutFileOutcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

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
    paths: Vec<String>,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    old_name: String,
    #[serde(default)]
    new_name: String,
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
    addr: String,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    target_id: Option<u64>,
}

struct Shared {
    transport: TransportHandle,
    events: RefCell<EventTracker>,
    detached_cache: RefCell<DetachedSnapsCache>,
    out_tx: mpsc::UnboundedSender<Value>,
    in_flight: RefCell<HashMap<u64, JoinHandle<()>>>,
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
            let doc = self
                .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
                .await?;
            let (mut sessions, version) = parse_sessions_doc(&doc);
            if !mutate(&mut sessions) {
                return Ok(false);
            }
            let doc_val = if sessions.is_empty() {
                Value::Null
            } else {
                Value::Object(sessions)
            };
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
                Ok(_) => {
                    self.detached_cache.borrow_mut().invalidate(machine);
                    return Ok(true);
                }
                Err(err)
                    if err.class == "rpc"
                        && err.kind == "conflict"
                        && attempt + 1 < CAS_RETRIES =>
                {
                    continue;
                }
                Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                    return Err(RpcError::runtime(format!(
                        "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                        machine.unwrap_or("local")
                    )));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
}

async fn op_terminal_rm(shared: &Shared, terminal: &str) -> Result<Value, RpcError> {
    match shared
        .rpc("terminal.rm", json!({"terminal": terminal}))
        .await
    {
        Ok(_) => Ok(Value::Null),
        Err(err) if err.class == "rpc" && matches!(err.kind.as_str(), "not_found" | "live") => {
            Ok(Value::Null)
        }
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
        Ok(_) => Ok(Value::Null),
        Err(err) if err.class == "rpc" && err.kind == "not_found" => Ok(Value::Null),
        Err(err) if err.class == "rpc" && err.kind == "finished" => {
            op_terminal_rm(shared, terminal).await
        }
        Err(err) => Err(err),
    }
}

async fn op_terminal_put_files(
    shared: &Shared,
    terminal: &str,
    paths: Vec<String>,
    budget: Duration,
) -> Result<Value, RpcError> {
    if terminal.is_empty() {
        return Err(RpcError::value(
            "terminal_put_files requires a terminal address",
        ));
    }
    let deadline = Instant::now() + budget;
    let mut results: Vec<PutFileOutcome> = Vec::with_capacity(paths.len());

    for local_path in paths {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            results.push(PutFileOutcome {
                path: None,
                error: Some("herdr RPC terminal.put timed out".to_owned()),
            });
            break;
        };
        if rem.is_zero() {
            results.push(PutFileOutcome {
                path: None,
                error: Some("herdr RPC terminal.put timed out".to_owned()),
            });
            break;
        }

        let path_buf = PathBuf::from(&local_path);
        let read_res = match tokio::task::spawn_blocking(move || {
            read_local_file_for_put(&path_buf, MAX_PUT_BYTES)
        })
        .await
        {
            Ok(r) => r,
            Err(e) => Err(format!("{local_path}: failed to read file: {e}")),
        };
        let (name, data) = match read_res {
            Ok(pair) => pair,
            Err(err) => {
                results.push(PutFileOutcome {
                    path: None,
                    error: Some(err),
                });
                continue;
            }
        };

        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            results.push(PutFileOutcome {
                path: None,
                error: Some(format!("{name}: herdr RPC terminal.put timed out")),
            });
            break;
        };
        // Leave a small margin before the outer op timeout so partial batch
        // successes are still returned to Boss if a later upload times out.
        let call_timeout = if rem > Duration::from_millis(200) {
            rem - Duration::from_millis(100)
        } else {
            rem.max(Duration::from_millis(1))
        };

        match shared
            .transport
            .call(
                "terminal.put",
                json!({
                    "terminal": terminal,
                    "name": name,
                    "data": data,
                }),
                call_timeout,
            )
            .await
        {
            Ok(val) => {
                let remote_path = val
                    .get("path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(path) = remote_path {
                    results.push(PutFileOutcome {
                        path: Some(path),
                        error: None,
                    });
                } else {
                    results.push(PutFileOutcome {
                        path: None,
                        error: Some(format!("{name}: herdr-core returned no path")),
                    });
                }
            }
            Err(err) => {
                let stop_batch = matches!(err.class, "timeout" | "connection");
                results.push(PutFileOutcome {
                    path: None,
                    error: Some(format!("{name}: {}", err.display_message())),
                });
                if stop_batch {
                    break;
                }
            }
        }
    }

    Ok(json!({ "results": results }))
}

async fn op_store_get(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let doc = shared
        .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
        .await?;
    let (sessions, _) = parse_sessions_doc(&doc);
    Ok(sessions
        .get(name)
        .map(|s| rewrite_snapshot_addresses(s, machine, true))
        .unwrap_or(Value::Null))
}

async fn op_store_get_all(shared: &Shared, machine: Option<&str>) -> Result<Value, RpcError> {
    let doc = shared
        .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
        .await?;
    let (sessions, _) = parse_sessions_doc(&doc);
    let snaps = qualify_all_snapshots(&sessions, machine);
    Ok(serde_json::to_value(snaps).unwrap_or(json!({})))
}

async fn op_store_save(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
    snapshot: &Value,
    touch: bool,
) -> Result<Value, RpcError> {
    let portable = rewrite_snapshot_addresses(snapshot, machine, false);
    let written = shared
        .mutate_sessions_doc(machine, |sessions| {
            if let Some(existing) = sessions.get(name) {
                if existing == &portable {
                    return false;
                }
                if !touch && snapshot_layout_payload(existing) == snapshot_layout_payload(&portable)
                {
                    return false;
                }
            }
            sessions.insert(name.to_owned(), portable.clone());
            true
        })
        .await?;
    Ok(Value::Bool(written))
}

async fn op_store_drop(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    shared
        .mutate_sessions_doc(machine, |sessions| sessions.remove(name).is_some())
        .await?;
    Ok(Value::Null)
}

async fn op_store_rename(
    shared: &Shared,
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

    let listing = shared.rpc("terminal.list", json!({"all": true})).await?;
    let terms = listing_terms_by_addr(Some(&listing));
    if !session_addresses(machine, &clean_new, &terms).is_empty() {
        return Err(RpcError::value(format!(
            "Session {new_disp:?} already exists."
        )));
    }
    let addrs = session_addresses(machine, old_name, &terms);

    shared
        .mutate_sessions_doc(machine, |sessions| {
            if let Some(moved) = sessions.remove(old_name) {
                sessions.insert(clean_new.clone(), moved);
                true
            } else {
                false
            }
        })
        .await?;

    for addr in addrs {
        shared
            .rpc(
                "terminal.label",
                json!({
                    "terminal": addr,
                    "labels": { LABEL_KITTY_SESSION: clean_new },
                }),
            )
            .await?;
    }
    Ok(Value::String(clean_new))
}

async fn op_store_delete(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let snap = op_store_get(shared, machine, name).await?;
    let listing = shared.rpc("terminal.list", json!({"all": true})).await?;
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

    for (addr, is_live) in to_remove {
        if is_live {
            op_terminal_kill(shared, &addr).await?;
        } else {
            op_terminal_rm(shared, &addr).await?;
        }
    }
    op_store_drop(shared, machine, name).await?;
    Ok(Value::Null)
}

async fn op_build_hub_snapshot(
    shared: &Shared,
    open_sessions: HashSet<String>,
    win_by_hc_id: HashMap<String, OpenWinInfo>,
    open_snaps: HashMap<String, Value>,
) -> Result<Value, RpcError> {
    let listing = match shared.rpc("terminal.list", json!({"all": true})).await {
        Ok(l) => l,
        Err(err) => {
            let err_str = format!("hc: {}", err.display_message());
            let session_tabs = build_session_tabs(&open_snaps, None);
            let snap =
                build_status_snapshot(&open_sessions, &win_by_hc_id, None, session_tabs, err_str);
            let counts = snapshot_counts(&snap);
            return Ok(json!({"snapshot": snap, "counts": counts}));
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
    for m in detached_machines {
        let cached = shared
            .detached_cache
            .borrow()
            .get(m.as_deref(), Instant::now())
            .cloned();
        let snaps = match cached {
            Some(s) => s,
            None => match shared
                .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": m}))
                .await
            {
                Ok(doc_val) => {
                    let (sessions, _) = parse_sessions_doc(&doc_val);
                    let qualified = qualify_all_snapshots(&sessions, m.as_deref());
                    shared.detached_cache.borrow_mut().put(
                        m.as_deref(),
                        qualified.clone(),
                        Instant::now(),
                    );
                    qualified
                }
                Err(_) => shared
                    .detached_cache
                    .borrow()
                    .get_stale(m.as_deref())
                    .cloned()
                    .unwrap_or_default(),
            },
        };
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
    let snap = build_status_snapshot(
        &open_sessions,
        &win_by_hc_id,
        Some(&listing),
        session_tabs,
        String::new(),
    );
    let counts = snapshot_counts(&snap);
    Ok(json!({"snapshot": snap, "counts": counts}))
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
            let params = if req.params.is_null() {
                json!({})
            } else {
                req.params
            };
            let dur = req
                .timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_CALL_TIMEOUT);
            shared.transport.call(&req.method, params, dur).await
        }
        "terminal_kill" => op_terminal_kill(&shared, &req.terminal).await,
        "terminal_rm" => op_terminal_rm(&shared, &req.terminal).await,
        "terminal_put_files" => {
            let dur = req
                .timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_PUT_TIMEOUT);
            op_terminal_put_files(&shared, &req.terminal, req.paths, dur).await
        }
        "store_get_snapshot" => op_store_get(&shared, req.machine.as_deref(), &req.name).await,
        "store_get_all_snapshots" => op_store_get_all(&shared, req.machine.as_deref()).await,
        "store_save_snapshot" => {
            op_store_save(
                &shared,
                req.machine.as_deref(),
                &req.name,
                &req.snapshot,
                req.touch,
            )
            .await
        }
        "store_drop_snapshot" => op_store_drop(&shared, req.machine.as_deref(), &req.name).await,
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
        other => Err(RpcError::value(format!("Unknown daemon op {other:?}"))),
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
        "invalidate_detached_cache" => {
            if req.all {
                shared.detached_cache.borrow_mut().invalidate_all();
            } else {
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
        "cancel" => {
            if let Some(target) = req.target_id.or(req.id)
                && let Some(handle) = shared.in_flight.borrow_mut().remove(&target)
            {
                handle.abort();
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
        let session = ev.session_for_addr(&req.addr).map(str::to_owned);
        let lost_or_restarted = ev.is_lost_or_restarted(&req.addr, Instant::now());
        shared.send_reply(
            boss_id,
            Ok(json!({
                "session": session,
                "lost_or_restarted": lost_or_restarted,
            })),
        );
        return;
    }

    let op_timeout = req
        .timeout_ms
        .map(Duration::from_millis)
        .unwrap_or_else(|| {
            if req.op == "terminal_put_files" {
                DEFAULT_PUT_TIMEOUT
            } else {
                DEFAULT_CALL_TIMEOUT
            }
        });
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
                            let _ = shared.out_tx.send(json!({"event": "ui_dirty", "bar": bar}));
                        }
                        EventAction::DocChanged { name, machine } => {
                            if name == SESSIONS_DOC {
                                shared
                                    .detached_cache
                                    .borrow_mut()
                                    .invalidate(machine.as_deref());
                            }
                        }
                        EventAction::DocsMissed => {
                            shared.detached_cache.borrow_mut().invalidate_all();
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

pub fn run(socket_path: Option<PathBuf>) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = LocalSet::new();

    rt.block_on(local.run_until(async move {
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
        let writer_handle = tokio::task::spawn_local(async move {
            let mut stdout = tokio::io::stdout();
            while let Some(msg) = out_rx.recv().await {
                if let Ok(mut line) = serde_json::to_vec(&msg) {
                    line.push(b'\n');
                    if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
                        break;
                    }
                }
            }
        });

        let (transport, ev_rx) = spawn_transport(socket_path, true);
        let shared = Rc::new(Shared {
            transport,
            events: RefCell::new(EventTracker::default()),
            detached_cache: RefCell::new(DetachedSnapsCache::default()),
            out_tx,
            in_flight: RefCell::new(HashMap::new()),
        });

        let ev_handle = tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            dispatch_line(&shared, &line);
        }

        // Shutdown cleanly on stdin EOF.
        ev_handle.abort();
        for (_, h) in shared.in_flight.borrow_mut().drain() {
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
    use crate::daemon::transport::{Frame, FrameCodec, KIND_DATA};
    use bytes::Bytes;
    use futures_util::{SinkExt, StreamExt};
    use tempfile::tempdir;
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
    fn end_to_end_framed_rpc_events_store_cas_and_snapshot() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let sock_path = td.path().join("hc.sock");
            let listener = UnixListener::bind(&sock_path).unwrap();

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
                        br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true}}"#,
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
                                "terminals": [{
                                    "address": "t1",
                                    "state": "live",
                                    "pid": 123,
                                    "rm": true,
                                    "labels": {"kitty_session": "dev"}
                                }]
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
                                "data": {"status": {"state": "blocked", "app": "claude"}}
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
                        "terminal.list" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "machines": [{"name": "vps", "state": "connected"}],
                                "terminals": [
                                    {
                                        "address": "t1",
                                        "state": "live",
                                        "pid": 123,
                                        "rm": true,
                                        "cwd": "/tmp/work",
                                        "argv": ["nvim"],
                                        "labels": {"kitty_session": "dev"},
                                        "status": {"state": "blocked", "app": "claude", "title": "Need approval"}
                                    },
                                    {
                                        "address": "t2",
                                        "state": "live",
                                        "pid": 456,
                                        "rm": true,
                                        "cwd": "/tmp/other",
                                        "argv": ["fish"],
                                        "labels": {"kitty_session": "detached"}
                                    }
                                ]
                            }
                        }),
                        "doc.get" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {"version": doc_version, "value": doc_val}
                        }),
                        "doc.set" => {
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
                detached_cache: RefCell::new(DetachedSnapsCache::default()),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            // Wait for urgent bell event from status push
            let bell = next_matching(&mut out_rx, |v| v["event"] == "bell").await;
            assert_eq!(bell["addr"], "t1");

            // Instant in-memory event_state query
            dispatch_line(&shared, r#"{"id":1,"op":"event_state","addr":"t1"}"#);
            let ev_reply = next_matching(&mut out_rx, |v| v["id"] == 1).await;
            assert_eq!(ev_reply["result"]["session"], "dev");
            assert_eq!(ev_reply["result"]["lost_or_restarted"], false);

            // Build Hub snapshot
            dispatch_line(
                &shared,
                r#"{"id":2,"op":"build_hub_snapshot","open_sessions":["dev"],"win_by_hc_id":{"t1":{"window_id":5,"tab_title":"code","window_title":"nvim","session":"dev"}},"open_snaps":{}}"#,
            );
            let snap_reply = next_matching(&mut out_rx, |v| v["id"] == 2).await;
            assert_eq!(snap_reply["ok"], true);
            assert_eq!(snap_reply["result"]["counts"], json!([0, 1, 0, 0]));
            assert_eq!(
                snap_reply["result"]["snapshot"]["session_tabs"]["detached"][0]["title"],
                "editor"
            );
            assert_eq!(
                snap_reply["result"]["snapshot"]["machines"],
                json!([["vps", "connected"]])
            );

            // Store save with CAS conflict retry
            dispatch_line(
                &shared,
                r#"{"id":3,"op":"store_save_snapshot","machine":null,"name":"dev","snapshot":{"active_tab_index":0,"tabs":[{"title":"t","layout":"splits","enabled_layouts":["splits","stack"],"layout_state":null,"active_hc_id":"t1","windows":[{"hc_id":"t1","kitty_window_id":5}]}]},"touch":true}"#,
            );
            let save_reply = next_matching(&mut out_rx, |v| v["id"] == 3).await;
            assert_eq!(save_reply["ok"], true);
            assert_eq!(save_reply["result"], json!(true));

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }

    #[test]
    fn terminal_put_files_uploads_files_and_reports_partial_errors() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = LocalSet::new();

        rt.block_on(local.run_until(async {
            let td = tempdir().unwrap();
            let sock_path = td.path().join("hc.sock");
            let listener = UnixListener::bind(&sock_path).unwrap();

            let file_a = td.path().join("a.txt");
            let file_b = td.path().join("b.bin");
            let file_reject = td.path().join("reject.txt");
            let file_nopath = td.path().join("nopath.txt");
            let sub_dir = td.path().join("folder");
            let file_missing = td.path().join("missing.txt");
            std::fs::write(&file_a, b"hello remote").unwrap();
            std::fs::write(&file_b, [0u8, 1, 255, 254]).unwrap();
            std::fs::write(&file_reject, b"nope").unwrap();
            std::fs::write(&file_nopath, b"empty path").unwrap();
            std::fs::create_dir(&sub_dir).unwrap();

            type UploadedFile = (String, String, Vec<u8>);
            let uploaded: Rc<RefCell<Vec<UploadedFile>>> = Rc::new(RefCell::new(Vec::new()));
            let uploaded_srv = Rc::clone(&uploaded);

            let server = tokio::task::spawn_local(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut hello_line = String::new();
                reader.read_line(&mut hello_line).await.unwrap();
                reader
                    .get_mut()
                    .write_all(
                        br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true}}"#,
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
                            "result": {"channel": 7, "seq": 1, "terminals": []}
                        }),
                        "terminal.put" => {
                            let terminal = params["terminal"].as_str().unwrap().to_owned();
                            let name = params["name"].as_str().unwrap().to_owned();
                            let raw = STANDARD.decode(params["data"].as_str().unwrap()).unwrap();
                            uploaded_srv
                                .borrow_mut()
                                .push((terminal, name.clone(), raw.clone()));
                            if name == "reject.txt" {
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": -32000,
                                        "message": "disk full",
                                        "data": {"kind": "io", "hint": "free space"}
                                    }
                                })
                            } else if name == "nopath.txt" {
                                json!({"jsonrpc": "2.0", "id": id, "result": {}})
                            } else {
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "path": format!("/tmp/remote/{name}"),
                                        "bytes": raw.len()
                                    }
                                })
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
                detached_cache: RefCell::new(DetachedSnapsCache::default()),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            // Empty terminal address rejected as value error
            dispatch_line(
                &shared,
                r#"{"id":10,"op":"terminal_put_files","terminal":"","paths":[]}"#,
            );
            let bad_reply = next_matching(&mut out_rx, |v| v["id"] == 10).await;
            assert_eq!(bad_reply["ok"], false);
            assert_eq!(bad_reply["error"]["class"], "value");

            // Batch upload with valid files, dir, missing file, RPC error, and empty-path reply
            let req = json!({
                "id": 11,
                "op": "terminal_put_files",
                "terminal": "vps/t9",
                "paths": [
                    file_a.to_str().unwrap(),
                    sub_dir.to_str().unwrap(),
                    file_reject.to_str().unwrap(),
                    file_nopath.to_str().unwrap(),
                    file_missing.to_str().unwrap(),
                    file_b.to_str().unwrap(),
                ],
                "timeout_ms": 10000,
            });
            dispatch_line(&shared, &req.to_string());
            let put_reply = next_matching(&mut out_rx, |v| v["id"] == 11).await;
            assert_eq!(put_reply["ok"], true);
            let results = put_reply["result"]["results"].as_array().unwrap();
            assert_eq!(results.len(), 6);
            assert_eq!(results[0]["path"], "/tmp/remote/a.txt");
            assert!(
                results[1]["error"]
                    .as_str()
                    .unwrap()
                    .contains("directories")
            );
            let reject_err = results[2]["error"].as_str().unwrap();
            assert!(reject_err.contains("reject.txt"), "{reject_err}");
            assert!(
                reject_err.contains("disk full (free space)"),
                "{reject_err}"
            );
            assert!(
                results[3]["error"]
                    .as_str()
                    .unwrap()
                    .contains("returned no path")
            );
            assert!(
                results[4]["error"]
                    .as_str()
                    .unwrap()
                    .contains("missing.txt")
            );
            assert_eq!(results[5]["path"], "/tmp/remote/b.bin");

            let seen = uploaded.borrow();
            assert_eq!(seen.len(), 4);
            assert_eq!(
                seen[0],
                (
                    "vps/t9".to_owned(),
                    "a.txt".to_owned(),
                    b"hello remote".to_vec()
                )
            );
            assert_eq!(
                seen[3],
                (
                    "vps/t9".to_owned(),
                    "b.bin".to_owned(),
                    vec![0u8, 1, 255, 254]
                )
            );

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }
}
