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

pub const PROTOCOL_GENERATION: u64 = 1;
pub const FRAME_HEADER_SIZE: usize = 9;
pub const MAX_FRAME_PAYLOAD: usize = 16 << 20;
pub const KIND_DATA: u8 = 0;
pub const KIND_CREDIT: u8 = 1;
pub const KIND_CLOSE: u8 = 2;
pub const KIND_RESIZE: u8 = 3;
pub const KIND_FACTS: u8 = 5;
pub const KIND_SIZE_CONTROL: u8 = 7;
pub const CREDIT_THRESHOLD: usize = 64 * 1024;
pub const LIVENESS_TIMEOUT: Duration = Duration::from_secs(45);
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(8);
pub const BACKOFF_INITIAL: Duration = Duration::from_millis(250);
pub const BACKOFF_MAX: Duration = Duration::from_secs(5);
const AUTO_START_COOLDOWN: Duration = Duration::from_secs(2);
const HELLO_MAX_LINE: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RpcError {
    pub class: &'static str,
    pub kind: String,
    pub message: String,
    pub hint: String,
}

impl RpcError {
    pub fn rpc(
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

    pub fn connection(message: impl Into<String>) -> Self {
        Self {
            class: "connection",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            class: "timeout",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub fn value(message: impl Into<String>) -> Self {
        Self {
            class: "value",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self {
            class: "runtime",
            kind: String::new(),
            message: message.into(),
            hint: String::new(),
        }
    }

    pub fn display_message(&self) -> String {
        if self.hint.is_empty() {
            self.message.clone()
        } else {
            format!("{} ({})", self.message, self.hint)
        }
    }
}

pub fn parse_rpc_error(err: &Value) -> RpcError {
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
pub struct Frame {
    pub channel: u32,
    pub kind: u8,
    pub payload: Bytes,
}

#[derive(Default)]
pub struct FrameCodec;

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

pub fn resolve_socket_path() -> Result<PathBuf, String> {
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

pub fn find_hc_binary() -> Option<PathBuf> {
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

pub fn is_read_only_method(method: &str) -> bool {
    matches!(
        method,
        "terminal.list" | "terminal.get" | "doc.get" | "machine.list"
    )
}

#[derive(Debug)]
pub enum PeekStreamEvent {
    Opened {
        stream_id: u64,
        addr: String,
        cols: u16,
        rows: u16,
        interactive: bool,
    },
    Data {
        stream_id: u64,
        bytes: Bytes,
    },
    Resize {
        stream_id: u64,
        cols: u16,
        rows: u16,
    },
    Closed {
        stream_id: u64,
        reason: String,
    },
    AttachFailed {
        stream_id: u64,
        addr: String,
        error: RpcError,
    },
}

#[derive(Debug)]
pub enum TransportEvent {
    Connected { hello: Value, is_reconnect: bool },
    Event { msg: Value, is_reconnect: bool },
    Peek(PeekStreamEvent),
    Log(String),
}

struct PendingRpc {
    method: String,
    params: Value,
    reply: Option<oneshot::Sender<Result<Value, RpcError>>>,
}

enum TransportCmd {
    Rpc(PendingRpc),
    PeekStart {
        stream_id: u64,
        addr: String,
        cols: u16,
        rows: u16,
        history: u32,
        use_size_control: bool,
    },
    PeekInput {
        stream_id: u64,
        data: Bytes,
    },
    PeekStop {
        stream_id: u64,
    },
}

#[derive(Clone)]
pub struct TransportHandle {
    cmd_tx: mpsc::UnboundedSender<TransportCmd>,
}

impl TransportHandle {
    pub async fn rpc_once(
        &self,
        method: &str,
        params: Value,
        call_timeout: Duration,
    ) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(TransportCmd::Rpc(PendingRpc {
                method: method.to_owned(),
                params,
                reply: Some(tx),
            }))
            .map_err(|_| RpcError::connection("herdr-core transport is closed"))?;
        match timeout(call_timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(RpcError::connection("herdr-core transport closed")),
            Err(_) => Err(RpcError::timeout(format!("herdr RPC {method} timed out"))),
        }
    }

    pub async fn call(
        &self,
        method: &str,
        params: Value,
        call_timeout: Duration,
    ) -> Result<Value, RpcError> {
        match self.rpc_once(method, params.clone(), call_timeout).await {
            Err(err) if err.class == "connection" && is_read_only_method(method) => {
                self.rpc_once(method, params, call_timeout).await
            }
            other => other,
        }
    }

    pub fn call_fire_and_forget(&self, method: &str, params: Value) {
        let _ = self.cmd_tx.send(TransportCmd::Rpc(PendingRpc {
            method: method.to_owned(),
            params,
            reply: None,
        }));
    }

    pub fn peek_start(
        &self,
        stream_id: u64,
        addr: String,
        cols: u16,
        rows: u16,
        history: u32,
        use_size_control: bool,
    ) {
        let _ = self.cmd_tx.send(TransportCmd::PeekStart {
            stream_id,
            addr,
            cols,
            rows,
            history,
            use_size_control,
        });
    }

    pub fn peek_input(&self, stream_id: u64, data: Bytes) {
        let _ = self
            .cmd_tx
            .send(TransportCmd::PeekInput { stream_id, data });
    }

    pub fn peek_stop(&self, stream_id: u64) {
        let _ = self.cmd_tx.send(TransportCmd::PeekStop { stream_id });
    }
}

pub fn spawn_transport(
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
    mut cmd_rx: mpsc::UnboundedReceiver<TransportCmd>,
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

        let path = match &socket_path_override {
            Some(p) => p.clone(),
            None => match resolve_socket_path() {
                Ok(p) => p,
                Err(msg) => {
                    let _ = ev_tx.send(TransportEvent::Log(msg));
                    if !sleep_or_queue(backoff, &mut cmd_rx, &mut queued, &ev_tx).await {
                        break;
                    }
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    continue;
                }
            },
        };

        let stream = match timeout(HANDSHAKE_TIMEOUT, UnixStream::connect(&path)).await {
            Ok(Ok(s)) => s,
            Ok(Err(err)) => {
                if auto_start_enabled
                    && matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    )
                {
                    maybe_auto_start(&mut daemon_proc, &mut last_start_at, &ev_tx);
                }
                if !sleep_or_queue(backoff, &mut cmd_rx, &mut queued, &ev_tx).await {
                    break;
                }
                backoff = (backoff * 2).min(BACKOFF_MAX);
                continue;
            }
            Err(_) => {
                if !sleep_or_queue(backoff, &mut cmd_rx, &mut queued, &ev_tx).await {
                    break;
                }
                backoff = (backoff * 2).min(BACKOFF_MAX);
                continue;
            }
        };

        let (framed, hello) = match perform_hello(stream).await {
            Ok(res) => res,
            Err(err) => {
                let _ = ev_tx.send(TransportEvent::Log(format!(
                    "herdr-core handshake failed: {}",
                    err.display_message()
                )));
                fail_queued(&mut queued, &err);
                if !sleep_or_queue(BACKOFF_MAX, &mut cmd_rx, &mut queued, &ev_tx).await {
                    break;
                }
                continue;
            }
        };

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
        if !sleep_or_queue(backoff, &mut cmd_rx, &mut queued, &ev_tx).await {
            break;
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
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
    cmd_rx: &mut mpsc::UnboundedReceiver<TransportCmd>,
    queued: &mut Vec<PendingRpc>,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) -> bool {
    let wake = sleep(delay);
    tokio::pin!(wake);
    loop {
        tokio::select! {
            () = &mut wake => return true,
            maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                Some(TransportCmd::Rpc(cmd)) => {
                    if cmd.reply.as_ref().is_none_or(|tx| !tx.is_closed()) {
                        queued.push(cmd);
                    }
                }
                Some(TransportCmd::PeekStart { stream_id, addr, .. }) => {
                    let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::AttachFailed {
                        stream_id,
                        addr,
                        error: RpcError::connection("herdr-core is not connected"),
                    }));
                }
                Some(TransportCmd::PeekInput { .. } | TransportCmd::PeekStop { .. }) => {}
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

struct PendingPeekAttach {
    req_id: u64,
    stream_id: u64,
    addr: String,
    cols: u16,
    rows: u16,
    interactive: bool,
    cancelled: bool,
}

struct ActivePeek {
    stream_id: u64,
    channel: u32,
}

struct SessionState {
    next_id: u64,
    pending: HashMap<u64, Option<oneshot::Sender<Result<Value, RpcError>>>>,
    sub_req_id: Option<u64>,
    event_channel: Option<u32>,
    event_buf: Vec<u8>,
    last_seq: u64,
    min_seq: u64,
    peek_pending: Option<PendingPeekAttach>,
    peek_active: Option<ActivePeek>,
    credit: HashMap<u32, usize>,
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
            last_seq: 0,
            min_seq: 0,
            peek_pending: None,
            peek_active: None,
            credit: HashMap::new(),
            unknown_frames: HashMap::new(),
            unknown_bytes: 0,
        }
    }

    fn fail_all(&mut self, err: &RpcError, ev_tx: &mpsc::UnboundedSender<TransportEvent>) {
        for (_, tx) in self.pending.drain() {
            if let Some(tx) = tx {
                let _ = tx.send(Err(err.clone()));
            }
        }
        if let Some(p) = self.peek_pending.take()
            && !p.cancelled
        {
            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::AttachFailed {
                stream_id: p.stream_id,
                addr: p.addr,
                error: err.clone(),
            }));
        }
        if let Some(a) = self.peek_active.take() {
            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::Closed {
                stream_id: a.stream_id,
                reason: err.display_message(),
            }));
        }
    }

    fn take_unknown_channel(&mut self, ch: u32) -> Vec<(u8, Bytes)> {
        let buffered = self.unknown_frames.remove(&ch).unwrap_or_default();
        let removed_bytes: usize = buffered.iter().map(|(_, p)| p.len()).sum();
        self.unknown_bytes = self.unknown_bytes.saturating_sub(removed_bytes);
        if self.sub_req_id.is_none() && self.peek_pending.is_none() {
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

async fn close_active_peek(
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
) -> io::Result<()> {
    if let Some(active) = st.peek_active.take() {
        st.credit.remove(&active.channel);
        framed
            .send(Frame {
                channel: active.channel,
                kind: KIND_CLOSE,
                payload: Bytes::from_static(b"{}"),
            })
            .await?;
    }
    Ok(())
}

/// Runs one established framed connection. Returns `false` if command channel closed (shutdown).
async fn run_framed_session(
    mut framed: Framed<UnixStream, FrameCodec>,
    cmd_rx: &mut mpsc::UnboundedReceiver<TransportCmd>,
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
            st.fail_all(&err, ev_tx);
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
            st.fail_all(&err, ev_tx);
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
                        st.fail_all(&RpcError::connection(msg), ev_tx);
                        return true;
                    }
                    None => {
                        st.fail_all(&RpcError::connection("herdr-core closed connection"), ev_tx);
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
                    st.fail_all(&err, ev_tx);
                    return true;
                }
            }

            maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                Some(TransportCmd::Rpc(cmd)) => {
                    if cmd.reply.as_ref().is_some_and(|tx| tx.is_closed()) {
                        continue;
                    }
                    if let Err(e) = send_rpc_frame(&mut framed, &mut st, &cmd.method, cmd.params, cmd.reply).await {
                        let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                        st.fail_all(&err, ev_tx);
                        return true;
                    }
                }
                Some(TransportCmd::PeekStart {
                    stream_id,
                    addr,
                    cols,
                    rows,
                    history,
                    use_size_control,
                }) => {
                    if let Some(p) = st.peek_pending.as_mut() {
                        p.cancelled = true;
                    }
                    if let Err(e) = close_active_peek(&mut framed, &mut st).await {
                        let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                        st.fail_all(&err, ev_tx);
                        return true;
                    }
                    let params = if use_size_control {
                        json!({
                            "terminal": addr,
                            "cols": cols,
                            "rows": rows,
                            "history": history,
                            "size_control": true,
                            "resumed": true,
                        })
                    } else {
                        json!({
                            "terminal": addr,
                            "cols": cols,
                            "rows": rows,
                            "history": history,
                            "observe": true,
                            "resize_notifications": true,
                        })
                    };
                    match send_rpc_frame(&mut framed, &mut st, "terminal.attach", params, None).await {
                        Ok(req_id) => {
                            st.peek_pending = Some(PendingPeekAttach {
                                req_id,
                                stream_id,
                                addr,
                                cols,
                                rows,
                                interactive: use_size_control,
                                cancelled: false,
                            });
                        }
                        Err(e) => {
                            let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::AttachFailed {
                                stream_id,
                                addr,
                                error: err.clone(),
                            }));
                            st.fail_all(&err, ev_tx);
                            return true;
                        }
                    }
                }
                Some(TransportCmd::PeekInput { stream_id, data }) => {
                    if !data.is_empty()
                        && let Some(active) = st.peek_active.as_ref()
                        && active.stream_id == stream_id
                        && let Err(e) = framed
                            .send(Frame {
                                channel: active.channel,
                                kind: KIND_DATA,
                                payload: data,
                            })
                            .await
                    {
                        let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                        st.fail_all(&err, ev_tx);
                        return true;
                    }
                }
                Some(TransportCmd::PeekStop { stream_id }) => {
                    if let Some(p) = st.peek_pending.as_mut()
                        && (stream_id == 0 || p.stream_id == stream_id)
                    {
                        p.cancelled = true;
                    }
                    let should_close = st
                        .peek_active
                        .as_ref()
                        .is_some_and(|a| stream_id == 0 || a.stream_id == stream_id);
                    if should_close
                        && let Err(e) = close_active_peek(&mut framed, &mut st).await
                    {
                        let err = RpcError::connection(format!("herdr-core write failed: {e}"));
                        st.fail_all(&err, ev_tx);
                        return true;
                    }
                }
                None => {
                    let _ = close_active_peek(&mut framed, &mut st).await;
                    st.fail_all(&RpcError::connection("herdr-core transport closed"), ev_tx);
                    return false;
                }
            },

            () = sleep_until(liveness_deadline) => {
                let msg = if st.event_channel.is_some() {
                    "herdr-core connection timed out (no heartbeat)"
                } else {
                    "herdr-core events.subscribe timed out"
                };
                st.fail_all(&RpcError::timeout(msg), ev_tx);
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
        } else if st.peek_pending.as_ref().is_some_and(|p| p.req_id == req_id) {
            if let Some(pending) = st.peek_pending.take() {
                handle_peek_attach_reply(pending, resp, framed, st, ev_tx).await?;
            }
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
    } else if st
        .peek_active
        .as_ref()
        .is_some_and(|a| a.channel == frame.channel)
    {
        handle_peek_frame(frame.channel, frame.kind, &frame.payload, framed, st, ev_tx).await?;
    } else if st.sub_req_id.is_some() || st.peek_pending.is_some() {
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

async fn handle_peek_attach_reply(
    pending: PendingPeekAttach,
    resp: Value,
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) -> Result<(), RpcError> {
    if let Some(err_val) = resp.get("error") {
        let _ = st.take_unknown_channel(0);
        if !pending.cancelled {
            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::AttachFailed {
                stream_id: pending.stream_id,
                addr: pending.addr,
                error: parse_rpc_error(err_val),
            }));
        }
        return Ok(());
    }
    let res = resp.get("result").and_then(Value::as_object);
    let ch = res
        .and_then(|r| r.get("channel"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    let Some(ch) = ch else {
        if !pending.cancelled {
            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::AttachFailed {
                stream_id: pending.stream_id,
                addr: pending.addr,
                error: RpcError::runtime("herdr-core terminal.attach returned invalid channel"),
            }));
        }
        return Ok(());
    };

    let buffered = st.take_unknown_channel(ch);
    if pending.cancelled {
        framed
            .send(Frame {
                channel: ch,
                kind: KIND_CLOSE,
                payload: Bytes::from_static(b"{}"),
            })
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core write failed: {e}")))?;
        return Ok(());
    }

    let cols = res
        .and_then(|r| {
            r.get("cols")
                .or_else(|| r.get("size").and_then(|s| s.get("cols")))
        })
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(pending.cols);
    let rows = res
        .and_then(|r| {
            r.get("rows")
                .or_else(|| r.get("size").and_then(|s| s.get("rows")))
        })
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(pending.rows);

    st.peek_active = Some(ActivePeek {
        stream_id: pending.stream_id,
        channel: ch,
    });
    let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::Opened {
        stream_id: pending.stream_id,
        addr: pending.addr,
        cols,
        rows,
        interactive: pending.interactive,
    }));

    for (kind, payload) in buffered {
        if st.peek_active.as_ref().is_some_and(|a| a.channel == ch) {
            handle_peek_frame(ch, kind, &payload, framed, st, ev_tx).await?;
        }
    }
    Ok(())
}

