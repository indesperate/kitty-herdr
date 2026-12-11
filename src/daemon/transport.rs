use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::env;
use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const PROTOCOL_GENERATION: u64 = 1;
pub const FRAME_HEADER_SIZE: usize = 9;
pub const MAX_FRAME_PAYLOAD: usize = 16 << 20;
pub const KIND_DATA: u8 = 0;
pub const KIND_CREDIT: u8 = 1;
pub const KIND_CLOSE: u8 = 2;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Closed,
    Connecting,
    HelloSent,
    Framed,
}

#[derive(Debug)]
pub enum TransportOutput {
    Reply {
        req_id: u64,
        result: Result<Value, RpcError>,
    },
    Event {
        msg: Value,
        is_reconnect: bool,
    },
    Log(String),
}

pub fn encode_frame(channel: u32, kind: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(format!(
            "Frame payload {} exceeds {}",
            payload.len(),
            MAX_FRAME_PAYLOAD
        ));
    }
    let mut out = Vec::with_capacity(FRAME_HEADER_SIZE + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn decode_all(&mut self) -> Result<Vec<(u32, u8, Vec<u8>)>, String> {
        let mut frames = Vec::new();
        let mut off = 0usize;
        let total = self.buf.len();
        while total - off >= FRAME_HEADER_SIZE {
            let ch = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap());
            let kind = self.buf[off + 4];
            let len = u32::from_le_bytes(self.buf[off + 5..off + 9].try_into().unwrap()) as usize;
            if len > MAX_FRAME_PAYLOAD {
                self.buf.clear();
                return Err(format!("Frame {len} exceeds {MAX_FRAME_PAYLOAD}"));
            }
            let end = off + FRAME_HEADER_SIZE + len;
            if end > total {
                break;
            }
            frames.push((ch, kind, self.buf[off + FRAME_HEADER_SIZE..end].to_vec()));
            off = end;
        }
        if off > 0 {
            self.buf.drain(..off);
        }
        Ok(frames)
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
    if let Ok(hc_sock) = env::var("HC_SOCKET") {
        let trimmed = hc_sock.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let cfg_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    if let Ok(raw) = fs::read_to_string(cfg_home.join("herdr-core").join("config.toml"))
        && let Ok(parsed) = raw.parse::<toml::Table>()
        && let Some(val) = parsed.get("socket").and_then(toml::Value::as_str)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    if let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(runtime_dir)
            .join("herdr-core")
            .join(format!("{session}.sock")));
    }
    let uid = unsafe { libc::geteuid() };
    let run_user = PathBuf::from(format!("/run/user/{uid}"));
    if run_user.is_dir() {
        return Ok(run_user.join("herdr-core").join(format!("{session}.sock")));
    }
    let state_home = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("state"));
    Ok(state_home
        .join("herdr-core")
        .join(session)
        .join(format!("{session}.sock")))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

pub fn find_hc_binary() -> Option<PathBuf> {
    let path_var = env::var_os("PATH").unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    for name in ["hc", "herdr-core"] {
        for dir in env::split_paths(&path_var) {
            let cand = dir.join(name);
            if is_executable(&cand) {
                return Some(cand);
            }
        }
        if let Some(ref h) = home {
            let local = h.join(".local").join("bin").join(name);
            if is_executable(&local) {
                return Some(local);
            }
        }
    }
    None
}

fn connect_unix_nonblocking(path: &Path) -> io::Result<(UnixStream, bool)> {
    let bytes = path.as_os_str().as_bytes();
    let cpath = CString::new(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL byte in socket path"))?;
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let max_len = addr.sun_path.len();
    let src = cpath.as_bytes_with_nul();
    if src.len() > max_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unix socket path too long",
        ));
    }
    for (dst, &b) in addr.sun_path.iter_mut().zip(src.iter()) {
        *dst = b as libc::c_char;
    }

    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    let addr_len =
        (std::mem::offset_of!(libc::sockaddr_un, sun_path) + src.len()) as libc::socklen_t;
    let rc = unsafe { libc::connect(fd, (&raw const addr).cast::<libc::sockaddr>(), addr_len) };
    if rc == 0 {
        return Ok((unsafe { UnixStream::from_raw_fd(fd) }, true));
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EINPROGRESS) || err.kind() == io::ErrorKind::WouldBlock {
        return Ok((unsafe { UnixStream::from_raw_fd(fd) }, false));
    }
    unsafe {
        libc::close(fd);
    }
    Err(err)
}

