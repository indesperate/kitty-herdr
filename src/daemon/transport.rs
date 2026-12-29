use bytes::{Buf, BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep, sleep_until, timeout};
use tokio_util::codec::{Decoder, Encoder, Framed, FramedParts};

pub(crate) const PROTOCOL_GENERATION: u64 = 1;
const FRAME_HEADER_SIZE: usize = 9;
const MAX_FRAME_PAYLOAD: usize = 16 << 20;
pub(super) const KIND_DATA: u8 = 0;
const KIND_CREDIT: u8 = 1;
const KIND_CLOSE: u8 = 2;
const LIVENESS_TIMEOUT: Duration = Duration::from_secs(45);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(8);
const BACKOFF_INITIAL: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
const AUTO_START_COOLDOWN: Duration = Duration::from_secs(2);
const HELLO_MAX_LINE: usize = 1 << 20;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RpcError {
    class: &'static str,
    kind: String,
    message: String,
    hint: String,
}

impl RpcError {
    pub(super) fn rpc(
        kind: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            class: "rpc",
            kind: kind.into(),
            message: message.into(),
            hint: hint.into(),
        }
    }

    pub(super) fn connection(message: impl Into<String>) -> Self {
        Self {
            class: "connection",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub(super) fn timeout(message: impl Into<String>) -> Self {
        Self {
            class: "timeout",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub(super) fn value(message: impl Into<String>) -> Self {
        Self {
            class: "value",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub(super) fn runtime(message: impl Into<String>) -> Self {
        Self {
            class: "runtime",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub(super) fn is_rpc(&self) -> bool {
        self.class == "rpc"
    }

    pub(super) fn rpc_kind(&self) -> Option<&str> {
        self.is_rpc().then_some(self.kind.as_str())
    }

    pub(crate) fn display_message(&self) -> String {
        if self.hint.is_empty() {
            self.message.clone()
        } else {
            format!("{} ({})", self.message, self.hint)
        }
    }
}

pub(crate) fn parse_rpc_error(err: &Value) -> RpcError {
    if let Some(obj) = err.as_object() {
        let data = obj.get("data").and_then(Value::as_object);
        let kind = data
            .and_then(|d| d.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let hint = data
            .and_then(|d| d.get("hint"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let message = obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown RPC error")
            .to_owned();
        RpcError::rpc(kind, message, hint)
    } else {
        RpcError::rpc("", err.to_string(), "")
    }
}

#[derive(Debug, Clone)]
pub(super) struct Frame {
    pub(super) channel: u32,
    pub(super) kind: u8,
    pub(super) payload: Bytes,
}

pub(super) struct FrameCodec;

impl Decoder for FrameCodec {
    type Item = Frame;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        if src.len() < FRAME_HEADER_SIZE {
            return Ok(None);
        }
        let len = u32::from_le_bytes(src[5..9].try_into().unwrap()) as usize;
        if len > MAX_FRAME_PAYLOAD {
            src.clear();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Frame {len} exceeds {MAX_FRAME_PAYLOAD}"),
            ));
        }
        if src.len() < FRAME_HEADER_SIZE + len {
            src.reserve(FRAME_HEADER_SIZE + len - src.len());
            return Ok(None);
        }
        let channel = src.get_u32_le();
        let kind = src.get_u8();
        let _ = src.get_u32_le();
        let payload = src.split_to(len).freeze();
        Ok(Some(Frame {
            channel,
            kind,
            payload,
        }))
    }
}

impl Encoder<Frame> for FrameCodec {
    type Error = io::Error;

    fn encode(&mut self, item: Frame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        if item.payload.len() > MAX_FRAME_PAYLOAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Frame payload {} exceeds {}",
                    item.payload.len(),
                    MAX_FRAME_PAYLOAD
                ),
            ));
        }
        dst.reserve(FRAME_HEADER_SIZE + item.payload.len());
        dst.put_u32_le(item.channel);
        dst.put_u8(item.kind);
        dst.put_u32_le(item.payload.len() as u32);
        dst.put_slice(&item.payload);
        Ok(())
    }
}

fn is_bad_session_char(c: char) -> bool {
    (c as u32) < 32
        || (c as u32) == 127
        || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

pub(crate) fn resolve_socket_path() -> Result<PathBuf, String> {
    let raw_session = env::var("HC_SESSION").unwrap_or_default();
    let session = raw_session.trim();
    let session = if session.is_empty() {
        "default"
    } else {
        session
    };
    if matches!(session, "." | "..") || session.chars().any(is_bad_session_char) {
        return Err(format!("Invalid HC_SESSION {session:?}"));
    }
    for var in ["HC_SOCKET", "HERDR_SOCKET"] {
        if let Ok(hc_sock) = env::var(var) {
            let trimmed = hc_sock.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed));
            }
        }
    }
    if let Some(cfg_home) = dirs::config_dir()
        && let Ok(raw) = fs::read_to_string(cfg_home.join("herdr-core").join("config.toml"))
        && let Ok(parsed) = raw.parse::<toml::Table>()
        && let Some(val) = parsed.get("socket").and_then(toml::Value::as_str)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    if let Some(runtime_dir) = dirs::runtime_dir() {
        return Ok(runtime_dir
            .join("herdr-core")
            .join(format!("{session}.sock")));
    }
    let uid = rustix::process::geteuid().as_raw();
    let run_user = PathBuf::from(format!("/run/user/{uid}"));
    if run_user.is_dir() {
        return Ok(run_user.join("herdr-core").join(format!("{session}.sock")));
    }
    let tmp_sock = PathBuf::from(format!("/tmp/herdr-core-{uid}")).join(format!("{session}.sock"));
    if tmp_sock.exists() {
        return Ok(tmp_sock);
    }
    let state_home = dirs::state_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("state")))
        .unwrap_or_else(|| PathBuf::from(".local/state"));
    Ok(state_home
        .join("herdr-core")
        .join(session)
        .join(format!("{session}.sock")))
}