async fn handle_peek_frame(
    ch: u32,
    kind: u8,
    payload: &[u8],
    framed: &mut Framed<UnixStream, FrameCodec>,
    st: &mut SessionState,
    ev_tx: &mpsc::UnboundedSender<TransportEvent>,
) -> Result<(), RpcError> {
    let Some(stream_id) = st
        .peek_active
        .as_ref()
        .filter(|a| a.channel == ch)
        .map(|a| a.stream_id)
    else {
        return Ok(());
    };
    match kind {
        KIND_CLOSE => {
            st.peek_active = None;
            st.credit.remove(&ch);
            let reason = serde_json::from_slice::<Value>(payload)
                .ok()
                .and_then(|v| {
                    v.get("reason")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .or_else(|| v.as_str().map(str::to_owned))
                })
                .unwrap_or_else(|| "closed".to_owned());
            let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::Closed {
                stream_id,
                reason,
            }));
        }
        KIND_DATA => {
            if !payload.is_empty() {
                let entry = st.credit.entry(ch).or_insert(0);
                *entry += payload.len();
                let to_send = *entry;
                *entry = 0;
                send_credit(framed, ch, to_send).await?;
                let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::Data {
                    stream_id,
                    bytes: Bytes::copy_from_slice(payload),
                }));
            }
        }
        KIND_SIZE_CONTROL | KIND_RESIZE if payload.len() >= 4 => {
            let cols = u16::from_le_bytes([payload[0], payload[1]]);
            let rows = u16::from_le_bytes([payload[2], payload[3]]);
            if cols > 0 && rows > 0 {
                let _ = ev_tx.send(TransportEvent::Peek(PeekStreamEvent::Resize {
                    stream_id,
                    cols,
                    rows,
                }));
                if kind == KIND_SIZE_CONTROL {
                    // Acknowledge leader's exact grid size via FACTS without sending RESIZE (0 SIGWINCH).
                    let facts = serde_json::to_vec(&json!({
                        "size": {"cols": cols, "rows": rows},
                    }))
                    .unwrap_or_default();
                    framed
                        .send(Frame {
                            channel: ch,
                            kind: KIND_FACTS,
                            payload: Bytes::from(facts),
                        })
                        .await
                        .map_err(|e| {
                            RpcError::connection(format!("herdr-core write failed: {e}"))
                        })?;
                }
            }
        }
        _ => {}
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
    st.last_seq = seq;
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
        st.credit.remove(&ch);
        let id = send_rpc_frame(framed, st, "events.subscribe", json!({}), None)
            .await
            .map_err(|e| RpcError::connection(format!("herdr-core write failed: {e}")))?;
        st.sub_req_id = Some(id);
        return Ok(());
    }
    if kind != KIND_DATA {
        return Ok(());
    }
    if !payload.is_empty() {
        let entry = st.credit.entry(ch).or_insert(0);
        *entry += payload.len();
        if *entry >= CREDIT_THRESHOLD {
            let amt = *entry;
            *entry = 0;
            send_credit(framed, ch, amt).await?;
        }
    }
    if st.event_buf.len() + payload.len() > MAX_FRAME_PAYLOAD {
        return Err(RpcError::runtime("event stream line exceeded max payload"));
    }
    st.event_buf.extend_from_slice(payload);
    while let Some(nl) = st.event_buf.iter().position(|&b| b == b'\n') {
        let line = st.event_buf[..nl].to_vec();
        st.event_buf.drain(..=nl);
        if line.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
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
            "heartbeat" => {
                if let Some(s) = seq {
                    st.last_seq = st.last_seq.max(s);
                }
            }
            "missed" => {
                if let Some(s) = seq {
                    st.min_seq = s;
                    st.last_seq = st.last_seq.max(s);
                }
                let _ = ev_tx.send(TransportEvent::Event {
                    msg,
                    is_reconnect: false,
                });
            }
            "event" => {
                if let Some(s) = seq {
                    if s <= st.min_seq {
                        continue;
                    }
                    st.last_seq = st.last_seq.max(s);
                }
                let _ = ev_tx.send(TransportEvent::Event {
                    msg,
                    is_reconnect: false,
                });
            }
            _ => {}
        }
    }
    // Flush accumulated credit so the server window stays topped up.
    if let Some(amt) = st.credit.get_mut(&ch)
        && *amt > 0
    {
        let to_send = *amt;
        *amt = 0;
        send_credit(framed, ch, to_send).await?;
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