fn socket_so_error(fd: RawFd) -> io::Result<()> {
    let mut err: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            (&raw mut err).cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err));
    }
    Ok(())
}

struct PendingCall {
    req_id: u64,
    method: String,
    payload: Vec<u8>,
    deadline: Instant,
    sent: bool,
    internal: bool,
}

pub struct FramedTransport {
    socket_path_override: Option<PathBuf>,
    auto_start_enabled: bool,
    liveness_timeout: Duration,
    handshake_timeout: Duration,
    backoff_initial: Duration,
    backoff_max: Duration,

    pub state: ConnState,
    sock: Option<UnixStream>,
    hello_rx: Vec<u8>,
    tx: Vec<u8>,
    event_buf: Vec<u8>,
    decoder: FrameDecoder,
    handshake_deadline: Instant,
    last_heard: Instant,
    reconnect_at: Instant,
    next_id: u64,
    event_channel: Option<u32>,
    last_seq: u64,
    min_seq: u64,
    sub_req_id: Option<u64>,
    subscribed_once: bool,
    auto_reconnect: bool,
    backoff: Duration,
    pending: HashMap<u64, PendingCall>,
    credit: HashMap<u32, usize>,
    unknown_frames: HashMap<u32, Vec<(u8, Vec<u8>)>>,
    unknown_bytes: usize,
    daemon_proc: Option<Child>,
    last_start_at: Option<Instant>,
    pub outputs: VecDeque<TransportOutput>,
}

impl FramedTransport {
    pub fn new(socket_path_override: Option<PathBuf>) -> Self {
        let now = Instant::now();
        Self {
            socket_path_override,
            auto_start_enabled: true,
            liveness_timeout: LIVENESS_TIMEOUT,
            handshake_timeout: HANDSHAKE_TIMEOUT,
            backoff_initial: BACKOFF_INITIAL,
            backoff_max: BACKOFF_MAX,
            state: ConnState::Closed,
            sock: None,
            hello_rx: Vec::new(),
            tx: Vec::new(),
            event_buf: Vec::new(),
            decoder: FrameDecoder::default(),
            handshake_deadline: now,
            last_heard: now,
            reconnect_at: now,
            next_id: 0,
            event_channel: None,
            last_seq: 0,
            min_seq: 0,
            sub_req_id: None,
            subscribed_once: false,
            auto_reconnect: true,
            backoff: BACKOFF_INITIAL,
            pending: HashMap::new(),
            credit: HashMap::new(),
            unknown_frames: HashMap::new(),
            unknown_bytes: 0,
            daemon_proc: None,
            last_start_at: None,
            outputs: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub fn disable_auto_start(&mut self) {
        self.auto_start_enabled = false;
    }

    pub fn raw_fd(&self) -> Option<RawFd> {
        self.sock.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn wants_write(&self) -> bool {
        self.state == ConnState::Connecting || !self.tx.is_empty()
    }

    pub fn start(&mut self, now: Instant) {
        self.auto_reconnect = true;
        if self.state == ConnState::Closed {
            self.try_connect(now);
        }
    }

    pub fn call(&mut self, method: &str, params: Value, timeout: Duration, now: Instant) -> u64 {
        self.register_call(method, params, timeout, false, now)
    }

    pub fn cancel_call(&mut self, req_id: u64) {
        self.pending.remove(&req_id);
    }

    fn register_call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        internal: bool,
        now: Instant,
    ) -> u64 {
        self.next_id += 1;
        let req_id = self.next_id;
        let payload = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params,
        }))
        .unwrap_or_default();