pub(crate) fn find_hc_binary() -> Option<PathBuf> {
    for name in ["hc", "herdr-core"] {
        if let Ok(found) = which::which(name) {
            return Some(found);
        }
        if let Some(home) = dirs::home_dir() {
            let local = home.join(".local").join("bin").join(name);
            if local.is_file() {
                return Some(local);
            }
        }
    }
    None
}

fn is_read_only_method(method: &str) -> bool {
    matches!(
        method,
        "terminal.list" | "terminal.get" | "doc.get" | "machine.list"
    )
}

#[derive(Debug)]
pub(super) enum TransportEvent {
    Connected { hello: Value, is_reconnect: bool },
    Event { msg: Value, is_reconnect: bool },
    Log(String),
}

struct PendingRpc {
    method: String,
    params: Value,
    reply: Option<oneshot::Sender<Result<Value, RpcError>>>,
}

pub(super) struct TransportHandle {
    cmd_tx: mpsc::UnboundedSender<PendingRpc>,
}

impl TransportHandle {
    async fn rpc_once(
        &self,
        method: &str,
        params: Value,
        call_timeout: Duration,
    ) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PendingRpc {
                method: method.to_owned(),
                params,
                reply: Some(tx),
            })
            .map_err(|_| RpcError::connection("herdr-core transport is closed"))?;
        match timeout(call_timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(RpcError::connection("herdr-core transport closed")),
            Err(_) => Err(RpcError::timeout(format!("herdr RPC {method} timed out"))),
        }
    }

    pub(super) async fn call(
        &self,
        method: &str,
        params: Value,
        call_timeout: Duration,
    ) -> Result<Value, RpcError> {
        if is_read_only_method(method) {
            match self.rpc_once(method, params.clone(), call_timeout).await {
                Err(err) if err.class == "connection" => {
                    self.rpc_once(method, params, call_timeout).await
                }
                other => other,
            }
        } else {
            self.rpc_once(method, params, call_timeout).await
        }
    }

    pub(super) fn call_fire_and_forget(&self, method: &str, params: Value) {
        let _ = self.cmd_tx.send(PendingRpc {
            method: method.to_owned(),
            params,
            reply: None,
        });
    }
}

