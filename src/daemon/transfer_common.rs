use crate::daemon::{Shared, refresh_machines_now};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::process::Command;

pub(super) const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const PUT_FILE_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const SSH_TRANSFER_TIMEOUT: Duration = Duration::from_secs(3600);
pub(super) const CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MachineTarget {
    pub(super) name: String,
    pub(super) target: String,
    pub(super) via: bool,
    pub(super) network: bool,
}

impl MachineTarget {
    pub(super) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let name = obj.get("name").and_then(Value::as_str)?.trim().to_owned();
        if name.is_empty() {
            return None;
        }
        let target = obj
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let via = obj.get("via").and_then(Value::as_bool).unwrap_or(false);
        let network = obj.get("network").and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            name,
            target,
            via,
            network,
        })
    }

    pub(super) fn is_ssh(&self) -> bool {
        !self.via && !self.network && !self.target.is_empty()
    }
}

/// Parse a `herdr-core` SSH target (`host`, `user@host`, `user@host:2222`,
/// `ssh://user@host:2222`, `[::1]:2222`) into `(destination, optional_port)`.
pub(super) fn parse_ssh_target(raw: &str) -> Result<(String, Option<u16>), String> {
    let clean = raw.trim();
    if clean.is_empty() {
        return Err("machine has an empty SSH target".to_owned());
    }
    if clean.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("invalid SSH target {raw:?}"));
    }

    let body = if let Some(rest) = clean
        .strip_prefix("ssh://")
        .or_else(|| clean.strip_prefix("SSH://"))
    {
        rest.split('/').next().unwrap_or("")
    } else {
        clean
    };

    let (user_prefix, host_port) = match body.rsplit_once('@') {
        Some((u, hp)) if !u.is_empty() => (Some(u), hp),
        _ => (None, body),
    };

    let (host, port) = if let Some(after_open) = host_port.strip_prefix('[') {
        let Some((h, rest)) = after_open.split_once(']') else {
            return Err(format!("invalid IPv6 SSH target {raw:?}"));
        };
        if rest.is_empty() {
            (h, None)
        } else if let Some(p_str) = rest.strip_prefix(':') {
            let p = p_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| format!("invalid SSH port in {raw:?}"))?;
            (h, Some(p))
        } else {
            return Err(format!("invalid SSH target {raw:?}"));
        }
    } else if let Some((h, p_str)) = host_port.rsplit_once(':')
        && !h.is_empty()
        && !h.contains(':')
        && !p_str.is_empty()
        && p_str.bytes().all(|b| b.is_ascii_digit())
    {
        let p = p_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| format!("invalid SSH port in {raw:?}"))?;
        (h, Some(p))
    } else {
        (host_port, None)
    };

    if host.is_empty() || host.starts_with('-') {
        return Err(format!("invalid SSH host in {raw:?}"));
    }
    let dest = match user_prefix {
        Some(u) if !u.starts_with('-') => format!("{u}@{host}"),
        Some(_) => return Err(format!("invalid SSH user in {raw:?}")),
        None => host.to_owned(),
    };
    Ok((dest, port))
}

pub(super) fn validate_basename(raw_path: &str, empty_context: &str) -> Result<String, String> {
    let base = crate::protocol::path_basename(raw_path);
    if base.is_empty() || matches!(base, "." | "..") {
        return Err(format!("{empty_context} {raw_path:?}"));
    }
    if base.chars().any(char::is_control) || base.contains('/') || base.contains('\\') {
        return Err(format!("invalid filename {base:?}"));
    }
    Ok(base.to_owned())
}

pub(super) fn shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(super) fn random_part_id() -> String {
    format!("{:016x}", fastrand::u64(..))
}

/// RAII cleanup guard that removes one or more temporary files on drop unless disarmed.
pub(super) struct TempFileGuard(Vec<PathBuf>);

impl TempFileGuard {
    pub(super) fn single(path: PathBuf) -> Self {
        Self(vec![path])
    }

    pub(super) fn many(paths: Vec<PathBuf>, enabled: bool) -> Self {
        Self(if enabled { paths } else { Vec::new() })
    }