        let mut call = PendingCall {
            req_id,
            method: method.to_owned(),
            payload,
            deadline: now + timeout,
            sent: false,
            internal,
        };

        if self.state == ConnState::Framed {
            if let Ok(frame) = encode_frame(0, KIND_DATA, &call.payload) {
                call.sent = true;
                self.tx.extend_from_slice(&frame);
            }
            self.pending.insert(req_id, call);
            self.flush_tx(now);
        } else {
            self.pending.insert(req_id, call);
            if self.state == ConnState::Closed && !internal {
                self.try_connect(now);
            }
        }
        req_id
    }

    pub fn next_timeout_ms(&self, now: Instant) -> i32 {
        let mut earliest: Option<Instant> = None;
        let mut consider = |t: Instant| {
            earliest = Some(match earliest {
                Some(cur) => cur.min(t),
                None => t,
            });
        };

        if self.state == ConnState::Closed && (self.auto_reconnect || !self.pending.is_empty()) {
            consider(self.reconnect_at);
        }
        if matches!(self.state, ConnState::Connecting | ConnState::HelloSent) {
            consider(self.handshake_deadline);
        }
        if self.state == ConnState::Framed && self.event_channel.is_some() {
            consider(self.last_heard + self.liveness_timeout);
        }
        for call in self.pending.values() {
            consider(call.deadline);
        }

        match earliest {
            None => -1,
            Some(t) if t <= now => 0,
            Some(t) => t.duration_since(now).as_millis().min(i32::MAX as u128) as i32,
        }
    }

    pub fn tick(&mut self, readable: bool, writable: bool, now: Instant) {
        if let Some(child) = self.daemon_proc.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.daemon_proc = None;
        }

        if self.state == ConnState::Closed
            && (self.auto_reconnect || !self.pending.is_empty())
            && now >= self.reconnect_at
        {
            self.try_connect(now);
        }

        if self.state == ConnState::Connecting {
            if writable {
                if let Some(fd) = self.raw_fd() {
                    match socket_so_error(fd) {
                        Ok(()) => self.on_connected(now),
                        Err(err) => {
                            self.close_sock();
                            self.on_connect_fail(&err, now);
                        }
                    }
                }
            } else if now >= self.handshake_deadline {
                self.close_sock();
                self.schedule_backoff(None, now);
            }
        }

        if matches!(self.state, ConnState::HelloSent | ConnState::Framed) {
            if writable || !self.tx.is_empty() {
                self.flush_tx(now);
            }
            if readable && matches!(self.state, ConnState::HelloSent | ConnState::Framed) {
                self.drain_rx(now);
            }
        }

        if self.state == ConnState::HelloSent && now >= self.handshake_deadline {
            self.drop_conn(
                RpcError::timeout("herdr-core hello handshake timed out"),
                false,
                None,
                now,
            );
        } else if self.state == ConnState::Framed
            && self.event_channel.is_some()
            && now.duration_since(self.last_heard) >= self.liveness_timeout
        {
            self.drop_conn(
                RpcError::timeout("herdr-core connection timed out (no heartbeat)"),
                false,
                None,
                now,
            );
        }

        self.expire_pending(now);

        if self.state == ConnState::Framed {
            self.flush_credits(true);
            self.flush_tx(now);
        }
    }

    fn try_connect(&mut self, now: Instant) {
        let path = match &self.socket_path_override {
            Some(p) => p.clone(),
            None => match resolve_socket_path() {
                Ok(p) => p,
                Err(msg) => {
                    self.outputs.push_back(TransportOutput::Log(msg));
                    self.schedule_backoff(None, now);
                    return;
                }
            },
        };

        match connect_unix_nonblocking(&path) {
            Ok((stream, connected)) => {
                self.sock = Some(stream);
                if connected {
                    self.on_connected(now);
                } else {
                    self.state = ConnState::Connecting;
                    self.handshake_deadline = now + self.handshake_timeout;
                }
            }
            Err(err) => {
                self.on_connect_fail(&err, now);
            }
        }
    }

    fn on_connect_fail(&mut self, err: &io::Error, now: Instant) {
        let missing_or_refused =
            matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) || matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ECONNREFUSED));

        if self.auto_start_enabled && missing_or_refused {
            if let Some(child) = self.daemon_proc.as_mut()
                && matches!(child.try_wait(), Ok(Some(_)))
            {
                self.daemon_proc = None;
            }
            let cooldown_ok = self
                .last_start_at
                .map(|t| now.duration_since(t) >= AUTO_START_COOLDOWN)
                .unwrap_or(true);
            if self.daemon_proc.is_none() && cooldown_ok {
                self.last_start_at = Some(now);
                if let Some(hc) = find_hc_binary() {
                    match Command::new(hc)
                        .args(["server", "start"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        Ok(child) => self.daemon_proc = Some(child),
                        Err(e) => self.outputs.push_back(TransportOutput::Log(format!(
                            "herdr auto-start failed: {e}"
                        ))),
                    }
                }
            }
        }
        self.schedule_backoff(None, now);
    }

    fn on_connected(&mut self, now: Instant) {
        self.state = ConnState::HelloSent;
        self.hello_rx.clear();
        self.decoder.clear();
        self.tx.clear();
        self.handshake_deadline = now + self.handshake_timeout;
        self.last_heard = now;
        let hello = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "hello",
            "params": {"generation": PROTOCOL_GENERATION, "framed": true},
        }))
        .unwrap_or_default();
        self.tx.extend_from_slice(&hello);
        self.tx.push(b'\n');
        self.flush_tx(now);
    }

    fn schedule_backoff(&mut self, delay: Option<Duration>, now: Instant) {
        let d = delay.unwrap_or(self.backoff);
        self.reconnect_at = now + d;
        if delay.is_none() {
            self.backoff = (self.backoff * 2).min(self.backoff_max);
        }
    }

    fn close_sock(&mut self) {
        self.sock = None;
        self.state = ConnState::Closed;
    }

    fn drop_conn(
        &mut self,
        error: RpcError,
        fail_unsent: bool,
        retry_delay: Option<Duration>,
        now: Instant,
    ) {
        self.close_sock();
        self.hello_rx.clear();
        self.decoder.clear();
        self.tx.clear();
        self.sub_req_id = None;
        self.event_channel = None;
        self.event_buf.clear();
        self.credit.clear();
        self.unknown_frames.clear();
        self.unknown_bytes = 0;

        let keys: Vec<u64> = self.pending.keys().copied().collect();
        for req_id in keys {
            let remove = self
                .pending
                .get(&req_id)
                .map(|c| c.internal || c.sent || fail_unsent)
                .unwrap_or(false);
            if remove
                && let Some(call) = self.pending.remove(&req_id)
                && !call.internal
            {
                self.outputs.push_back(TransportOutput::Reply {
                    req_id: call.req_id,
                    result: Err(error.clone()),
                });
            }
        }
        if self.auto_reconnect {
            self.schedule_backoff(retry_delay, now);
        }
    }

    fn start_subscribe(&mut self, now: Instant) {
        if self.state != ConnState::Framed
            || self.event_channel.is_some()
            || self.sub_req_id.is_some()
        {
            return;
        }
        let req_id = self.register_call(
            "events.subscribe",
            json!({}),
            DEFAULT_CALL_TIMEOUT,
            true,
            now,
        );
        if self.state == ConnState::Framed && self.pending.contains_key(&req_id) {
            self.sub_req_id = Some(req_id);
        }
    }

    fn flush_tx(&mut self, now: Instant) {
        while !self.tx.is_empty() {
            let Some(sock) = self.sock.as_mut() else {
                return;
            };
            match sock.write(&self.tx) {
                Ok(0) => {
                    self.drop_conn(
                        RpcError::connection("herdr-core closed connection"),
                        false,
                        None,
                        now,
                    );
                    return;
                }
                Ok(n) => {
                    self.tx.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.drop_conn(
                        RpcError::connection(format!("herdr-core write failed: {e}")),
                        false,
                        None,
                        now,
                    );
                    return;
                }
            }
        }
    }

    fn drain_rx(&mut self, now: Instant) {
        let mut buf = [0u8; 65536];
        while matches!(self.state, ConnState::HelloSent | ConnState::Framed) {
            let Some(sock) = self.sock.as_mut() else {
                return;
            };
            match sock.read(&mut buf) {
                Ok(0) => {
                    self.drop_conn(
                        RpcError::connection("herdr-core closed connection"),
                        false,
                        None,
                        now,
                    );
                    return;
                }
                Ok(n) => {
                    self.last_heard = now;
                    let chunk = &buf[..n];
                    if self.state == ConnState::HelloSent {
                        self.hello_rx.extend_from_slice(chunk);
                        if !self.finish_hello(now) {
                            continue;
                        }
                    } else {
                        self.decoder.feed(chunk);
                    }
                    self.decode_frames(now);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.drop_conn(
                        RpcError::connection(format!("herdr-core read failed: {e}")),
                        false,
                        None,
                        now,
                    );
                    return;
                }
            }
        }
    }

    fn fail_hello(&mut self, err: RpcError, now: Instant) -> bool {
        self.outputs.push_back(TransportOutput::Log(format!(
            "herdr-core handshake failed: {}",
            err.display_message()
        )));
        self.drop_conn(err, true, Some(self.backoff_max), now);
        false
    }

    fn finish_hello(&mut self, now: Instant) -> bool {
        let Some(nl) = self.hello_rx.iter().position(|&b| b == b'\n') else {
            if self.hello_rx.len() > HELLO_MAX_LINE {
                return self.fail_hello(RpcError::runtime("Hello line exceeded 1 MiB"), now);
            }
            return false;
        };
        let raw = self.hello_rx[..nl].to_vec();
        let rest = self.hello_rx[nl + 1..].to_vec();
        self.hello_rx.clear();

        let resp: Value = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(e) => {
                return self.fail_hello(
                    RpcError::runtime(format!("Invalid hello response: {e}")),
                    now,
                );
            }
        };
        let Some(obj) = resp.as_object() else {
            return self.fail_hello(RpcError::runtime("Hello response must be an object"), now);
        };
        if let Some(err) = obj.get("error") {
            return self.fail_hello(parse_rpc_error(err), now);
        }
        let res = obj.get("result").and_then(Value::as_object);
        let generation = res
            .and_then(|r| r.get("generation"))
            .and_then(Value::as_u64);
        if generation != Some(PROTOCOL_GENERATION) {
            return self.fail_hello(
                RpcError::rpc(
                    "unsupported_generation",
                    format!("herdr-core protocol generation {generation:?} not supported"),
                    format!("client expects generation {PROTOCOL_GENERATION}"),
                ),
                now,
            );
        }
        if res.and_then(|r| r.get("framed")).and_then(Value::as_bool) != Some(true) {
            return self.fail_hello(
                RpcError::rpc(
                    "unsupported_generation",
                    "herdr-core did not negotiate framed mode",
                    "upgrade herdr-core to a version with framed transport support",
                ),
                now,
            );
        }

        self.state = ConnState::Framed;
        self.backoff = self.backoff_initial;
        self.last_heard = now;
        if !rest.is_empty() {
            self.decoder.feed(&rest);
        }
        self.start_subscribe(now);
        if self.state != ConnState::Framed {
            return false;
        }
        let mut unsent_ids: Vec<u64> = self
            .pending
            .values()
            .filter(|c| !c.sent)
            .map(|c| c.req_id)
            .collect();
        unsent_ids.sort_unstable();
        for id in unsent_ids {
            if let Some(call) = self.pending.get_mut(&id)
                && let Ok(frame) = encode_frame(0, KIND_DATA, &call.payload)
            {
                call.sent = true;
                self.tx.extend_from_slice(&frame);
            }
        }
        self.flush_tx(now);
        self.state == ConnState::Framed
    }

    fn decode_frames(&mut self, now: Instant) {
        let frames = match self.decoder.decode_all() {
            Ok(f) => f,
            Err(msg) => {
                self.outputs.push_back(TransportOutput::Log(format!(
                    "herdr-core framing error: {msg}"
                )));
                self.drop_conn(RpcError::runtime(msg), false, None, now);
                return;
            }
        };
        for (ch, kind, payload) in frames {
            if self.state != ConnState::Framed {
                return;
            }
            if ch == 0 {
                if kind == KIND_DATA {
                    self.on_control(&payload, now);
                } else if kind == KIND_CLOSE {
                    self.drop_conn(
                        RpcError::connection("herdr-core closed control channel"),
                        false,
                        None,
                        now,
                    );
                    return;
                }
            } else if Some(ch) == self.event_channel {
                self.on_event_frame(ch, kind, &payload, now);
            } else if self.sub_req_id.is_some() {
                if self.unknown_bytes + payload.len() > MAX_FRAME_PAYLOAD {
                    self.drop_conn(
                        RpcError::runtime("unknown channel buffer overflowed"),
                        false,
                        None,
                        now,
                    );
                    return;
                }
                self.unknown_bytes += payload.len();
                self.unknown_frames
                    .entry(ch)
                    .or_default()
                    .push((kind, payload));
            }
        }
    }

    fn on_control(&mut self, payload: &[u8], now: Instant) {
        let resp: Value = match serde_json::from_slice(payload) {
            Ok(v) => v,
            Err(e) => {
                self.outputs.push_back(TransportOutput::Log(format!(
                    "herdr-core malformed reply: {e}"
                )));
                return;
            }
        };
        let Some(req_id) = resp.get("id").and_then(Value::as_u64) else {
            return;
        };
        let Some(call) = self.pending.remove(&req_id) else {
            return;
        };
        if Some(req_id) == self.sub_req_id {
            self.sub_req_id = None;
            self.on_subscribe_reply(resp, now);
        } else if let Some(err) = resp.get("error") {
            self.outputs.push_back(TransportOutput::Reply {
                req_id: call.req_id,
                result: Err(parse_rpc_error(err)),
            });
        } else {
            self.outputs.push_back(TransportOutput::Reply {
                req_id: call.req_id,
                result: Ok(resp.get("result").cloned().unwrap_or(Value::Null)),
            });
        }
    }

    fn on_subscribe_reply(&mut self, resp: Value, now: Instant) {
        if let Some(err_val) = resp.get("error") {
            let err = parse_rpc_error(err_val);
            self.outputs.push_back(TransportOutput::Log(format!(
                "herdr-core events.subscribe failed: {}",
                err.display_message()
            )));
            self.drop_conn(err, false, None, now);
            return;
        }
        let res = resp.get("result").and_then(Value::as_object);
        let ch = res
            .and_then(|r| r.get("channel"))
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&v| v > 0);
        let Some(ch) = ch else {
            let err = RpcError::runtime("herdr-core events.subscribe returned invalid channel");
            self.outputs
                .push_back(TransportOutput::Log(err.message.clone()));
            self.drop_conn(err, false, None, now);
            return;
        };
        let seq = res
            .and_then(|r| r.get("seq"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let terminals = res
            .and_then(|r| r.get("terminals"))
            .cloned()
            .unwrap_or_else(|| json!([]));

        let is_reconnect = self.subscribed_once;
        self.subscribed_once = true;
        self.event_channel = Some(ch);
        self.last_seq = seq;
        self.min_seq = seq;
        self.event_buf.clear();
        self.outputs.push_back(TransportOutput::Event {
            msg: json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"seq": seq, "terminals": terminals},
            }),
            is_reconnect,
        });

        let buffered = self.unknown_frames.remove(&ch).unwrap_or_default();
        self.unknown_frames.clear();
        self.unknown_bytes = 0;
        for (kind, payload) in buffered {
            if self.state == ConnState::Framed && self.event_channel == Some(ch) {
                self.on_event_frame(ch, kind, &payload, now);
            }
        }
    }

    fn on_event_frame(&mut self, ch: u32, kind: u8, payload: &[u8], now: Instant) {
        if kind == KIND_CLOSE {
            self.event_channel = None;
            self.event_buf.clear();
            self.credit.remove(&ch);
            self.start_subscribe(now);
            return;
        }
        if kind != KIND_DATA {
            return;
        }
        if !payload.is_empty() {
            let entry = self.credit.entry(ch).or_insert(0);
            *entry += payload.len();
            if *entry >= CREDIT_THRESHOLD {
                self.flush_credits(false);
                self.flush_tx(now);
            }
        }
        if self.event_buf.len() + payload.len() > MAX_FRAME_PAYLOAD {
            self.drop_conn(
                RpcError::runtime("event stream line exceeded max payload"),
                false,
                None,
                now,
            );
            return;
        }
        self.event_buf.extend_from_slice(payload);
        while let Some(nl) = self.event_buf.iter().position(|&b| b == b'\n') {
            let line = self.event_buf[..nl].to_vec();
            self.event_buf.drain(..=nl);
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
                        self.last_seq = self.last_seq.max(s);
                    }
                }
                "missed" => {
                    if let Some(s) = seq {
                        self.min_seq = s;
                        self.last_seq = self.last_seq.max(s);
                    }
                    self.outputs.push_back(TransportOutput::Event {
                        msg,
                        is_reconnect: false,
                    });
                }
                "event" => {
                    if let Some(s) = seq {
                        if s <= self.min_seq {
                            continue;
                        }
                        self.last_seq = self.last_seq.max(s);
                    }
                    self.outputs.push_back(TransportOutput::Event {
                        msg,
                        is_reconnect: false,
                    });
                }
                _ => {}
            }
        }
    }

    fn flush_credits(&mut self, force: bool) {
        let channels: Vec<u32> = self.credit.keys().copied().collect();
        for ch in channels {
            let mut amt = *self.credit.get(&ch).unwrap_or(&0);
            if amt > 0 && (force || amt >= CREDIT_THRESHOLD) {
                self.credit.insert(ch, 0);
                while amt > 0 {
                    let chunk = amt.min(u32::MAX as usize) as u32;
                    if let Ok(frame) = encode_frame(ch, KIND_CREDIT, &chunk.to_le_bytes()) {
                        self.tx.extend_from_slice(&frame);
                    }
                    amt -= chunk as usize;
                }
            }
        }
    }

    fn expire_pending(&mut self, now: Instant) {
        let expired: Vec<u64> = self
            .pending
            .values()
            .filter(|c| now >= c.deadline)
            .map(|c| c.req_id)
            .collect();
        for req_id in expired {
            let Some(call) = self.pending.remove(&req_id) else {
                continue;
            };
            if Some(req_id) == self.sub_req_id {
                self.sub_req_id = None;
                self.drop_conn(
                    RpcError::timeout("herdr-core events.subscribe timed out"),
                    false,
                    None,
                    now,
                );
                return;
            }
            if !call.internal {
                self.outputs.push_back(TransportOutput::Reply {
                    req_id: call.req_id,
                    result: Err(RpcError::timeout(format!(
                        "herdr RPC {} timed out",
                        call.method
                    ))),
                });
            }
        }
    }
}