pub(super) fn spawn_transport(
    socket_path_override: Option<PathBuf>,
    auto_start_enabled: bool,
) -> (TransportHandle, mpsc::UnboundedReceiver<TransportEvent>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    tokio::task::spawn_local(run_transport_actor(
        socket_path_override,
        auto_start_enabled,
        cmd_rx,
        ev_tx,
    ));
    (TransportHandle { cmd_tx }, ev_rx)
}

async fn run_transport_actor(
    socket_path_override: Option<PathBuf>,
    auto_start_enabled: bool,
    mut cmd_rx: mpsc::UnboundedReceiver<PendingRpc>,
    ev_tx: mpsc::UnboundedSender<TransportEvent>,
) {
    let mut backoff = BACKOFF_INITIAL;
    let mut subscribed_once = false;
    let mut queued: Vec<PendingRpc> = Vec::new();
    let mut daemon_proc: Option<Child> = None;
    let mut last_start_at: Option<Instant> = None;

    loop {
        if let Some(child) = daemon_proc.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            daemon_proc = None;
        }

        let retry_delay = match resolve_or_connect(
            &socket_path_override,
            auto_start_enabled,
            &mut daemon_proc,
            &mut last_start_at,
            &ev_tx,
        )
        .await
        {
            Some(stream) => match perform_hello(stream).await {
                Ok((framed, hello)) => {
                    backoff = BACKOFF_INITIAL;
                    let _ = ev_tx.send(TransportEvent::Connected {
                        hello,
                        is_reconnect: subscribed_once,
                    });
                    let keep_running = run_framed_session(
                        framed,
                        &mut cmd_rx,
                        &mut queued,
                        &ev_tx,
                        &mut subscribed_once,
                    )
                    .await;
                    if !keep_running {
                        break;
                    }
                    backoff
                }
                Err(err) => {
                    let _ = ev_tx.send(TransportEvent::Log(format!(
                        "herdr-core handshake failed: {}",
                        err.display_message()
                    )));
                    fail_queued(&mut queued, &err);
                    BACKOFF_MAX
                }
            },
            None => backoff,
        };

        if !sleep_or_queue(retry_delay, &mut cmd_rx, &mut queued).await {
            break;
        }
        if retry_delay == backoff {
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }
}

async fn resolve_or_connect(
    socket_path_override: &Option<PathBuf>,
    auto_start_enabled: bool,
    daemon_proc: &mut Option<Child>,
    last_start_at: &mut Option<Instant>,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) -> Option<UnixStream> {
    let path = match socket_path_override {
        Some(p) => p.clone(),
        None => match resolve_socket_path() {
            Ok(p) => p,
            Err(msg) => {
                let _ = ev_tx.send(TransportEvent::Log(msg));
                return None;
            }
        },
    };

    match timeout(HANDSHAKE_TIMEOUT, UnixStream::connect(&path)).await {
        Ok(Ok(s)) => Some(s),
        Ok(Err(err)) => {
            if auto_start_enabled
                && matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                )
            {
                maybe_auto_start(daemon_proc, last_start_at, ev_tx);
            }
            None
        }
        Err(_) => None,
    }
}

fn maybe_auto_start(
    daemon_proc: &mut Option<Child>,
    last_start_at: &mut Option<Instant>,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) {
    let now = Instant::now();
    let cooldown_ok = last_start_at
        .map(|t| now.duration_since(t) >= AUTO_START_COOLDOWN)
        .unwrap_or(true);
    if daemon_proc.is_some() || !cooldown_ok {
        return;
    }
    *last_start_at = Some(now);
    if let Some(hc) = find_hc_binary() {
        match Command::new(hc)
            .args(["server", "start"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => *daemon_proc = Some(child),
            Err(e) => {
                let _ = ev_tx.send(TransportEvent::Log(format!("herdr auto-start failed: {e}")));
            }
        }
    }
}

/// Wait for `delay` while accepting queued commands; returns `false` if all handles dropped.
async fn sleep_or_queue(
    delay: Duration,
    cmd_rx: &mut mpsc::UnboundedReceiver<PendingRpc>,
    queued: &mut Vec<PendingRpc>,
) -> bool {
    let wake = sleep(delay);
    tokio::pin!(wake);
    loop {
        tokio::select! {
            () = &mut wake => return true,
            maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                Some(cmd) => {
                    if cmd.reply.as_ref().is_none_or(|tx| !tx.is_closed()) {
                        queued.push(cmd);
                    }
                }
                None => return false,
            }
        }
    }
}