    pub(super) fn disarm(&mut self) {
        self.0.clear();
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

/// RAII cleanup guard that removes a temporary directory recursively on drop unless disarmed.
pub(super) struct TempDirGuard(Option<PathBuf>);

impl TempDirGuard {
    pub(super) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    pub(super) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

fn ensure_ssh_control_dir() -> Option<PathBuf> {
    let base = dirs::runtime_dir()
        .filter(|p| p.as_os_str().len() <= 50 && p.is_dir())
        .map(|p| p.join("kh-ssh"))
        .unwrap_or_else(|| {
            let uid = rustix::process::geteuid().as_raw();
            PathBuf::from(format!("/tmp/kh-ssh-{uid}"))
        });
    if fs::create_dir_all(&base).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
    }
    Some(base)
}

pub(super) fn build_ssh_command(dest: &str, port: Option<u16>, remote_cmd: &str) -> Command {
    let custom_bin = std::env::var("KITTY_HERDR_SSH_BIN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let mut cmd = Command::new(custom_bin.as_deref().unwrap_or("ssh"));
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .arg("-T")
        .args(["-o", "BatchMode=yes"])
        .args(["-o", "ConnectTimeout=15"])
        .args(["-o", "ServerAliveInterval=15"])
        .args(["-o", "ServerAliveCountMax=3"]);
    if custom_bin.is_none()
        && let Some(ctl_dir) = ensure_ssh_control_dir()
    {
        let ctl_path = ctl_dir.join("%C");
        cmd.args(["-o", "ControlMaster=auto"])
            .args(["-o", "ControlPersist=60"])
            .arg("-o")
            .arg(format!("ControlPath={}", ctl_path.display()));
    }
    if let Some(p) = port {
        cmd.arg("-p").arg(p.to_string());
    }
    cmd.arg("--").arg(dest).arg(remote_cmd);
    cmd
}

pub(super) async fn resolve_machine_target_by_name(
    shared: &Rc<Shared>,
    mname: &str,
) -> Option<MachineTarget> {
    if !shared.events.borrow().machines_loaded() {
        refresh_machines_now(shared).await;
    }
    shared
        .events
        .borrow()
        .machine(mname)
        .and_then(MachineTarget::from_value)
}

pub(super) struct ProgressEmitter<'a> {
    shared: &'a Shared,
    req_id: u64,
    route: &'static str,
    dest: String,
    ephemeral: bool,
    pub(super) bytes_total: u64,
    files_total: usize,
    pub(super) bytes_sent: u64,
    pub(super) files_done: usize,
    last_emit: Instant,
    last_sample_at: Instant,
    last_sample_bytes: u64,
    ema_bps: f64,
    pub(super) label: String,
}

pub(super) struct ProgressInit {
    pub(super) req_id: u64,
    pub(super) route: &'static str,
    pub(super) dest: String,
    pub(super) ephemeral: bool,
    pub(super) bytes_total: u64,
    pub(super) files_total: usize,
    pub(super) label: String,
}

impl<'a> ProgressEmitter<'a> {
    pub(super) fn new(shared: &'a Shared, init: ProgressInit) -> Self {
        let now = Instant::now();
        Self {
            shared,
            req_id: init.req_id,
            route: init.route,
            dest: init.dest,
            ephemeral: init.ephemeral,
            bytes_total: init.bytes_total,
            files_total: init.files_total,
            bytes_sent: 0,
            files_done: 0,
            last_emit: now.checked_sub(PROGRESS_EMIT_INTERVAL).unwrap_or(now),
            last_sample_at: now,
            last_sample_bytes: 0,
            ema_bps: 0.0,
            label: init.label,
        }
    }

    pub(super) fn emit(&mut self, phase: &str, force: bool) {
        if self.req_id == 0 {
            return;
        }
        let now = Instant::now();
        if !force && now.saturating_duration_since(self.last_emit) < PROGRESS_EMIT_INTERVAL {
            return;
        }
        let dt = now
            .saturating_duration_since(self.last_sample_at)
            .as_secs_f64();
        if dt >= 0.08 {
            let db = self.bytes_sent.saturating_sub(self.last_sample_bytes) as f64;
            let inst = db / dt;
            if self.ema_bps <= 0.0 {
                self.ema_bps = inst;
            } else {
                self.ema_bps = 0.35 * inst + 0.65 * self.ema_bps;
            }
            self.last_sample_at = now;
            self.last_sample_bytes = self.bytes_sent;
        }
        self.last_emit = now;
        let reported_sent = if self.bytes_total > 0 {
            self.bytes_sent.min(self.bytes_total)
        } else {
            self.bytes_sent
        };
        self.shared.send_event(json!({
            "event": "transfer_progress",
            "req_id": self.req_id,
            "phase": phase,
            "label": self.label,
            "route": self.route,
            "dest": self.dest,
            "ephemeral": self.ephemeral,
            "bytes_sent": reported_sent,
            "bytes_total": self.bytes_total,
            "speed_bps": self.ema_bps.round() as u64,
            "files_done": self.files_done,
            "files_total": self.files_total,
        }));
    }

    pub(super) fn add_bytes_phase(&mut self, n: u64, phase: &str) {
        self.bytes_sent = self.bytes_sent.saturating_add(n);
        self.emit(phase, false);
    }

    pub(super) fn add_bytes(&mut self, n: u64) {
        self.add_bytes_phase(n, "uploading");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ssh_target_handles_aliases_ports_urls_ipv6_and_rejects_flags() {
        assert_eq!(parse_ssh_target("vps").unwrap(), ("vps".into(), None));
        assert_eq!(
            parse_ssh_target("alice@10.0.0.5").unwrap(),
            ("alice@10.0.0.5".into(), None)
        );
        assert_eq!(
            parse_ssh_target("alice@10.0.0.5:2222").unwrap(),
            ("alice@10.0.0.5".into(), Some(2222))
        );
        assert_eq!(
            parse_ssh_target("ssh://alice@box.lan:2200").unwrap(),
            ("alice@box.lan".into(), Some(2200))
        );
        assert_eq!(
            parse_ssh_target("ssh://box.lan").unwrap(),
            ("box.lan".into(), None)
        );
        assert_eq!(
            parse_ssh_target("alice@[::1]:2222").unwrap(),
            ("alice@::1".into(), Some(2222))
        );
        assert_eq!(parse_ssh_target("[::1]").unwrap(), ("::1".into(), None));
        assert!(parse_ssh_target("").is_err());
        assert!(parse_ssh_target("-oProxyCommand=evil").is_err());
        assert!(parse_ssh_target("user@-evil").is_err());
        assert!(parse_ssh_target("host with space").is_err());
    }
}
