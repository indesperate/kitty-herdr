pub mod events;
pub mod snapshot;
pub mod store;
pub mod transport;

use crate::daemon::events::{EventAction, EventTracker};
use crate::daemon::snapshot::{
    OpenWinInfo, build_status_snapshot, snapshot_counts, tab_info_from_snap,
};
use crate::daemon::store::{
    CAS_RETRIES, DetachedSnapsCache, LABEL_KITTY_SESSION, SESSIONS_DOC, display_session,
    listing_machine_states, listing_terms_by_addr, parse_sessions_doc, qualify_all_snapshots,
    rewrite_snapshot_addresses, session_addresses, snapshot_layout_payload, term_is_restorable,
    term_session_name, validate_session_name,
};
use crate::daemon::transport::{DEFAULT_CALL_TIMEOUT, FramedTransport, RpcError, TransportOutput};
use crate::protocol::{TabInfo, addr_machine};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn is_read_only_method(method: &str) -> bool {
    matches!(
        method,
        "terminal.list" | "terminal.get" | "doc.get" | "machine.list"
    )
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

enum OpKind {
    Rpc {
        method: String,
        params: Value,
        retries_left: u8,
    },
    TerminalKill {
        terminal: String,
        step: KillStep,
    },
    TerminalRm,
    StoreGet {
        machine: Option<String>,
        name: String,
    },
    StoreGetAll {
        machine: Option<String>,
    },
    StoreSave {
        machine: Option<String>,
        name: String,
        portable: Value,
        touch: bool,
        attempt: usize,
        step: CasStep,
    },
    StoreDrop {
        machine: Option<String>,
        name: String,
        attempt: usize,
        step: CasStep,
    },
    StoreRename {
        machine: Option<String>,
        old_name: String,
        new_name: String,
        step: RenameStep,
    },
    StoreDelete {
        machine: Option<String>,
        name: String,
        step: DeleteStep,
    },
    BuildHubSnapshot {
        open_sessions: HashSet<String>,
        win_by_hc_id: HashMap<String, OpenWinInfo>,
        open_snaps: HashMap<String, Value>,
        step: HubSnapStep,
    },
}

enum KillStep {
    Kill,
    Rm,
}

enum CasStep {
    Get,
    Set,
}

enum RenameStep {
    ListTerms,
    CasGet { addrs: Vec<String>, attempt: usize },
    CasSet { addrs: Vec<String>, attempt: usize },
    LabelNext { remaining: VecDeque<String> },
}

enum DeleteStep {
    GetSnap,
    ListTerms {
        snap: Option<Value>,
    },
    KillOrRmNext {
        queue: VecDeque<(String, bool)>,
        sub_step: DeleteTermSubStep,
    },
    CasDropGet {
        attempt: usize,
    },
    CasDropSet {
        attempt: usize,
    },
}

enum DeleteTermSubStep {
    Primary(String),
    FollowupRm,
}

enum HubSnapStep {
    ListTerms,
    FetchDetached {
        listing: Value,
        all_snaps: HashMap<String, Value>,
        pending_machines: VecDeque<Option<String>>,
        current_machine: Option<String>,
    },
}

struct ActiveOp {
    boss_id: u64,
    deadline: Instant,
    transport_req_id: Option<u64>,
    kind: OpKind,
}

pub struct DaemonCore {
    pub transport: FramedTransport,
    pub events: EventTracker,
    pub detached_cache: DetachedSnapsCache,
    active_ops: HashMap<u64, ActiveOp>,
    req_to_op: HashMap<u64, u64>,
    pub outbox: VecDeque<Value>,
}

impl DaemonCore {
    pub fn new(socket_path: Option<PathBuf>) -> Self {
        Self {
            transport: FramedTransport::new(socket_path),
            events: EventTracker::default(),
            detached_cache: DetachedSnapsCache::default(),
            active_ops: HashMap::new(),
            req_to_op: HashMap::new(),
            outbox: VecDeque::new(),
        }
    }

    pub fn start(&mut self, now: Instant) {
        self.transport.start(now);
    }

    pub fn handle_line(&mut self, line: &[u8], now: Instant) {
        if line.is_empty() {
            return;
        }
        let req: BossRequest = match serde_json::from_slice(line) {
            Ok(r) => r,
            Err(e) => {
                self.push_log(format!("daemon invalid request JSON: {e}"));
                return;
            }
        };
        self.handle_request(req, now);
    }

    fn push_reply_ok(&mut self, boss_id: u64, result: Value) {
        self.outbox.push_back(json!({
            "id": boss_id,
            "ok": true,
            "result": result,
        }));
    }

    fn push_reply_err(&mut self, boss_id: u64, err: RpcError) {
        self.outbox.push_back(json!({
            "id": boss_id,
            "ok": false,
            "error": err,
        }));
    }

    fn push_log(&mut self, msg: String) {
        self.outbox.push_back(json!({
            "event": "log",
            "message": msg,
        }));
    }

    fn dispatch_rpc(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        method: &str,
        params: Value,
        now: Instant,
    ) -> Result<u64, RpcError> {
        let Some(rem) = deadline.checked_duration_since(now) else {
            return Err(RpcError::timeout(format!("herdr RPC {method} timed out")));
        };
        if rem.is_zero() {
            return Err(RpcError::timeout(format!("herdr RPC {method} timed out")));
        }
        let req_id = self.transport.call(method, params, rem, now);
        self.req_to_op.insert(req_id, boss_id);
        Ok(req_id)
    }

    fn handle_request(&mut self, req: BossRequest, now: Instant) {
        match req.op.as_str() {
            "invalidate_detached_cache" => {
                if req.all {
                    self.detached_cache.invalidate_all();
                } else {
                    self.detached_cache.invalidate(req.machine.as_deref());
                }
                return;
            }
            "set_pending_recovery" => {
                self.events.pending_recovery = req.pending;
                return;
            }
            "cancel" => {
                if let Some(target) = req.target_id.or(req.id)
                    && let Some(op) = self.active_ops.remove(&target)
                    && let Some(rid) = op.transport_req_id
                {
                    self.req_to_op.remove(&rid);
                    self.transport.cancel_call(rid);
                }
                return;
            }
            _ => {}
        }

        let Some(boss_id) = req.id else {
            return;
        };

        if req.op == "event_state" {
            let session = self.events.session_for_addr(&req.addr).map(str::to_owned);
            let lost_or_restarted = self.events.is_lost_or_restarted(&req.addr, now);
            self.push_reply_ok(
                boss_id,
                json!({
                    "session": session,
                    "lost_or_restarted": lost_or_restarted,
                }),
            );
            return;
        }

        let timeout = req
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_CALL_TIMEOUT);
        let deadline = now + timeout;

        match req.op.as_str() {
            "rpc" => {
                let params = if req.params.is_null() {
                    json!({})
                } else {
                    req.params
                };
                let retries_left = if is_read_only_method(&req.method) {
                    1
                } else {
                    0
                };
                match self.dispatch_rpc(boss_id, deadline, &req.method, params.clone(), now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::Rpc {
                                    method: req.method,
                                    params,
                                    retries_left,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "terminal_kill" => {
                let params = json!({"terminal": req.terminal});
                match self.dispatch_rpc(boss_id, deadline, "terminal.kill", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::TerminalKill {
                                    terminal: req.terminal,
                                    step: KillStep::Kill,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "terminal_rm" => {
                let params = json!({"terminal": req.terminal});
                match self.dispatch_rpc(boss_id, deadline, "terminal.rm", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::TerminalRm,
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_get_snapshot" => {
                let params = json!({"name": SESSIONS_DOC, "on": req.machine});
                match self.dispatch_rpc(boss_id, deadline, "doc.get", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreGet {
                                    machine: req.machine,
                                    name: req.name,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_get_all_snapshots" => {
                let params = json!({"name": SESSIONS_DOC, "on": req.machine});
                match self.dispatch_rpc(boss_id, deadline, "doc.get", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreGetAll {
                                    machine: req.machine,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_save_snapshot" => {
                let portable =
                    rewrite_snapshot_addresses(&req.snapshot, req.machine.as_deref(), false);
                let params = json!({"name": SESSIONS_DOC, "on": req.machine});
                match self.dispatch_rpc(boss_id, deadline, "doc.get", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreSave {
                                    machine: req.machine,
                                    name: req.name,
                                    portable,
                                    touch: req.touch,
                                    attempt: 0,
                                    step: CasStep::Get,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_drop_snapshot" => {
                let params = json!({"name": SESSIONS_DOC, "on": req.machine});
                match self.dispatch_rpc(boss_id, deadline, "doc.get", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreDrop {
                                    machine: req.machine,
                                    name: req.name,
                                    attempt: 0,
                                    step: CasStep::Get,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_rename" => {
                let clean_new = match validate_session_name(&req.new_name) {
                    Ok(v) => v,
                    Err(msg) => {
                        self.push_reply_err(boss_id, RpcError::value(msg));
                        return;
                    }
                };
                if clean_new == req.old_name {
                    self.push_reply_ok(boss_id, Value::String(clean_new));
                    return;
                }
                let new_disp = display_session(req.machine.as_deref(), &clean_new);
                if req.open_sessions.iter().any(|s| s == &new_disp) {
                    self.push_reply_err(
                        boss_id,
                        RpcError::value(format!("Session {new_disp:?} already exists.")),
                    );
                    return;
                }
                match self.dispatch_rpc(
                    boss_id,
                    deadline,
                    "terminal.list",
                    json!({"all": true}),
                    now,
                ) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreRename {
                                    machine: req.machine,
                                    old_name: req.old_name,
                                    new_name: clean_new,
                                    step: RenameStep::ListTerms,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "store_delete" => {
                let params = json!({"name": SESSIONS_DOC, "on": req.machine});
                match self.dispatch_rpc(boss_id, deadline, "doc.get", params, now) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::StoreDelete {
                                    machine: req.machine,
                                    name: req.name,
                                    step: DeleteStep::GetSnap,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            "build_hub_snapshot" => {
                let open_sessions: HashSet<String> = req.open_sessions.into_iter().collect();
                match self.dispatch_rpc(
                    boss_id,
                    deadline,
                    "terminal.list",
                    json!({"all": true}),
                    now,
                ) {
                    Ok(rid) => {
                        self.active_ops.insert(
                            boss_id,
                            ActiveOp {
                                boss_id,
                                deadline,
                                transport_req_id: Some(rid),
                                kind: OpKind::BuildHubSnapshot {
                                    open_sessions,
                                    win_by_hc_id: req.win_by_hc_id,
                                    open_snaps: req.open_snaps,
                                    step: HubSnapStep::ListTerms,
                                },
                            },
                        );
                    }
                    Err(e) => self.push_reply_err(boss_id, e),
                }
            }
            other => {
                self.push_reply_err(
                    boss_id,
                    RpcError::value(format!("Unknown daemon op {other:?}")),
                );
            }
        }
    }

    pub fn drain_transport(&mut self, now: Instant) {
        while let Some(output) = self.transport.outputs.pop_front() {
            match output {
                TransportOutput::Log(msg) => self.push_log(msg),
                TransportOutput::Event { msg, is_reconnect } => {
                    let actions = self.events.handle_message(&msg, is_reconnect, now);
                    for action in actions {
                        match action {
                            EventAction::Bell(addr) => {
                                self.outbox
                                    .push_back(json!({"event": "bell", "addr": addr}));
                            }
                            EventAction::Restarted(addr) => {
                                self.outbox
                                    .push_back(json!({"event": "restarted", "addr": addr}));
                            }
                            EventAction::Resync => {
                                self.outbox.push_back(json!({"event": "resync"}));
                            }
                            EventAction::UiDirty { bar } => {
                                self.outbox
                                    .push_back(json!({"event": "ui_dirty", "bar": bar}));
                            }
                            EventAction::DocChanged { name, machine } => {
                                if name == SESSIONS_DOC {
                                    self.detached_cache.invalidate(machine.as_deref());
                                }
                            }
                            EventAction::DocsMissed => {
                                self.detached_cache.invalidate_all();
                            }
                            EventAction::AutoLabel { addr, session } => {
                                self.transport.call(
                                    "terminal.label",
                                    json!({
                                        "terminal": addr,
                                        "labels": { LABEL_KITTY_SESSION: session },
                                    }),
                                    DEFAULT_CALL_TIMEOUT,
                                    now,
                                );
                            }
                        }
                    }
                }
                TransportOutput::Reply { req_id, result } => {
                    let Some(boss_id) = self.req_to_op.remove(&req_id) else {
                        continue;
                    };
                    let Some(op) = self.active_ops.remove(&boss_id) else {
                        continue;
                    };
                    self.advance_op(op, result, now);
                }
            }
        }
    }

    fn advance_op(&mut self, op: ActiveOp, result: Result<Value, RpcError>, now: Instant) {
        let boss_id = op.boss_id;
        let deadline = op.deadline;

        match op.kind {
            OpKind::Rpc {
                method,
                params,
                retries_left,
            } => match result {
                Ok(val) => self.push_reply_ok(boss_id, val),
                Err(err) if err.class == "connection" && retries_left > 0 => {
                    match self.dispatch_rpc(boss_id, deadline, &method, params.clone(), now) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::Rpc {
                                        method,
                                        params,
                                        retries_left: retries_left - 1,
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },

            OpKind::TerminalKill { terminal, step } => match step {
                KillStep::Kill => match result {
                    Ok(val) => {
                        if val.get("state").and_then(Value::as_str) == Some("finished") {
                            match self.dispatch_rpc(
                                boss_id,
                                deadline,
                                "terminal.rm",
                                json!({"terminal": terminal}),
                                now,
                            ) {
                                Ok(rid) => {
                                    self.active_ops.insert(
                                        boss_id,
                                        ActiveOp {
                                            boss_id,
                                            deadline,
                                            transport_req_id: Some(rid),
                                            kind: OpKind::TerminalKill {
                                                terminal,
                                                step: KillStep::Rm,
                                            },
                                        },
                                    );
                                }
                                Err(e) => self.push_reply_err(boss_id, e),
                            }
                        } else {
                            self.push_reply_ok(boss_id, Value::Null);
                        }
                    }
                    Err(err) if err.class == "rpc" && err.kind == "not_found" => {
                        self.push_reply_ok(boss_id, Value::Null);
                    }
                    Err(err) if err.class == "rpc" && err.kind == "finished" => {
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "terminal.rm",
                            json!({"terminal": terminal}),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::TerminalKill {
                                            terminal,
                                            step: KillStep::Rm,
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
                KillStep::Rm => match result {
                    Ok(_) => self.push_reply_ok(boss_id, Value::Null),
                    Err(err)
                        if err.class == "rpc"
                            && matches!(err.kind.as_str(), "not_found" | "live") =>
                    {
                        self.push_reply_ok(boss_id, Value::Null);
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
            },

            OpKind::TerminalRm => match result {
                Ok(_) => self.push_reply_ok(boss_id, Value::Null),
                Err(err)
                    if err.class == "rpc" && matches!(err.kind.as_str(), "not_found" | "live") =>
                {
                    self.push_reply_ok(boss_id, Value::Null);
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },

            OpKind::StoreGet { machine, name } => match result {
                Ok(val) => {
                    let (sessions, _) = parse_sessions_doc(&val);
                    let out = sessions
                        .get(&name)
                        .map(|s| rewrite_snapshot_addresses(s, machine.as_deref(), true))
                        .unwrap_or(Value::Null);
                    self.push_reply_ok(boss_id, out);
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },

            OpKind::StoreGetAll { machine } => match result {
                Ok(val) => {
                    let (sessions, _) = parse_sessions_doc(&val);
                    let snaps = qualify_all_snapshots(&sessions, machine.as_deref());
                    self.push_reply_ok(boss_id, serde_json::to_value(snaps).unwrap_or(json!({})));
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },

            OpKind::StoreSave {
                machine,
                name,
                portable,
                touch,
                attempt,
                step,
            } => match step {
                CasStep::Get => match result {
                    Ok(val) => {
                        let (mut sessions, version) = parse_sessions_doc(&val);
                        if let Some(existing) = sessions.get(&name) {
                            if existing == &portable {
                                self.push_reply_ok(boss_id, Value::Bool(false));
                                return;
                            }
                            if !touch
                                && snapshot_layout_payload(existing)
                                    == snapshot_layout_payload(&portable)
                            {
                                self.push_reply_ok(boss_id, Value::Bool(false));
                                return;
                            }
                        }
                        sessions.insert(name.clone(), portable.clone());
                        let doc_val = if sessions.is_empty() {
                            Value::Null
                        } else {
                            Value::Object(sessions)
                        };
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "doc.set",
                            json!({
                                "name": SESSIONS_DOC,
                                "value": doc_val,
                                "version": version,
                                "on": machine,
                            }),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreSave {
                                            machine,
                                            name,
                                            portable,
                                            touch,
                                            attempt,
                                            step: CasStep::Set,
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
                CasStep::Set => match result {
                    Ok(_) => {
                        self.detached_cache.invalidate(machine.as_deref());
                        self.push_reply_ok(boss_id, Value::Bool(true));
                    }
                    Err(err)
                        if err.class == "rpc"
                            && err.kind == "conflict"
                            && attempt + 1 < CAS_RETRIES =>
                    {
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "doc.get",
                            json!({"name": SESSIONS_DOC, "on": machine}),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreSave {
                                            machine,
                                            name,
                                            portable,
                                            touch,
                                            attempt: attempt + 1,
                                            step: CasStep::Get,
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    }
                    Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                        self.push_reply_err(
                            boss_id,
                            RpcError::runtime(format!(
                                "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                                machine.as_deref().unwrap_or("local")
                            )),
                        );
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
            },

            OpKind::StoreDrop {
                machine,
                name,
                attempt,
                step,
            } => match step {
                CasStep::Get => match result {
                    Ok(val) => {
                        let (mut sessions, version) = parse_sessions_doc(&val);
                        if sessions.remove(&name).is_none() {
                            self.push_reply_ok(boss_id, Value::Null);
                            return;
                        }
                        let doc_val = if sessions.is_empty() {
                            Value::Null
                        } else {
                            Value::Object(sessions)
                        };
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "doc.set",
                            json!({
                                "name": SESSIONS_DOC,
                                "value": doc_val,
                                "version": version,
                                "on": machine,
                            }),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreDrop {
                                            machine,
                                            name,
                                            attempt,
                                            step: CasStep::Set,
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
                CasStep::Set => match result {
                    Ok(_) => {
                        self.detached_cache.invalidate(machine.as_deref());
                        self.push_reply_ok(boss_id, Value::Null);
                    }
                    Err(err)
                        if err.class == "rpc"
                            && err.kind == "conflict"
                            && attempt + 1 < CAS_RETRIES =>
                    {
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "doc.get",
                            json!({"name": SESSIONS_DOC, "on": machine}),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreDrop {
                                            machine,
                                            name,
                                            attempt: attempt + 1,
                                            step: CasStep::Get,
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    }
                    Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                        self.push_reply_err(
                            boss_id,
                            RpcError::runtime(format!(
                                "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                                machine.as_deref().unwrap_or("local")
                            )),
                        );
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
            },

            OpKind::StoreRename {
                machine,
                old_name,
                new_name,
                step,
            } => self.advance_rename(
                boss_id, deadline, machine, old_name, new_name, step, result, now,
            ),

            OpKind::StoreDelete {
                machine,
                name,
                step,
            } => self.advance_delete(boss_id, deadline, machine, name, step, result, now),

            OpKind::BuildHubSnapshot {
                open_sessions,
                win_by_hc_id,
                open_snaps,
                step,
            } => self.advance_hub_snapshot(
                boss_id,
                deadline,
                open_sessions,
                win_by_hc_id,
                open_snaps,
                step,
                result,
                now,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_rename(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        machine: Option<String>,
        old_name: String,
        new_name: String,
        step: RenameStep,
        result: Result<Value, RpcError>,
        now: Instant,
    ) {
        match step {
            RenameStep::ListTerms => match result {
                Ok(listing) => {
                    let terms = listing_terms_by_addr(Some(&listing));
                    if !session_addresses(machine.as_deref(), &new_name, &terms).is_empty() {
                        let disp = display_session(machine.as_deref(), &new_name);
                        self.push_reply_err(
                            boss_id,
                            RpcError::value(format!("Session {disp:?} already exists.")),
                        );
                        return;
                    }
                    let addrs = session_addresses(machine.as_deref(), &old_name, &terms);
                    match self.dispatch_rpc(
                        boss_id,
                        deadline,
                        "doc.get",
                        json!({"name": SESSIONS_DOC, "on": machine}),
                        now,
                    ) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::StoreRename {
                                        machine,
                                        old_name,
                                        new_name,
                                        step: RenameStep::CasGet { addrs, attempt: 0 },
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            RenameStep::CasGet { addrs, attempt } => match result {
                Ok(val) => {
                    let (mut sessions, version) = parse_sessions_doc(&val);
                    if let Some(moved) = sessions.remove(&old_name) {
                        sessions.insert(new_name.clone(), moved);
                        let doc_val = Value::Object(sessions);
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "doc.set",
                            json!({
                                "name": SESSIONS_DOC,
                                "value": doc_val,
                                "version": version,
                                "on": machine,
                            }),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreRename {
                                            machine,
                                            old_name,
                                            new_name,
                                            step: RenameStep::CasSet { addrs, attempt },
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    } else {
                        self.start_rename_labels(
                            boss_id,
                            deadline,
                            machine,
                            old_name,
                            new_name,
                            addrs.into(),
                            now,
                        );
                    }
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            RenameStep::CasSet { addrs, attempt } => match result {
                Ok(_) => {
                    self.detached_cache.invalidate(machine.as_deref());
                    self.start_rename_labels(
                        boss_id,
                        deadline,
                        machine,
                        old_name,
                        new_name,
                        addrs.into(),
                        now,
                    );
                }
                Err(err)
                    if err.class == "rpc"
                        && err.kind == "conflict"
                        && attempt + 1 < CAS_RETRIES =>
                {
                    match self.dispatch_rpc(
                        boss_id,
                        deadline,
                        "doc.get",
                        json!({"name": SESSIONS_DOC, "on": machine}),
                        now,
                    ) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::StoreRename {
                                        machine,
                                        old_name,
                                        new_name,
                                        step: RenameStep::CasGet {
                                            addrs,
                                            attempt: attempt + 1,
                                        },
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                    self.push_reply_err(
                        boss_id,
                        RpcError::runtime(format!(
                            "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                            machine.as_deref().unwrap_or("local")
                        )),
                    );
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            RenameStep::LabelNext { remaining } => match result {
                Ok(_) => self.start_rename_labels(
                    boss_id, deadline, machine, old_name, new_name, remaining, now,
                ),
                Err(err) => self.push_reply_err(boss_id, err),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_rename_labels(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        machine: Option<String>,
        old_name: String,
        new_name: String,
        mut remaining: VecDeque<String>,
        now: Instant,
    ) {
        let Some(addr) = remaining.pop_front() else {
            self.push_reply_ok(boss_id, Value::String(new_name));
            return;
        };
        match self.dispatch_rpc(
            boss_id,
            deadline,
            "terminal.label",
            json!({
                "terminal": addr,
                "labels": { LABEL_KITTY_SESSION: new_name },
            }),
            now,
        ) {
            Ok(rid) => {
                self.active_ops.insert(
                    boss_id,
                    ActiveOp {
                        boss_id,
                        deadline,
                        transport_req_id: Some(rid),
                        kind: OpKind::StoreRename {
                            machine,
                            old_name,
                            new_name,
                            step: RenameStep::LabelNext { remaining },
                        },
                    },
                );
            }
            Err(e) => self.push_reply_err(boss_id, e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_delete(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        machine: Option<String>,
        name: String,
        step: DeleteStep,
        result: Result<Value, RpcError>,
        now: Instant,
    ) {
        match step {
            DeleteStep::GetSnap => match result {
                Ok(val) => {
                    let (sessions, _) = parse_sessions_doc(&val);
                    let snap = sessions
                        .get(&name)
                        .map(|s| rewrite_snapshot_addresses(s, machine.as_deref(), true));
                    match self.dispatch_rpc(
                        boss_id,
                        deadline,
                        "terminal.list",
                        json!({"all": true}),
                        now,
                    ) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::StoreDelete {
                                        machine,
                                        name,
                                        step: DeleteStep::ListTerms { snap },
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            DeleteStep::ListTerms { snap } => match result {
                Ok(listing) => {
                    let terms = listing_terms_by_addr(Some(&listing));
                    let mut queue = VecDeque::new();
                    let mut handled = HashSet::new();
                    for addr in session_addresses(machine.as_deref(), &name, &terms) {
                        let is_live = terms
                            .get(&addr)
                            .and_then(|t| t.get("state"))
                            .and_then(Value::as_str)
                            == Some("live");
                        queue.push_back((addr.clone(), is_live));
                        handled.insert(addr);
                    }
                    if let Some(ref s) = snap
                        && let Some(tabs) = s.get("tabs").and_then(Value::as_array)
                    {
                        for tab in tabs {
                            if let Some(wins) = tab.get("windows").and_then(Value::as_array) {
                                for w in wins {
                                    if let Some(hc) = w
                                        .get("hc_id")
                                        .and_then(Value::as_str)
                                        .filter(|id| !id.is_empty())
                                        && handled.insert(hc.to_owned())
                                    {
                                        queue.push_back((hc.to_owned(), false));
                                    }
                                }
                            }
                        }
                    }
                    self.start_next_delete_term(boss_id, deadline, machine, name, queue, now);
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            DeleteStep::KillOrRmNext { queue, sub_step } => match sub_step {
                DeleteTermSubStep::Primary(addr) => {
                    let needs_rm = match &result {
                        Ok(val) => val.get("state").and_then(Value::as_str) == Some("finished"),
                        Err(err) if err.class == "rpc" && err.kind == "finished" => true,
                        Err(err)
                            if err.class == "rpc"
                                && matches!(err.kind.as_str(), "not_found" | "live") =>
                        {
                            false
                        }
                        Err(err) => {
                            self.push_reply_err(boss_id, err.clone());
                            return;
                        }
                    };
                    if needs_rm {
                        match self.dispatch_rpc(
                            boss_id,
                            deadline,
                            "terminal.rm",
                            json!({"terminal": addr}),
                            now,
                        ) {
                            Ok(rid) => {
                                self.active_ops.insert(
                                    boss_id,
                                    ActiveOp {
                                        boss_id,
                                        deadline,
                                        transport_req_id: Some(rid),
                                        kind: OpKind::StoreDelete {
                                            machine,
                                            name,
                                            step: DeleteStep::KillOrRmNext {
                                                queue,
                                                sub_step: DeleteTermSubStep::FollowupRm,
                                            },
                                        },
                                    },
                                );
                            }
                            Err(e) => self.push_reply_err(boss_id, e),
                        }
                    } else {
                        self.start_next_delete_term(boss_id, deadline, machine, name, queue, now);
                    }
                }
                DeleteTermSubStep::FollowupRm => match result {
                    Ok(_) => {
                        self.start_next_delete_term(boss_id, deadline, machine, name, queue, now);
                    }
                    Err(err)
                        if err.class == "rpc"
                            && matches!(err.kind.as_str(), "not_found" | "live") =>
                    {
                        self.start_next_delete_term(boss_id, deadline, machine, name, queue, now);
                    }
                    Err(err) => self.push_reply_err(boss_id, err),
                },
            },
            DeleteStep::CasDropGet { attempt } => match result {
                Ok(val) => {
                    let (mut sessions, version) = parse_sessions_doc(&val);
                    if sessions.remove(&name).is_none() {
                        self.detached_cache.invalidate(machine.as_deref());
                        self.push_reply_ok(boss_id, Value::Null);
                        return;
                    }
                    let doc_val = if sessions.is_empty() {
                        Value::Null
                    } else {
                        Value::Object(sessions)
                    };
                    match self.dispatch_rpc(
                        boss_id,
                        deadline,
                        "doc.set",
                        json!({
                            "name": SESSIONS_DOC,
                            "value": doc_val,
                            "version": version,
                            "on": machine,
                        }),
                        now,
                    ) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::StoreDelete {
                                        machine,
                                        name,
                                        step: DeleteStep::CasDropSet { attempt },
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
            DeleteStep::CasDropSet { attempt } => match result {
                Ok(_) => {
                    self.detached_cache.invalidate(machine.as_deref());
                    self.push_reply_ok(boss_id, Value::Null);
                }
                Err(err)
                    if err.class == "rpc"
                        && err.kind == "conflict"
                        && attempt + 1 < CAS_RETRIES =>
                {
                    match self.dispatch_rpc(
                        boss_id,
                        deadline,
                        "doc.get",
                        json!({"name": SESSIONS_DOC, "on": machine}),
                        now,
                    ) {
                        Ok(rid) => {
                            self.active_ops.insert(
                                boss_id,
                                ActiveOp {
                                    boss_id,
                                    deadline,
                                    transport_req_id: Some(rid),
                                    kind: OpKind::StoreDelete {
                                        machine,
                                        name,
                                        step: DeleteStep::CasDropGet {
                                            attempt: attempt + 1,
                                        },
                                    },
                                },
                            );
                        }
                        Err(e) => self.push_reply_err(boss_id, e),
                    }
                }
                Err(err) if err.class == "rpc" && err.kind == "conflict" => {
                    self.push_reply_err(
                        boss_id,
                        RpcError::runtime(format!(
                            "Failed to update {SESSIONS_DOC:?} (on={}) after {CAS_RETRIES} retries",
                            machine.as_deref().unwrap_or("local")
                        )),
                    );
                }
                Err(err) => self.push_reply_err(boss_id, err),
            },
        }
    }

    fn start_next_delete_term(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        machine: Option<String>,
        name: String,
        mut queue: VecDeque<(String, bool)>,
        now: Instant,
    ) {
        if let Some((addr, is_live)) = queue.pop_front() {
            let method = if is_live {
                "terminal.kill"
            } else {
                "terminal.rm"
            };
            match self.dispatch_rpc(boss_id, deadline, method, json!({"terminal": addr}), now) {
                Ok(rid) => {
                    self.active_ops.insert(
                        boss_id,
                        ActiveOp {
                            boss_id,
                            deadline,
                            transport_req_id: Some(rid),
                            kind: OpKind::StoreDelete {
                                machine,
                                name,
                                step: DeleteStep::KillOrRmNext {
                                    queue,
                                    sub_step: DeleteTermSubStep::Primary(addr),
                                },
                            },
                        },
                    );
                }
                Err(e) => self.push_reply_err(boss_id, e),
            }
            return;
        }
        match self.dispatch_rpc(
            boss_id,
            deadline,
            "doc.get",
            json!({"name": SESSIONS_DOC, "on": machine}),
            now,
        ) {
            Ok(rid) => {
                self.active_ops.insert(
                    boss_id,
                    ActiveOp {
                        boss_id,
                        deadline,
                        transport_req_id: Some(rid),
                        kind: OpKind::StoreDelete {
                            machine,
                            name,
                            step: DeleteStep::CasDropGet { attempt: 0 },
                        },
                    },
                );
            }
            Err(e) => self.push_reply_err(boss_id, e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_hub_snapshot(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        open_sessions: HashSet<String>,
        win_by_hc_id: HashMap<String, OpenWinInfo>,
        open_snaps: HashMap<String, Value>,
        step: HubSnapStep,
        result: Result<Value, RpcError>,
        now: Instant,
    ) {
        match step {
            HubSnapStep::ListTerms => match result {
                Err(err) => {
                    let err_str = format!("hc: {}", err.display_message());
                    let session_tabs = build_session_tabs(&open_snaps, None);
                    let snap = build_status_snapshot(
                        &open_sessions,
                        &win_by_hc_id,
                        None,
                        session_tabs,
                        err_str,
                    );
                    let counts = snapshot_counts(&snap);
                    self.push_reply_ok(boss_id, json!({"snapshot": snap, "counts": counts}));
                }
                Ok(listing) => {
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

                    let mut all_snaps = open_snaps.clone();
                    let mut to_fetch = VecDeque::new();
                    for m in detached_machines {
                        if let Some(cached) = self.detached_cache.get(m.as_deref(), now) {
                            for (name, snap) in cached {
                                let disp = display_session(m.as_deref(), name);
                                all_snaps.entry(disp).or_insert_with(|| snap.clone());
                            }
                        } else {
                            to_fetch.push_back(m);
                        }
                    }

                    self.fetch_next_detached_or_finish(
                        boss_id,
                        deadline,
                        open_sessions,
                        win_by_hc_id,
                        open_snaps,
                        listing,
                        all_snaps,
                        to_fetch,
                        now,
                    );
                }
            },
            HubSnapStep::FetchDetached {
                listing,
                mut all_snaps,
                pending_machines,
                current_machine,
            } => {
                let snaps = match result {
                    Ok(doc_val) => {
                        let (sessions, _) = parse_sessions_doc(&doc_val);
                        let qualified =
                            qualify_all_snapshots(&sessions, current_machine.as_deref());
                        self.detached_cache
                            .put(current_machine.as_deref(), qualified.clone(), now);
                        qualified
                    }
                    Err(_) => self
                        .detached_cache
                        .get_stale(current_machine.as_deref())
                        .cloned()
                        .unwrap_or_default(),
                };
                for (name, snap) in snaps {
                    let disp = display_session(current_machine.as_deref(), &name);
                    all_snaps.entry(disp).or_insert(snap);
                }
                self.fetch_next_detached_or_finish(
                    boss_id,
                    deadline,
                    open_sessions,
                    win_by_hc_id,
                    open_snaps,
                    listing,
                    all_snaps,
                    pending_machines,
                    now,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_next_detached_or_finish(
        &mut self,
        boss_id: u64,
        deadline: Instant,
        open_sessions: HashSet<String>,
        win_by_hc_id: HashMap<String, OpenWinInfo>,
        open_snaps: HashMap<String, Value>,
        listing: Value,
        all_snaps: HashMap<String, Value>,
        mut pending_machines: VecDeque<Option<String>>,
        now: Instant,
    ) {
        if let Some(m) = pending_machines.pop_front() {
            match self.dispatch_rpc(
                boss_id,
                deadline,
                "doc.get",
                json!({"name": SESSIONS_DOC, "on": m}),
                now,
            ) {
                Ok(rid) => {
                    self.active_ops.insert(
                        boss_id,
                        ActiveOp {
                            boss_id,
                            deadline,
                            transport_req_id: Some(rid),
                            kind: OpKind::BuildHubSnapshot {
                                open_sessions,
                                win_by_hc_id,
                                open_snaps,
                                step: HubSnapStep::FetchDetached {
                                    listing,
                                    all_snaps,
                                    pending_machines,
                                    current_machine: m,
                                },
                            },
                        },
                    );
                    return;
                }
                Err(_) => {
                    // Timeout/error fetching detached machine: proceed with what we have.
                }
            }
        }

        let terms_by_addr = listing_terms_by_addr(Some(&listing));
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
        self.push_reply_ok(boss_id, json!({"snapshot": snap, "counts": counts}));
    }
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

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn run(socket_path: Option<PathBuf>) -> io::Result<()> {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    set_nonblocking(libc::STDIN_FILENO)?;
    set_nonblocking(libc::STDOUT_FILENO)?;

    let mut core = DaemonCore::new(socket_path);
    core.start(Instant::now());

    let mut in_buf: Vec<u8> = Vec::new();
    let mut out_buf: Vec<u8> = Vec::new();
    let mut read_scratch = [0u8; 65536];
    let mut stdin_eof = false;

    loop {
        let now = Instant::now();
        core.drain_transport(now);
        while let Some(msg) = core.outbox.pop_front() {
            if let Ok(line) = serde_json::to_vec(&msg) {
                out_buf.extend_from_slice(&line);
                out_buf.push(b'\n');
            }
        }
        if !flush_fd(libc::STDOUT_FILENO, &mut out_buf)? {
            break;
        }
        if stdin_eof && out_buf.is_empty() {
            break;
        }

        let mut fds = Vec::with_capacity(3);
        let stdin_idx = if !stdin_eof {
            let idx = fds.len();
            fds.push(libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            });
            Some(idx)
        } else {
            None
        };
        let stdout_idx = if !out_buf.is_empty() {
            let idx = fds.len();
            fds.push(libc::pollfd {
                fd: libc::STDOUT_FILENO,
                events: libc::POLLOUT,
                revents: 0,
            });
            Some(idx)
        } else {
            None
        };
        let sock_idx = core.transport.raw_fd().map(|fd| {
            let mut events = libc::POLLIN;
            if core.transport.wants_write() {
                events |= libc::POLLOUT;
            }
            let idx = fds.len();
            fds.push(libc::pollfd {
                fd,
                events,
                revents: 0,
            });
            idx
        });

        let timeout_ms = if stdin_eof {
            0
        } else {
            core.transport.next_timeout_ms(Instant::now())
        };

        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }

        let now = Instant::now();

        if let Some(idx) = stdin_idx {
            let rev = fds[idx].revents;
            if rev & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
                loop {
                    let n = unsafe {
                        libc::read(
                            libc::STDIN_FILENO,
                            read_scratch.as_mut_ptr().cast::<libc::c_void>(),
                            read_scratch.len(),
                        )
                    };
                    if n > 0 {
                        in_buf.extend_from_slice(&read_scratch[..n as usize]);
                    } else if n == 0 {
                        stdin_eof = true;
                        break;
                    } else {
                        let err = io::Error::last_os_error();
                        if err.kind() == io::ErrorKind::WouldBlock {
                            break;
                        }
                        if err.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        stdin_eof = true;
                        break;
                    }
                }
                while let Some(nl) = in_buf.iter().position(|&b| b == b'\n') {
                    let line = in_buf[..nl].to_vec();
                    in_buf.drain(..=nl);
                    core.handle_line(&line, now);
                }
            }
        }

        let (sock_r, sock_w) = match sock_idx {
            Some(idx) => {
                let rev = fds[idx].revents;
                (
                    rev & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0,
                    rev & (libc::POLLOUT | libc::POLLERR) != 0,
                )
            }
            None => (false, false),
        };
        core.transport.tick(sock_r, sock_w, now);

        if let Some(idx) = stdout_idx
            && fds[idx].revents & (libc::POLLOUT | libc::POLLERR | libc::POLLHUP) != 0
            && !flush_fd(libc::STDOUT_FILENO, &mut out_buf)?
        {
            break;
        }
    }

    Ok(())
}

/// Returns `Ok(false)` on broken pipe (peer closed stdout).
fn flush_fd(fd: RawFd, buf: &mut Vec<u8>) -> io::Result<bool> {
    while !buf.is_empty() {
        let n = unsafe { libc::write(fd, buf.as_ptr().cast::<libc::c_void>(), buf.len()) };
        if n > 0 {
            buf.drain(..n as usize);
        } else if n == 0 {
            return Ok(false);
        } else {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock {
                return Ok(true);
            }
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == io::ErrorKind::BrokenPipe || err.raw_os_error() == Some(libc::EPIPE) {
                return Ok(false);
            }
            return Err(err);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::transport::{FrameDecoder, KIND_DATA, encode_frame};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixListener;
    use std::thread;

    fn write_frame(stream: &mut impl Write, ch: u32, kind: u8, payload: &[u8]) {
        let f = encode_frame(ch, kind, payload).unwrap();
        stream.write_all(&f).unwrap();
        stream.flush().unwrap();
    }

    fn pump_until_outbox(core: &mut DaemonCore, predicate: impl Fn(&VecDeque<Value>) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            let now = Instant::now();
            core.transport.tick(true, true, now);
            core.drain_transport(now);
            if predicate(&core.outbox) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for daemon outbox; current={:?}",
            core.outbox
        );
    }

    #[test]
    fn end_to_end_framed_rpc_events_store_cas_and_snapshot() {
        let sock_path = std::env::temp_dir().join(format!(
            "kitty-herdr-daemon-test-{}-{}.sock",
            std::process::id(),
            fastrand::u64(..)
        ));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());

            // 1. Hello line
            let mut hello_line = String::new();
            reader.read_line(&mut hello_line).unwrap();
            let hello: Value = serde_json::from_str(&hello_line).unwrap();
            assert_eq!(hello["method"], "hello");
            conn.write_all(br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true}}"#)
                .unwrap();
            conn.write_all(b"\n").unwrap();
            conn.flush().unwrap();

            // 2. Framed loop
            let mut dec = FrameDecoder::default();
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
            let mut buf = [0u8; 8192];

            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                dec.feed(&buf[..n]);
                for (ch, kind, payload) in dec.decode_all().unwrap() {
                    if ch != 0 || kind != KIND_DATA {
                        continue;
                    }
                    let req: Value = serde_json::from_slice(&payload).unwrap();
                    let id = req["id"].as_u64().unwrap();
                    let method = req["method"].as_str().unwrap();
                    let params = &req["params"];

                    let reply = match method {
                        "events.subscribe" => {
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
                            write_frame(&mut conn, 0, KIND_DATA, &serde_json::to_vec(&r).unwrap());
                            // Push an urgent status event on channel 7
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
                            write_frame(&mut conn, 7, KIND_DATA, &line);
                            continue;
                        }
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
                    write_frame(
                        &mut conn,
                        0,
                        KIND_DATA,
                        &serde_json::to_vec(&reply).unwrap(),
                    );
                }
            }
        });

        let mut core = DaemonCore::new(Some(sock_path.clone()));
        core.transport.disable_auto_start();
        core.start(Instant::now());

        // Wait for urgent bell event from status push
        pump_until_outbox(&mut core, |q| q.iter().any(|v| v["event"] == "bell"));
        assert!(
            core.outbox
                .iter()
                .any(|v| v["event"] == "bell" && v["addr"] == "t1")
        );
        assert!(
            core.outbox
                .iter()
                .any(|v| v["event"] == "ui_dirty" && v["bar"] == true)
        );
        core.outbox.clear();

        // Instant in-memory event_state query
        core.handle_line(
            br#"{"id":1,"op":"event_state","addr":"t1"}"#,
            Instant::now(),
        );
        let ev_reply = core.outbox.pop_front().unwrap();
        assert_eq!(ev_reply["id"], 1);
        assert_eq!(ev_reply["result"]["session"], "dev");
        assert_eq!(ev_reply["result"]["lost_or_restarted"], false);

        // Build Hub snapshot (fetches terminal.list + detached doc.get)
        core.handle_line(
            br#"{"id":2,"op":"build_hub_snapshot","open_sessions":["dev"],"win_by_hc_id":{"t1":{"window_id":5,"tab_title":"code","window_title":"nvim","session":"dev"}},"open_snaps":{}}"#,
            Instant::now(),
        );
        pump_until_outbox(&mut core, |q| q.iter().any(|v| v["id"] == 2));
        let snap_reply = core.outbox.iter().find(|v| v["id"] == 2).unwrap().clone();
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
        core.outbox.clear();

        // Store save with CAS conflict retry
        core.handle_line(
            br#"{"id":3,"op":"store_save_snapshot","machine":null,"name":"dev","snapshot":{"active_tab_index":0,"tabs":[{"title":"t","layout":"splits","enabled_layouts":["splits","stack"],"layout_state":null,"active_hc_id":"t1","windows":[{"hc_id":"t1","kitty_window_id":5}]}]},"touch":true}"#,
            Instant::now(),
        );
        pump_until_outbox(&mut core, |q| q.iter().any(|v| v["id"] == 3));
        let save_reply = core.outbox.iter().find(|v| v["id"] == 3).unwrap().clone();
        assert_eq!(save_reply["ok"], true);
        assert_eq!(save_reply["result"], json!(true));

        drop(core);
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}