fn fail_queued(queued: &mut Vec<PendingRpc>, err: &RpcError) {
    for cmd in queued.drain(..) {
        if let Some(tx) = cmd.reply {
            let _ = tx.send(Err(err.clone()));
        }
    }
}

async fn perform_hello(
    stream: UnixStream,
) -> Result<(Framed<UnixStream, FrameCodec>, Value), RpcError> {
    let mut reader = BufReader::new(stream);
    let mut hello = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "hello",
        "params": {"generation": PROTOCOL_GENERATION, "framed": true},
    }))
    .unwrap_or_default();
    hello.push(b'\n');

    timeout(HANDSHAKE_TIMEOUT, async {
        reader
            .get_mut()
            .write_all(&hello)
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core write failed: {e}")))?;

        let mut line = Vec::new();
        let n = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core read failed: {e}")))?;
        if n == 0 {
            return Err(RpcError::connection("herdr-core closed connection"));
        }
        if line.len() > HELLO_MAX_LINE {
            return Err(RpcError::runtime("Hello line exceeded 1 MiB"));
        }
        if line.ends_with(b"\n") {
            line.pop();
        }
        let resp: Value = serde_json::from_slice(&line)
            .map_err(|e| RpcError::runtime(format!("Invalid hello response: {e}")))?;
        let obj = resp
            .as_object()
            .ok_or_else(|| RpcError::runtime("Hello response must be an object"))?;
        if let Some(err) = obj.get("error") {
            return Err(parse_rpc_error(err));
        }
        let res = obj.get("result").and_then(Value::as_object);
        let generation = res
            .and_then(|r| r.get("generation"))
            .and_then(Value::as_u64);
        if generation != Some(PROTOCOL_GENERATION) {
            return Err(RpcError::rpc(
                "unsupported_generation",
                format!("herdr-core protocol generation {generation:?} not supported"),
                format!("client expects generation {PROTOCOL_GENERATION}"),
            ));
        }
        if res.and_then(|r| r.get("framed")).and_then(Value::as_bool) != Some(true) {
            return Err(RpcError::rpc(
                "unsupported_generation",
                "herdr-core did not negotiate framed mode",
                "upgrade herdr-core to a version with framed transport support",
            ));
        }
        let hello_result = obj.get("result").cloned().unwrap_or_else(|| json!({}));

        let leftover = reader.buffer().to_vec();
        let stream = reader.into_inner();
        let mut parts = FramedParts::new(stream, FrameCodec);
        parts.read_buf.extend_from_slice(&leftover);
        Ok((Framed::from_parts(parts), hello_result))
    })
    .await
    .map_err(|_| RpcError::timeout("herdr-core hello handshake timed out"))?
}

struct SessionState {
    next_id: u64,
    pending: HashMap<u64, Option<oneshot::Sender<Result<Value, RpcError>>>>,
    sub_req_id: Option<u64>,
    event_channel: Option<u32>,
    event_buf: Vec<u8>,
    min_seq: u64,
    unknown_frames: HashMap<u32, Vec<(u8, Bytes)>>,
    unknown_bytes: usize,
}

impl SessionState {
    fn new() -> Self {
        Self {
            next_id: 0,
            pending: HashMap::new(),
            sub_req_id: None,
            event_channel: None,
            event_buf: Vec::new(),
            min_seq: 0,
            unknown_frames: HashMap::new(),
            unknown_bytes: 0,
        }
    }

