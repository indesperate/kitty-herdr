mod events;
mod get;
mod ops;
mod plan;
mod put;
mod snapshot;
mod store;
pub(crate) mod terminal;
mod transfer_common;
pub(crate) mod transport;

use crate::daemon::events::{EventAction, EventTracker};
use crate::daemon::ops::{build_hub_snapshot, execute_op};
use crate::daemon::snapshot::{OpenWinInfo, snapshot_counts, snapshot_pane_meta};
use crate::daemon::store::{
    CAS_RETRIES, DetachedSnapsCache, FlushBatch, LABEL_HERDR_SEEN, MirrorSync, SESSIONS_DOC,
    apply_batch, parse_sessions_doc, qualify_all_snapshots,
};
use crate::daemon::terminal::{TerminalRun, session_label_params};
use crate::daemon::transfer_common::SSH_TRANSFER_TIMEOUT;
use crate::daemon::transport::{
    DEFAULT_CALL_TIMEOUT, RpcError, TransportEvent, TransportHandle, spawn_transport,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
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
pub(super) const STARTUP_REMOTE_DOC_TIMEOUT: Duration = Duration::from_millis(250);
const SNAPSHOT_PUSH_COOLDOWN: Duration = Duration::from_millis(40);

/// Missing, null, and empty machine names all designate the local core.
fn deserialize_machine<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.filter(|m| !m.is_empty()))
}

#[derive(Debug, Deserialize)]
pub(super) struct BossRequest {
    #[serde(default)]
    pub(super) id: Option<u64>,
    pub(super) op: String,
    #[serde(default)]
    pub(super) timeout_ms: Option<u64>,
    #[serde(default)]
    pub(super) terminal: String,
    #[serde(default)]
    pub(super) terminals: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_machine")]
    pub(super) machine: Option<String>,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) session: String,
    #[serde(default)]
    pub(super) old_name: String,
    #[serde(default)]
    pub(super) new_name: String,
    #[serde(default)]
    pub(super) cwd: Option<String>,
    #[serde(default)]
    pub(super) argv: Vec<String>,
    #[serde(default)]
    pub(super) fallback_argv: Vec<String>,
    #[serde(default)]
    pub(super) cols: Option<u16>,
    #[serde(default)]
    pub(super) rows: Option<u16>,
    #[serde(default)]
    pub(super) keep: Option<bool>,
    #[serde(default)]
    pub(super) rm: Option<bool>,
    #[serde(default)]
    pub(super) dropped_panes: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub(super) dropped_sessions: Vec<String>,
    #[serde(default)]
    pub(super) snapshot: Value,
    #[serde(default)]
    pub(super) touch: bool,
    #[serde(default)]
    pub(super) open_sessions: Vec<String>,
    #[serde(default)]
    pub(super) win_by_hc_id: HashMap<String, OpenWinInfo>,
    #[serde(default)]
    pub(super) open_snaps: HashMap<String, Value>,
    #[serde(default)]
    pub(super) hub_visible: bool,
    #[serde(default)]
    pub(super) has_bars: bool,
    #[serde(default)]
    pub(super) force_push: bool,
    #[serde(default)]
    pub(super) shown: bool,
    #[serde(default)]
    pub(super) view: Option<String>,
    #[serde(default)]
    pub(super) target_wid: Option<i64>,
    #[serde(default)]
    pub(super) addr: String,
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) unlink_after: bool,
    #[serde(default)]
    pub(super) stage_only: bool,
    #[serde(default)]
    pub(super) pending: bool,
    #[serde(default)]
    pub(super) target_id: Option<u64>,
    #[serde(default)]
    pub(super) hidden: bool,
    #[serde(default)]
    pub(super) show_hidden: bool,
    #[serde(default)]
    pub(super) path: String,
    #[serde(default)]
    pub(super) dest: String,
    #[serde(default)]
    pub(super) open_temp: bool,
    #[serde(default)]
    pub(super) expected_kind: Option<String>,
    #[serde(default)]
    pub(super) expected_size: Option<u64>,
}