    fn fail_all(&mut self, err: &RpcError) {
        for (_, tx) in self.pending.drain() {
            if let Some(tx) = tx {
                let _ = tx.send(Err(err.clone()));
            }
        }
    }

    fn take_unknown_channel(&mut self, ch: u32) -> Vec<(u8, Bytes)> {
        let buffered = self.unknown_frames.remove(&ch).unwrap_or_default();
        let removed_bytes: usize = buffered.iter().map(|(_, p)| p.len()).sum();
        self.unknown_bytes = self.unknown_bytes.saturating_sub(removed_bytes);
        if self.sub_req_id.is_none() {
            self.unknown_frames.clear();
            self.unknown_bytes = 0;
        }
        buffered
    }
}

async fn send_rpc_frame(
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    method: &str,
    params: Value,
    reply: Option<oneshot::Sender<Result<Value, RpcError>>>,
) -> io::Result<u64> {
    st.next_id += 1;
    let id = st.next_id;
    let payload = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .unwrap_or_default();
    st.pending.insert(id, reply);
    framed
        .send(Frame {
            channel: 0,
            kind: KIND_DATA,
            payload: Bytes::from(payload),
        })
        .await?;
    Ok(id)
}

/// Runs one established framed connection. Returns `false` if command channel closed (shutdown).
async fn run_framed_session(
    mut framed: Framed<UnixStream, FrameCodec>,
    cmd_rx: &mut mpsc::UnboundedReceiver<PendingRpc>,
    queued: &mut Vec<PendingRpc>,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
    subscribed_once: &mut bool,
) -> bool {
    let mut st = SessionState::new();
    let mut last_heard = tokio::time::Instant::now();

    // Subscribe to events immediately.
    match send_rpc_frame(&mut framed, &mut st, "events.subscribe", json!({}), None).await {
        Ok(id) => st.sub_req_id = Some(id),
        Err(e) => {
            let err = RpcError::connection(format!("herdr-core write failed: {e}"));
            st.fail_all(&err);
            return true;
        }
    }

    // Flush calls that arrived while connecting.
    for cmd in queued.drain(..) {
        if cmd.reply.as_ref().is_some_and(|tx| tx.is_closed()) {
            continue;
        }
        if let Err(e) =
            send_rpc_frame(&mut framed, &mut st, &cmd.method, cmd.params, cmd.reply).await
        {
            let err = RpcError::connection(format!("herdr-core write failed: {e}"));
            st.fail_all(&err);
            return true;
        }
    }

    loop {
        let liveness_deadline = if st.event_channel.is_some() {
            last_heard + LIVENESS_TIMEOUT
        } else {
            last_heard + DEFAULT_CALL_TIMEOUT
        };

        tokio::select! {
            maybe_frame = framed.next() => {
                let frame = match maybe_frame {
                    Some(Ok(f)) => f,
                    Some(Err(e)) => {
                        let msg = format!("herdr-core read/framing error: {e}");
                        let _ = ev_tx.send(TransportEvent::Log(msg.clone()));
                        st.fail_all(&RpcError::connection(msg));
                        return true;
                    }
                    None => {
                        st.fail_all(&RpcError::connection("herdr-core closed connection"));
                        return true;
                    }
                };
                last_heard = tokio::time::Instant::now();
                if let Err(err) = handle_incoming_frame(
                    frame,
                    &mut framed,
                    &mut st,
                    ev_tx,
                    subscribed_once,
                ).await {
                    st.fail_all(&err);
                    return true;
                }
            }

            maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                Some(cmd) => {
                    if cmd.reply.as_ref().is_some_and(|tx| tx.is_closed()) {
                        continue;
                    }
                    if let Err(e) = send_rpc_frame(&mut framed, &mut st, &cmd.method, cmd.params, cmd.reply).await {
                        let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                        st.fail_all(&err);
                        return true;
                    }
                }
                None => {
                    st.fail_all(&RpcError::connection("herdr-core transport closed"));
                    return false;
                }
            },

            () = sleep_until(liveness_deadline) => {
                let msg = if st.event_channel.is_some() {
                    "herdr-core connection timed out (no heartbeat)"
                } else {
                    "herdr-core events.subscribe timed out"
                };
                st.fail_all(&RpcError::timeout(msg));
                return true;
            }
        }
    }
}