impl BossRequest {
    pub(super) fn timeout(&self) -> Duration {
        self.timeout_ms
            .map(Duration::from_millis)
            .unwrap_or_else(|| {
                if matches!(self.op.as_str(), "put_files" | "get_file") {
                    SSH_TRANSFER_TIMEOUT
                } else {
                    DEFAULT_CALL_TIMEOUT
                }
            })
    }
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

type PushedSnapshotSig = (String, [usize; 4], HashMap<String, [String; 3]>);

#[derive(Default)]
struct SnapshotPushState {
    in_flight: bool,
    pending: bool,
    cooldown_active: bool,
    trailing: bool,
    force: bool,
    shown: bool,
    view: Option<String>,
    target_wid: Option<i64>,
    last_pushed: Option<PushedSnapshotSig>,
    cooldown_task: Option<JoinHandle<()>>,
    push_task: Option<JoinHandle<()>>,
}

pub(super) struct Shared {
    pub(super) transport: TransportHandle,
    pub(super) events: RefCell<EventTracker>,
    pub(super) mirror: RefCell<MirrorSync>,
    pub(super) detached_cache: RefCell<DetachedSnapsCache>,
    kitty_state: RefCell<KittyWindowState>,
    snap_push: RefCell<SnapshotPushState>,
    pub(super) show_hidden: Cell<bool>,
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

    pub(super) fn send_event(&self, msg: Value) {
        let _ = self.out_tx.send(msg);
    }

    fn send_log(&self, msg: impl Into<String>) {
        let _ = self
            .out_tx
            .send(json!({"event": "log", "message": msg.into()}));
    }