async fn handle_incoming_frame(
    frame: Frame,
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
    subscribed_once: &mut bool,
) -> Result<(), RpcError> {
    if frame.channel == 0 {
        if frame.kind == KIND_CLOSE {
            return Err(RpcError::connection("herdr-core closed control channel"));
        }
        if frame.kind != KIND_DATA {
            return Ok(());
        }
        let resp: Value = match serde_json::from_slice(&frame.payload) {
            Ok(v) => v,
            Err(e) => {
                let _ = ev_tx.send(TransportEvent::Log(format!(
                    "herdr-core malformed reply: {e}"
                )));
                return Ok(());
            }
        };
        let Some(req_id) = resp.get("id").and_then(Value::as_u64) else {
            return Ok(());
        };
        let Some(reply_tx) = st.pending.remove(&req_id) else {
            return Ok(());
        };
        if Some(req_id) == st.sub_req_id {
            st.sub_req_id = None;
            handle_subscribe_reply(resp, framed, st, ev_tx, subscribed_once).await?;
        } else if let Some(tx) = reply_tx {
            let out = match resp.get("error") {
                Some(err) => Err(parse_rpc_error(err)),
                None => Ok(resp.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(out);
        }
        return Ok(());
    }

    if Some(frame.channel) == st.event_channel {
        handle_event_frame(frame.channel, frame.kind, &frame.payload, framed, st, ev_tx).await?;
    } else if st.sub_req_id.is_some() {
        if st.unknown_bytes + frame.payload.len() > MAX_FRAME_PAYLOAD {
            return Err(RpcError::runtime("unknown channel buffer overflowed"));
        }
        st.unknown_bytes += frame.payload.len();
        st.unknown_frames
            .entry(frame.channel)
            .or_default()
            .push((frame.kind, frame.payload));
    }
    Ok(())
}

async fn handle_subscribe_reply(
    resp: Value,
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
    subscribed_once: &mut bool,
) -> Result<(), RpcError> {
    if let Some(err_val) = resp.get("error") {
        let err = parse_rpc_error(err_val);
        let _ = ev_tx.send(TransportEvent::Log(format!(
            "herdr-core events.subscribe failed: {}",
            err.display_message()
        )));
        return Err(err);
    }
    let res = resp.get("result").and_then(Value::as_object);
    let ch = res
        .and_then(|r| r.get("channel"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    let Some(ch) = ch else {
        let err = RpcError::runtime("herdr-core events.subscribe returned invalid channel");
        let _ = ev_tx.send(TransportEvent::Log(err.message.clone()));
        return Err(err);
    };
    let seq = res
        .and_then(|r| r.get("seq"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let terminals = res
        .and_then(|r| r.get("terminals"))
        .cloned()
        .unwrap_or_else(|| json!([]));

    let is_reconnect = *subscribed_once;
    *subscribed_once = true;
    st.event_channel = Some(ch);
    st.min_seq = seq;
    st.event_buf.clear();
    let _ = ev_tx.send(TransportEvent::Event {
        msg: json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {"seq": seq, "terminals": terminals},
        }),
        is_reconnect,
    });

    let buffered = st.take_unknown_channel(ch);
    for (kind, payload) in buffered {
        if st.event_channel == Some(ch) {
            handle_event_frame(ch, kind, &payload, framed, st, ev_tx).await?;
        }
    }
    Ok(())
}

async fn handle_event_frame(
    ch: u32,
    kind: u8,
    payload: &[u8],
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) -> Result<(), RpcError> {
    if kind == KIND_CLOSE {
        st.event_channel = None;
        st.event_buf.clear();
        let id = send_rpc_frame(framed, st, "events.subscribe", json!({}), None)
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core write failed: {e}")))?;
        st.sub_req_id = Some(id);
        return Ok(());
    }
    if kind != KIND_DATA {
        return Ok(());
    }
    if st.event_buf.len() + payload.len() > MAX_FRAME_PAYLOAD {
        return Err(RpcError::runtime("event stream line exceeded max payload"));
    }
    st.event_buf.extend_from_slice(payload);
    let mut start = 0usize;
    while let Some(rel_nl) = st.event_buf[start..].iter().position(|&b| b == b'\n') {
        let end = start + rel_nl;
        let line = &st.event_buf[start..end];
        start = end + 1;
        if line.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(obj) = msg.as_object() else {
            continue;
        };
        let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
        let seq = obj
            .get("params")
            .and_then(|p| p.get("seq"))
            .and_then(Value::as_u64);
        match method {
            "heartbeat" => {}
            "missed" => {
                if let Some(s) = seq {
                    st.min_seq = s;
                }
                let _ = ev_tx.send(TransportEvent::Event {
                    msg,
                    is_reconnect: false,
                });
            }
            "event" => {
                if let Some(s) = seq
                    && s <= st.min_seq
                {
                    continue;
                }
                let _ = ev_tx.send(TransportEvent::Event {
                    msg,
                    is_reconnect: false,
                });
            }
            _ => {}
        }
    }
    if start > 0 {
        st.event_buf.drain(..start);
    }
    if !payload.is_empty() {
        send_credit(framed, ch, payload.len()).await?;
    }
    Ok(())
}

async fn send_credit(
    framed: &mut Framed<UnixStream, FrameCodec>,
    ch: u32,
    mut amt: usize,
) -> Result<(), RpcError> {
    while amt > 0 {
        let chunk = amt.min(u32::MAX as usize) as u32;
        framed
            .send(Frame {
                channel: ch,
                kind: KIND_CREDIT,
                payload: Bytes::copy_from_slice(&chunk.to_le_bytes()),
            })
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core write failed: {e}")))?;
        amt -= chunk as usize;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_codec_round_trips_partial_chunks_and_rejects_oversized_frames() {
        let mut codec = FrameCodec;
        let mut wire = BytesMut::new();
        codec
            .encode(
                Frame {
                    channel: 0,
                    kind: KIND_DATA,
                    payload: Bytes::from_static(br#"{"id":1}"#),
                },
                &mut wire,
            )
            .unwrap();
        codec
            .encode(
                Frame {
                    channel: 7,
                    kind: KIND_CREDIT,
                    payload: Bytes::copy_from_slice(&128u32.to_le_bytes()),
                },
                &mut wire,
            )
            .unwrap();

        let mut recv = BytesMut::new();
        let mut decoded = Vec::new();
        for &byte in wire.iter() {
            recv.put_u8(byte);
            while let Some(frame) = codec.decode(&mut recv).unwrap() {
                decoded.push(frame);
            }
        }
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].channel, 0);
        assert_eq!(decoded[0].kind, KIND_DATA);
        assert_eq!(&decoded[0].payload[..], br#"{"id":1}"#);
        assert_eq!(decoded[1].channel, 7);
        assert_eq!(decoded[1].kind, KIND_CREDIT);
        assert_eq!(&decoded[1].payload[..], &128u32.to_le_bytes());

        // Reject oversized encode.
        let mut huge_out = BytesMut::new();
        let err = codec
            .encode(
                Frame {
                    channel: 0,
                    kind: KIND_DATA,
                    payload: Bytes::from(vec![0u8; MAX_FRAME_PAYLOAD + 1]),
                },
                &mut huge_out,
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        // Reject oversized decode header and clear tainted buffer.
        let mut bad_hdr = BytesMut::new();
        bad_hdr.put_u32_le(0);
        bad_hdr.put_u8(KIND_DATA);
        bad_hdr.put_u32_le((MAX_FRAME_PAYLOAD as u32) + 1);
        let err = codec.decode(&mut bad_hdr).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(bad_hdr.is_empty());
    }
}