    pub(super) async fn rpc(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.transport
            .call(method, params, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub(super) async fn run_terminal(
        &self,
        run: TerminalRun<'_>,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let created = self
            .transport
            .call("terminal.run", run.params(), timeout)
            .await?;
        self.events.borrow_mut().apply_local_created(&created);
        Ok(created)
    }

    pub(super) async fn set_terminal_session(
        &self,
        addr: &str,
        name: &str,
    ) -> Result<Value, RpcError> {
        let result = self
            .rpc("terminal.label", session_label_params(addr, name))
            .await?;
        self.events
            .borrow_mut()
            .apply_local_session_label(addr, name);
        Ok(result)
    }

    pub(super) async fn cas_update_sessions_doc<T, F>(
        &self,
        machine: Option<&str>,
        allow_busy_cache: bool,
        mut transform: F,
    ) -> Result<T, RpcError>
    where
        F: FnMut(Map<String, Value>) -> (Map<String, Value>, bool, T),
    {
        for attempt in 0..CAS_RETRIES {
            let cached = if allow_busy_cache || !self.mirror.borrow().is_busy(machine) {
                self.mirror.borrow().cached_doc(machine)
            } else {
                None
            };
            let (base_sessions, version, gen_before) = match cached {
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
            let (next_sessions, doc_changed, outcome) = transform(base_sessions);
            if !doc_changed {
                self.mirror.borrow_mut().set_cached_doc(
                    machine,
                    next_sessions,
                    version,
                    gen_before,
                );
                return Ok(outcome);
            }
            let doc_val = if next_sessions.is_empty() {
                Value::Null
            } else {
                Value::Object(next_sessions.clone())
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
                    let mut qualified = qualify_all_snapshots(&next_sessions, machine);
                    self.mirror
                        .borrow()
                        .apply_pending_to_qualified(machine, &mut qualified);
                    self.detached_cache
                        .borrow_mut()
                        .put(machine, qualified, Instant::now());
                    self.mirror.borrow_mut().set_cached_doc(
                        machine,
                        next_sessions,
                        new_ver,
                        set_gen_before,
                    );
                    return Ok(outcome);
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

pub(super) fn extract_machines(val: &Value) -> Vec<Value> {
    val.get("machines")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .cloned()
        .unwrap_or_default()
}

pub(super) fn notify_ui_dirty(shared: &Rc<Shared>, bar: bool) {
    let (initialized, wants_push) = {
        let ks = shared.kitty_state.borrow();
        (ks.initialized, ks.hub_visible || (bar && ks.has_bars))
    };
    if initialized {
        if wants_push {
            schedule_snapshot_push(shared, false, false, false, None, None);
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
            schedule_snapshot_push(&shared_clone, true, false, false, None, None);
            arm_snapshot_cooldown(&shared_clone);
        }
    }));
}

fn spawn_snapshot_push(shared: &Rc<Shared>) {
    let (use_force, use_shown, use_view, use_target_wid, open_sessions, win_by_hc_id, open_snaps) = {
        let mut sp = shared.snap_push.borrow_mut();
        sp.in_flight = true;
        let force = sp.force;
        let shown = sp.shown;
        let view = sp.view.take();
        let target_wid = sp.target_wid.take();
        sp.force = false;
        sp.shown = false;
        let ks = shared.kitty_state.borrow();
        (
            force,
            shown,
            view,
            target_wid,
            ks.open_sessions.clone(),
            ks.win_by_hc_id.clone(),
            ks.open_snaps.clone(),
        )
    };
    let shared_clone = Rc::clone(shared);
    let handle = tokio::task::spawn_local(async move {
        let snapshot =
            build_hub_snapshot(&shared_clone, open_sessions, win_by_hc_id, open_snaps).await;
        let snapshot_json = serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".to_owned());
        let counts = snapshot_counts(&snapshot);
        let pane_meta = snapshot_pane_meta(&snapshot);
        let should_emit = {
            let mut sp = shared_clone.snap_push.borrow_mut();
            let unchanged = !use_force
                && !use_shown
                && sp.last_pushed.as_ref().is_some_and(|(pj, pc, pm)| {
                    pj == &snapshot_json && pc == &counts && pm == &pane_meta
                });
            if !unchanged {
                sp.last_pushed = Some((snapshot_json.clone(), counts, pane_meta.clone()));
            }
            !unchanged
        };
        if should_emit {
            let _ = shared_clone.out_tx.send(json!({
                "event": "hub_snapshot",
                "snapshot_json": snapshot_json,
                "counts": counts,
                "pane_meta": pane_meta,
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
            spawn_snapshot_push(&shared_clone);
        }
    });
    shared.snap_push.borrow_mut().push_task = Some(handle);
}

fn schedule_snapshot_push(
    shared: &Rc<Shared>,
    immediate: bool,
    force: bool,
    shown: bool,
    view: Option<String>,
    target_wid: Option<i64>,
) {
    let should_start = {
        let mut sp = shared.snap_push.borrow_mut();
        if force {
            sp.force = true;
        }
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
        spawn_snapshot_push(shared);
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

pub(super) async fn refresh_machines_now(shared: &Rc<Shared>) {
    if let Ok(val) = shared.rpc("machine.list", json!({})).await {
        apply_machines(shared, extract_machines(&val));
    }
}

fn spawn_refresh_machines(shared: Rc<Shared>) {
    tokio::task::spawn_local(async move {
        refresh_machines_now(&shared).await;
    });
}

fn spawn_mirror_flush(shared: &Rc<Shared>, machine: Option<String>) {
    let key = machine.clone();
    let shared_clone = Rc::clone(shared);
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
    match shared
        .cas_update_sessions_doc(machine, true, |base_sessions| {
            let (next_sessions, changed_keys, doc_changed) = apply_batch(&base_sessions, &batch);
            (next_sessions, doc_changed, changed_keys)
        })
        .await
    {
        Ok(changed_keys) => {
            for w in batch.waiters {
                w.resolve_ok(&changed_keys);
            }
        }
        Err(err) => {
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
    }
}

pub(super) fn enqueue_snapshot_change(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    save: Option<(&Value, bool)>,
    waiter: Option<oneshot::Sender<Result<Value, RpcError>>>,
) {
    let start = if let Some((snapshot, touch)) = save {
        shared
            .mirror
            .borrow_mut()
            .enqueue_save(machine, name, snapshot, touch, waiter)
    } else {
        shared.detached_cache.borrow_mut().remove(machine, name);
        shared
            .mirror
            .borrow_mut()
            .enqueue_drop(machine, name, waiter)
    };
    if start {
        spawn_mirror_flush(shared, machine.map(str::to_owned));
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
                schedule_snapshot_push(shared, true, true, req.shown, req.view, req.target_wid);
            } else if changed && wants_live {
                schedule_snapshot_push(shared, false, false, false, None, None);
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
            if let Some(target) = req.target_id
                && let Some(handle) = shared.in_flight.borrow_mut().remove(&target)
            {
                handle.abort();
            }
            return;
        }
        "store_save_snapshot" | "store_drop_snapshot" => {
            // Enqueue before spawning: a later write in the same read must win.
            let (tx, rx) = req.id.map(|_| oneshot::channel()).unzip();
            let save = (req.op == "store_save_snapshot").then_some((&req.snapshot, req.touch));
            enqueue_snapshot_change(shared, req.machine.as_deref(), &req.name, save, tx);
            if let (Some(id), Some(rx)) = (req.id, rx) {
                spawn_reply(shared, id, req.timeout(), req.op, async move {
                    rx.await
                        .unwrap_or_else(|_| Err(RpcError::connection("mirror flush cancelled")))
                });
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

    if req.op == "next_attention" {
        let exclude = if req.addr.is_empty() {
            None
        } else {
            Some(req.addr.as_str())
        };
        let val = shared
            .events
            .borrow()
            .pick_next_attention(exclude)
            .and_then(|t| serde_json::to_value(t).ok())
            .unwrap_or(Value::Null);
        shared.send_reply(boss_id, Ok(val));
        return;
    }

    spawn_reply(
        shared,
        boss_id,
        req.timeout(),
        req.op.clone(),
        execute_op(Rc::clone(shared), req),
    );
}

fn spawn_reply(
    shared: &Rc<Shared>,
    boss_id: u64,
    op_timeout: Duration,
    op_name: String,
    operation: impl Future<Output = Result<Value, RpcError>> + 'static,
) {
    let shared_clone = Rc::clone(shared);
    let handle = tokio::task::spawn_local(async move {
        let res = match timeout(op_timeout, operation).await {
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
            TransportEvent::Connected {
                hello,
                is_reconnect,
            } => {
                shared.events.borrow_mut().set_hello(&hello);
                if is_reconnect {
                    shared.mirror.borrow_mut().invalidate_all();
                    shared.detached_cache.borrow_mut().invalidate_all();
                    shared.snap_push.borrow_mut().last_pushed = None;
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
                        EventAction::Attention(ev) => {
                            let _ = shared.out_tx.send(json!(ev));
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
                                if !shared.mirror.borrow().is_busy(machine.as_deref()) {
                                    shared
                                        .detached_cache
                                        .borrow_mut()
                                        .invalidate(machine.as_deref());
                                }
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
                                session_label_params(&addr, &session),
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
            show_hidden: Cell::new(false),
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
    use crate::daemon::transport::{Frame, FrameCodec, KIND_DATA};
    use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
    use bytes::Bytes;
    use futures_util::{SinkExt, StreamExt};
    use std::cell::Cell;
    use std::fs;
    use tempfile::tempdir;
    use tokio::io::AsyncReadExt;
    use tokio::net::UnixListener;
    use tokio_util::codec::{Framed, FramedParts};

    #[test]
    fn boss_request_normalizes_local_machine_only() {
        for raw in [
            r#"{"op":"create_session"}"#,
            r#"{"op":"create_session","machine":null}"#,
            r#"{"op":"create_session","machine":""}"#,
        ] {
            let req: BossRequest = serde_json::from_str(raw).unwrap();
            assert_eq!(req.machine, None);
        }
        let remote: BossRequest =
            serde_json::from_str(r#"{"op":"create_session","machine":"vps"}"#).unwrap();
        assert_eq!(remote.machine.as_deref(), Some("vps"));
    }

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
                show_hidden: Cell::new(false),
                out_tx,
                in_flight: RefCell::new(HashMap::new()),
                flush_tasks: RefCell::new(HashMap::new()),
            });
            let ev_handle =
                tokio::task::spawn_local(run_event_processor(Rc::clone(&shared), ev_rx));

            // Wait for attention event from status push
            let attn = next_matching(&mut out_rx, |v| v["event"] == "attention").await;
            assert_eq!(attn["addr"], "t1");
            assert_eq!(attn["state"], "blocked");
            assert_eq!(attn["app"], "claude");
            assert_eq!(attn["session"], "dev");
            assert_eq!(attn["title"], "Need approval");
            assert_eq!(attn["unseen_count"], 1);

            // Sync in-RAM next_attention op returns t1 (or null when t1 is excluded)
            dispatch_line(&shared, r#"{"id":100,"op":"next_attention","addr":""}"#);
            let na_reply = next_matching(&mut out_rx, |v| v["id"] == 100).await;
            assert_eq!(na_reply["ok"], true);
            assert_eq!(na_reply["result"]["addr"], "t1");
            assert_eq!(na_reply["result"]["session"], "dev");
            assert_eq!(na_reply["result"]["state"], "blocked");
            assert_eq!(na_reply["result"]["unseen_count"], 1);

            dispatch_line(&shared, r#"{"id":101,"op":"next_attention","addr":"t1"}"#);
            let na_excl = next_matching(&mut out_rx, |v| v["id"] == 101).await;
            assert_eq!(na_excl["ok"], true);
            assert_eq!(na_excl["result"], Value::Null);

            // Instant in-memory event_state query includes seeded + cwd!
            dispatch_line(&shared, r#"{"id":1,"op":"event_state","addr":"t1"}"#);
            let ev_reply = next_matching(&mut out_rx, |v| v["id"] == 1).await;
            assert_eq!(ev_reply["result"]["seeded"], true);
            assert_eq!(ev_reply["result"]["session"], "dev");
            assert_eq!(ev_reply["result"]["lost_or_restarted"], false);
            assert_eq!(ev_reply["result"]["cwd"], "/tmp/work");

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

            // After mark_seen, unseen_count drops to 0; active fallback still jumps to
            // still-blocked t1 from another pane, while excluding t1 returns null.
            dispatch_line(&shared, r#"{"id":102,"op":"next_attention"}"#);
            let na_after = next_matching(&mut out_rx, |v| v["id"] == 102).await;
            assert_eq!(na_after["result"]["addr"], "t1");
            assert_eq!(na_after["result"]["state"], "blocked");
            assert_eq!(na_after["result"]["unseen_count"], 0);

            dispatch_line(&shared, r#"{"id":103,"op":"next_attention","addr":"t1"}"#);
            let na_after_excl = next_matching(&mut out_rx, |v| v["id"] == 103).await;
            assert_eq!(na_after_excl["result"], Value::Null);

            // S2: sync_kitty_windows switches daemon to 1-hop hub_snapshot pushes with 0 terminal.list RPCs!
            dispatch_line(
                &shared,
                r#"{"op":"sync_kitty_windows","open_sessions":["dev"],"win_by_hc_id":{"t1":{"window_id":5,"tab_title":"code","window_title":"nvim","session":"dev"}},"open_snaps":{},"hub_visible":true,"has_bars":true,"force_push":true,"shown":true,"view":"sessions","target_wid":99}"#,
            );
            let pushed = next_matching(&mut out_rx, |v| v["event"] == "hub_snapshot").await;
            assert_eq!(terminal_list_calls.get(), 0, "must perform 0 terminal.list RPCs");
            assert_eq!(pushed["shown"], true);
            assert_eq!(pushed["view"], "sessions");
            assert_eq!(pushed["target_wid"], 99);
            assert_eq!(pushed["counts"], json!([0, 1, 0, 0]));
            let pushed_snap: Value =
                serde_json::from_str(pushed["snapshot_json"].as_str().unwrap()).unwrap();
            assert_eq!(pushed_snap["session_tabs"]["detached"][0]["panes"], json!(["t2"]));
            assert_eq!(pushed_snap["session_tabs"]["detached"][0]["active_hc_id"], "t2");
            assert_eq!(pushed_snap["machines"], json!([["vps", "connected"]]));
            let t1_entry = pushed_snap["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["hc_id"] == "t1")
                .unwrap();
            assert_eq!(t1_entry["status_since_ms"], 5000);
            assert_eq!(t1_entry["unseen"], false);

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
            assert_eq!(put_reply["result"]["refused"].as_array().unwrap().len(), 1);
            assert!(!ok_file.exists(), "unlink_after must delete uploaded temp file");
            assert_eq!(put_calls.borrow().len(), 1);
            assert_eq!(put_calls.borrow()[0].2, B64.encode(b"PNGDATA"));

            // set_show_hidden + set_session_hidden update daemon RAM / SESSIONS_DOC and push hub_snapshot.
            dispatch_line(&shared, r#"{"id":50,"op":"set_show_hidden","show_hidden":true}"#);
            let sh_reply = next_matching(&mut out_rx, |v| v["id"] == 50).await;
            assert_eq!(sh_reply["ok"], true);
            assert_eq!(sh_reply["result"], json!(true));
            let pushed_sh = next_matching(&mut out_rx, |v| v["event"] == "hub_snapshot").await;
            let sh_snap: Value =
                serde_json::from_str(pushed_sh["snapshot_json"].as_str().unwrap()).unwrap();
            assert_eq!(sh_snap["show_hidden"], true);

            dispatch_line(
                &shared,
                r#"{"id":51,"op":"set_session_hidden","name":"detached","hidden":true}"#,
            );
            let hid_reply = next_matching(&mut out_rx, |v| v["id"] == 51).await;
            assert_eq!(hid_reply["ok"], true);
            assert_eq!(hid_reply["result"], json!(true));
            let pushed_hid = next_matching(&mut out_rx, |v| v["event"] == "hub_snapshot").await;
            let hid_snap: Value =
                serde_json::from_str(pushed_hid["snapshot_json"].as_str().unwrap()).unwrap();
            let det_entry = hid_snap["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["section"] == "session" && e["session"] == "detached")
                .unwrap();
            assert_eq!(det_entry["hidden"], true);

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
                show_hidden: Cell::new(false),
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
            assert!(reply["result"]["machine"].is_null());
            assert_eq!(reply["result"]["name"], "local-dev");
            assert_eq!(reply["result"]["pane"]["hc_id"], "t1");

            ev_handle.abort();
            server.abort();
            drop(shared);
        }));
    }
}
