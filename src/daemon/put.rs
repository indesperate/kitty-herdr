use crate::daemon::transport::{RpcError, TransportHandle};
use crate::daemon::{Shared, refresh_machines_now};
use crate::protocol::addr_machine;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use walkdir::WalkDir;

pub const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;
pub const PUT_FILE_TIMEOUT: Duration = Duration::from_secs(120);
pub const SSH_TRANSFER_TIMEOUT: Duration = Duration::from_secs(3600);

pub(super) const CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
const STAGING_TMP_DIR: &str = "/tmp/herdr-paste";

/// Atomic POSIX sh receiver for a single file streamed over SSH stdin.
/// Verifies `expected_bytes` before publishing so a cancelled or dropped stream
/// can never rename a truncated `.herdr-part-*` file into place.
const REMOTE_SSH_FILE_SCRIPT: &str = r#"set -eu
dir=$1
name=$2
part_id=$3
expected=$4
create_dir=$5
if [ "$create_dir" = "1" ]; then
    mkdir -p -m 700 -- "$dir"
fi
if [ -z "$dir" ] || [ ! -d "$dir" ] || [ ! -w "$dir" ]; then
    dir=${HOME:-/tmp}
fi
if [ ! -d "$dir" ] || [ ! -w "$dir" ]; then
    dir=/tmp
fi
dir=$(CDPATH= cd -- "$dir" && pwd)
part="$dir/.herdr-part-$part_id"
cleanup() { rm -f -- "$part"; }
trap cleanup EXIT HUP INT TERM
cat > "$part"
got=$(wc -c < "$part" | tr -d '[:space:]')
if [ "$got" != "$expected" ]; then
    echo "incomplete transfer: got $got of $expected bytes" >&2
    exit 1
fi
stem=$name
ext=''
case "$name" in
    ?*.*)
        stem=${name%.*}
        ext=.${name##*.}
        ;;
esac
dest="$dir/$name"
n=2
while ! ln -- "$part" "$dest" 2>/dev/null; do
    if [ ! -e "$dest" ] && [ ! -L "$dest" ]; then
        mv -- "$part" "$dest"
        trap - EXIT HUP INT TERM
        printf '%s\n' "$dest"
        exit 0
    fi
    dest="$dir/$stem-$n$ext"
    n=$((n + 1))
done
rm -f -- "$part"
trap - EXIT HUP INT TERM
printf '%s\n' "$dest"
"#;

/// Atomic POSIX sh receiver for a directory streamed as a `tar` archive over SSH stdin.
/// Extracts into `.herdr-dir-*` and moves into place only after `tar -xf -` exits 0.
const REMOTE_SSH_DIR_SCRIPT: &str = r#"set -eu
dir=$1
name=$2
part_id=$3
if [ -z "$dir" ] || [ ! -d "$dir" ] || [ ! -w "$dir" ]; then
    dir=${HOME:-/tmp}
fi
if [ ! -d "$dir" ] || [ ! -w "$dir" ]; then
    dir=/tmp
fi
dir=$(CDPATH= cd -- "$dir" && pwd)
stage="$dir/.herdr-dir-$part_id"
cleanup() { rm -rf -- "$stage"; }
trap cleanup EXIT HUP INT TERM
mkdir -p -- "$stage"
tar -xf - -C "$stage"
src="$stage/$name"
if [ ! -d "$src" ]; then
    echo "missing extracted directory: $name" >&2
    exit 1
fi
dest="$dir/$name"
n=2
while [ -e "$dest" ] || [ -L "$dest" ]; do
    dest="$dir/$name-$n"
    n=$((n + 1))
done
mv -- "$src" "$dest"
rm -rf -- "$stage"
trap - EXIT HUP INT TERM
printf '%s\n' "$dest"
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineTarget {
    pub name: String,
    pub target: String,
    pub via: bool,
    pub network: bool,
}

impl MachineTarget {
    pub fn from_value(v: &Value) -> Option<Self> {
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

    pub fn is_ssh(&self) -> bool {
        !self.via && !self.network && !self.target.is_empty()
    }
}

pub fn validate_paths(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("no file paths provided".to_owned());
    }
    for p in paths {
        if p.is_empty() {
            return Err("empty file path".to_owned());
        }
        if p.chars().any(char::is_control) {
            return Err(format!("path contains control character: {p:?}"));
        }
    }
    Ok(())
}

/// Return `Some(reason)` if `path` cannot be uploaded via legacy `terminal.put` (8 MiB single file).
pub fn upload_refusal(path: &Path) -> Option<String> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Some(format!("cannot read file: {e}")),
    };
    if meta.is_dir() {
        return Some("directories cannot be uploaded".to_owned());
    }
    if !meta.is_file() {
        return Some("only regular files can be uploaded".to_owned());
    }
    if meta.len() > MAX_UPLOAD_BYTES {
        return Some(format!("file exceeds 8 MiB limit ({} bytes)", meta.len()));
    }
    None
}

/// Parse a `herdr-core` SSH target (`host`, `user@host`, `user@host:2222`,
/// `ssh://user@host:2222`, `[::1]:2222`) into `(destination, optional_port)`.
pub fn parse_ssh_target(raw: &str) -> Result<(String, Option<u16>), String> {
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

fn sanitize_basename(path: &Path) -> Result<String, String> {
    let raw = path.to_string_lossy();
    let base = crate::protocol::path_basename(&raw);
    if base.is_empty() || matches!(base, "." | "..") {
        return Err(format!("cannot upload path {raw:?}"));
    }
    if base.chars().any(char::is_control) || base.contains('/') || base.contains('\\') {
        return Err(format!("invalid filename {base:?}"));
    }
    Ok(base.to_owned())
}

fn path_display_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let base = crate::protocol::path_basename(&raw);
    if base.is_empty() {
        raw.into_owned()
    } else {
        base.to_owned()
    }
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

fn split_stem_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

pub fn candidate_name(name: &str, attempt: usize) -> String {
    if attempt <= 1 {
        return name.to_owned();
    }
    let (stem, ext) = split_stem_ext(name);
    if ext.is_empty() {
        format!("{stem}-{attempt}")
    } else {
        format!("{stem}-{attempt}.{ext}")
    }
}

#[derive(Debug, Clone)]
enum ScannedKind {
    File { size: u64 },
    Dir { est_bytes: u64, file_count: usize },
    Refused(String),
}

#[derive(Debug, Clone)]
struct ScannedItem {
    path: PathBuf,
    name: String,
    kind: ScannedKind,
}

fn estimate_dir_tar_bytes(dir: &Path) -> Result<(u64, usize), String> {
    let mut total: u64 = 1024; // two 512-byte EOF blocks
    let mut files: usize = 0;
    for entry in WalkDir::new(dir) {
        let entry = entry.map_err(|e| format!("cannot scan folder: {e}"))?;
        let meta = entry
            .metadata()
            .map_err(|e| format!("cannot stat {}: {e}", entry.path().display()))?;
        total = total.saturating_add(512);
        if meta.is_file() {
            files += 1;
            let padded = meta.len().div_ceil(512).saturating_mul(512);
            total = total.saturating_add(padded);
        }
    }
    Ok((total, files))
}

fn scan_local_paths(paths: &[String]) -> Vec<ScannedItem> {
    paths
        .iter()
        .map(|raw| {
            let path = PathBuf::from(raw);
            let name = path_display_name(&path);
            let meta = match fs::metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    return ScannedItem {
                        path,
                        name,
                        kind: ScannedKind::Refused(format!("cannot read file: {e}")),
                    };
                }
            };
            if meta.is_file() {
                let kind = match sanitize_basename(&path) {
                    Ok(_) => ScannedKind::File { size: meta.len() },
                    Err(e) => ScannedKind::Refused(e),
                };
                ScannedItem { path, name, kind }
            } else if meta.is_dir() {
                let kind = match sanitize_basename(&path) {
                    Ok(_) => match estimate_dir_tar_bytes(&path) {
                        Ok((est_bytes, file_count)) => ScannedKind::Dir {
                            est_bytes,
                            file_count,
                        },
                        Err(e) => ScannedKind::Refused(e),
                    },
                    Err(e) => ScannedKind::Refused(e),
                };
                ScannedItem { path, name, kind }
            } else {
                ScannedItem {
                    path,
                    name,
                    kind: ScannedKind::Refused(
                        "only regular files and folders can be uploaded".to_owned(),
                    ),
                }
            }
        })
        .collect()
}

fn read_and_encode_small_file(path: &Path) -> Result<(String, String), String> {
    use std::io::Read as _;

    if let Some(reason) = upload_refusal(path) {
        return Err(reason);
    }
    let file = fs::File::open(path).map_err(|e| format!("cannot read file: {e}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_UPLOAD_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read file: {e}"))?;
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(format!("file exceeds 8 MiB limit ({} bytes)", bytes.len()));
    }
    Ok((path_display_name(path), B64.encode(bytes)))
}

struct UnlinkGuard {
    paths: Vec<PathBuf>,
    enabled: bool,
}

impl Drop for UnlinkGuard {
    fn drop(&mut self) {
        if self.enabled {
            for p in &self.paths {
                let _ = fs::remove_file(p);
            }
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

#[derive(Clone, Copy)]
struct SshEndpoint<'a> {
    dest: &'a str,
    port: Option<u16>,
    remote_dir: &'a str,
    create_dir: bool,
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
        let dt = now.saturating_duration_since(self.last_sample_at).as_secs_f64();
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

    fn add_bytes(&mut self, n: u64) {
        self.add_bytes_phase(n, "uploading");
    }
}

fn parse_remote_stdout_path(output: &std::process::Output) -> Result<String, String> {
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("ssh upload failed (exit {:?})", output.status.code())
        } else {
            err
        });
    }
    let path = String::from_utf8_lossy(&output.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .to_owned();
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err("remote upload returned invalid path".to_owned());
    }
    Ok(path)
}

async fn stream_ssh_file(
    ep: SshEndpoint<'_>,
    local_path: &Path,
    name: &str,
    expected_size: u64,
    is_last: bool,
    progress: &mut ProgressEmitter<'_>,
) -> Result<String, String> {
    let part_id = random_part_id();
    let remote_cmd = format!(
        "sh -c {} _ {} {} {} {} {}",
        shell_single_quote(REMOTE_SSH_FILE_SCRIPT),
        shell_single_quote(ep.remote_dir),
        shell_single_quote(name),
        shell_single_quote(&part_id),
        expected_size,
        if ep.create_dir { "1" } else { "0" },
    );
    let mut child = build_ssh_command(ep.dest, ep.port, &remote_cmd)
        .spawn()
        .map_err(|e| format!("failed to launch ssh: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "ssh stdin unavailable".to_owned())?;

    let local_owned = local_path.to_path_buf();
    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, String>>(4);
    let reader_task = tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let mut file = match fs::File::open(&local_owned) {
            Ok(f) => f,
            Err(e) => {
                let _ = chunk_tx.blocking_send(Err(format!("cannot open local file: {e}")));
                return;
            }
        };
        let mut remaining = expected_size;
        while remaining > 0 {
            let want = (remaining as usize).min(CHUNK_SIZE);
            let mut buf = vec![0u8; want];
            match file.read(&mut buf) {
                Ok(0) => {
                    let _ = chunk_tx
                        .blocking_send(Err("local file shrank while uploading".to_owned()));
                    return;
                }
                Ok(n) => {
                    buf.truncate(n);
                    remaining -= n as u64;
                    if chunk_tx.blocking_send(Ok(buf)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = chunk_tx.blocking_send(Err(format!("cannot read local file: {e}")));
                    return;
                }
            }
        }
    });

    let mut write_err: Option<String> = None;
    while let Some(chunk_res) = chunk_rx.recv().await {
        match chunk_res {
            Ok(chunk) => {
                if let Err(e) = stdin.write_all(&chunk).await {
                    write_err = Some(format!("ssh stream write failed: {e}"));
                    break;
                }
                progress.add_bytes(chunk.len() as u64);
            }
            Err(e) => {
                write_err = Some(e);
                break;
            }
        }
    }
    drop(chunk_rx);
    let _ = reader_task.await;

    let _ = stdin.shutdown().await;
    drop(stdin);

    if write_err.is_none() && is_last {
        progress.emit("finalizing", true);
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("ssh wait failed: {e}"))?;
    if let Some(we) = write_err {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { we } else { stderr });
    }
    parse_remote_stdout_path(&output)
}

async fn stream_ssh_dir(
    ssh_dest: &str,
    port: Option<u16>,
    remote_dir: &str,
    local_dir: &Path,
    name: &str,
    is_last: bool,
    progress: &mut ProgressEmitter<'_>,
) -> Result<String, String> {
    let parent = local_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("/"));
    let part_id = random_part_id();
    let remote_cmd = format!(
        "sh -c {} _ {} {} {}",
        shell_single_quote(REMOTE_SSH_DIR_SCRIPT),
        shell_single_quote(remote_dir),
        shell_single_quote(name),
        shell_single_quote(&part_id),
    );
    let mut tar_child = Command::new("tar")
        .kill_on_drop(true)
        .env("COPYFILE_DISABLE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .arg("-cf")
        .arg("-")
        .arg("-C")
        .arg(parent)
        .arg("--")
        .arg(name)
        .spawn()
        .map_err(|e| format!("failed to launch local tar: {e}"))?;

    let mut ssh_child = build_ssh_command(ssh_dest, port, &remote_cmd)
        .spawn()
        .map_err(|e| format!("failed to launch ssh: {e}"))?;

    let mut tar_out = tar_child
        .stdout
        .take()
        .ok_or_else(|| "tar stdout unavailable".to_owned())?;
    let mut ssh_in = ssh_child
        .stdin
        .take()
        .ok_or_else(|| "ssh stdin unavailable".to_owned())?;

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut stream_err: Option<String> = None;
    loop {
        match tar_out.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = ssh_in.write_all(&buf[..n]).await {
                    stream_err = Some(format!("ssh stream write failed: {e}"));
                    break;
                }
                progress.add_bytes(n as u64);
            }
            Err(e) => {
                stream_err = Some(format!("tar read failed: {e}"));
                break;
            }
        }
    }

    let _ = ssh_in.shutdown().await;
    drop(ssh_in);
    drop(tar_out);

    if stream_err.is_none() && is_last {
        progress.emit("finalizing", true);
    }

    let (tar_res, ssh_res) = tokio::join!(tar_child.wait_with_output(), ssh_child.wait_with_output());
    let ssh_output = ssh_res.map_err(|e| format!("ssh wait failed: {e}"))?;
    if let Some(se) = stream_err {
        let stderr = String::from_utf8_lossy(&ssh_output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { se } else { stderr });
    }
    let tar_output = tar_res.map_err(|e| format!("tar wait failed: {e}"))?;
    if !tar_output.status.success() {
        let err = String::from_utf8_lossy(&tar_output.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            "local tar archive failed".to_owned()
        } else {
            err
        });
    }
    parse_remote_stdout_path(&ssh_output)
}

async fn pick_free_remote_name(
    transport: &TransportHandle,
    machine: &str,
    cwd: &str,
    base_name: &str,
) -> Result<Option<String>, RpcError> {
    for attempt in 1..=64 {
        let cand = candidate_name(base_name, attempt);
        match transport
            .call(
                "file.read",
                json!({
                    "on": machine,
                    "cwd": cwd,
                    "path": cand,
                    "offset": 1,
                    "limit": 0,
                }),
                Duration::from_secs(5),
            )
            .await
        {
            Err(err) if err.class == "rpc" && err.kind == "not_found" => {
                return Ok(Some(cand));
            }
            Ok(_) => continue,
            Err(err)
                if err.class == "rpc"
                    && matches!(err.kind.as_str(), "not_text" | "invalid_params") =>
            {
                // Existing binary/large/dir entry occupies this name.
                continue;
            }
            Err(err) if err.class == "rpc" => {
                // Method unsupported or denied on this core; let caller fall back.
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
    }
    Ok(Some(candidate_name(base_name, 65)))
}

async fn upload_via_hc_cwd(
    transport: &TransportHandle,
    machine: &str,
    cwd: &str,
    name: &str,
    b64: &str,
) -> Result<Option<String>, RpcError> {
    let Some(target_name) = pick_free_remote_name(transport, machine, cwd, name).await? else {
        return Ok(None);
    };
    match transport
        .call(
            "file.write",
            json!({
                "on": machine,
                "cwd": cwd,
                "path": target_name,
                "data": b64,
            }),
            PUT_FILE_TIMEOUT,
        )
        .await
    {
        Ok(reply) => {
            let remote = reply.get("path").and_then(Value::as_str).unwrap_or("");
            if remote.is_empty() || remote.chars().any(char::is_control) {
                Ok(None)
            } else {
                Ok(Some(remote.to_owned()))
            }
        }
        Err(err) if err.class == "rpc" && err.kind.is_empty() => Ok(None),
        Err(err) => Err(err),
    }
}

async fn upload_via_terminal_put(
    transport: &TransportHandle,
    addr: &str,
    name: &str,
    b64: &str,
) -> Result<String, RpcError> {
    let reply = transport
        .call(
            "terminal.put",
            json!({
                "terminal": addr,
                "name": name,
                "data": b64,
            }),
            PUT_FILE_TIMEOUT,
        )
        .await?;
    let remote = reply.get("path").and_then(Value::as_str).unwrap_or("");
    if remote.is_empty() || remote.chars().any(char::is_control) {
        return Err(RpcError::rpc(
            "invalid",
            "herdr-core returned invalid remote path",
            "",
        ));
    }
    Ok(remote.to_owned())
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

async fn resolve_machine_target(shared: &Rc<Shared>, addr: &str) -> Option<MachineTarget> {
    let mname = addr_machine(addr)?;
    resolve_machine_target_by_name(shared, mname).await
}

async fn resolve_dest_cwd(shared: &Shared, addr: &str, req_cwd: Option<&str>) -> Option<String> {
    if let Some(c) = req_cwd.map(str::trim).filter(|c| c.starts_with('/')) {
        return Some(c.to_owned());
    }
    if let Some(c) = shared
        .events
        .borrow()
        .terminal_cwd(addr)
        .filter(|c| c.starts_with('/'))
    {
        return Some(c);
    }
    if let Ok(term) = shared
        .transport
        .call(
            "terminal.get",
            json!({"terminal": addr}),
            Duration::from_secs(2),
        )
        .await
    {
        let c = crate::daemon::store::term_cwd(&term);
        if c.starts_with('/') {
            return Some(c);
        }
    }
    None
}

fn summarize_label(items: &[ScannedItem]) -> String {
    let valid: Vec<&ScannedItem> = items
        .iter()
        .filter(|i| !matches!(i.kind, ScannedKind::Refused(_)))
        .collect();
    match valid.as_slice() {
        [] => String::new(),
        [only] => match only.kind {
            ScannedKind::Dir { file_count, .. } if file_count > 0 => {
                format!("{}/ ({file_count})", only.name)
            }
            ScannedKind::Dir { .. } => format!("{}/", only.name),
            _ => only.name.clone(),
        },
        [first, ..] => format!("{} +{}", first.name, valid.len() - 1),
    }
}

pub async fn put_files(
    shared: &Rc<Shared>,
    req_id: u64,
    addr: &str,
    paths: &[String],
    req_cwd: Option<&str>,
    unlink_after: bool,
    stage_only: bool,
) -> Result<Value, RpcError> {
    if addr.is_empty() {
        return Err(RpcError::value("missing terminal address"));
    }
    validate_paths(paths).map_err(RpcError::value)?;

    let _unlink = UnlinkGuard {
        paths: paths.iter().map(PathBuf::from).collect(),
        enabled: unlink_after,
    };

    let ephemeral = stage_only || unlink_after;
    let paths_owned = paths.to_vec();
    let scanned = tokio::task::spawn_blocking(move || scan_local_paths(&paths_owned))
        .await
        .map_err(|e| RpcError::runtime(format!("file scan failed: {e}")))?;

    let machine = resolve_machine_target(shared, addr).await;
    let ssh_info = machine
        .as_ref()
        .filter(|m| m.is_ssh())
        .and_then(|m| parse_ssh_target(&m.target).ok());
    let dest_cwd = if ephemeral {
        None
    } else {
        resolve_dest_cwd(shared, addr, req_cwd).await
    };

    let mut uploaded: Vec<String> = Vec::new();
    let mut refused: Vec<Value> = Vec::new();
    let mut active_items: Vec<(ScannedItem, bool)> = Vec::new(); // (item, use_ssh)

    for item in scanned {
        match &item.kind {
            ScannedKind::Refused(reason) => {
                refused.push(json!({"name": item.name, "reason": reason}));
            }
            ScannedKind::File { size } => {
                if ephemeral {
                    if *size <= MAX_UPLOAD_BYTES {
                        active_items.push((item, false));
                    } else if ssh_info.is_some() {
                        active_items.push((item, true));
                    } else {
                        refused.push(json!({
                            "name": item.name,
                            "reason": format!("file exceeds 8 MiB limit ({size} bytes; large files require an SSH machine)"),
                        }));
                    }
                } else if ssh_info.is_some() {
                    active_items.push((item, true));
                } else if *size > MAX_UPLOAD_BYTES {
                    refused.push(json!({
                        "name": item.name,
                        "reason": format!("file exceeds 8 MiB limit ({size} bytes; large files require an SSH machine)"),
                    }));
                } else {
                    active_items.push((item, false));
                }
            }
            ScannedKind::Dir { .. } => {
                if ephemeral {
                    refused.push(json!({
                        "name": item.name,
                        "reason": "directories cannot be staged as temporary files",
                    }));
                } else if ssh_info.is_some() {
                    active_items.push((item, true));
                } else {
                    refused.push(json!({
                        "name": item.name,
                        "reason": "folders require an SSH machine",
                    }));
                }
            }
        }
    }

    if active_items.is_empty() {
        return Ok(json!({
            "paths": uploaded,
            "refused": refused,
        }));
    }

    let total_bytes: u64 = active_items
        .iter()
        .map(|(it, _)| match it.kind {
            ScannedKind::File { size } => size,
            ScannedKind::Dir { est_bytes, .. } => est_bytes,
            ScannedKind::Refused(_) => 0,
        })
        .sum();
    let any_ssh = active_items.iter().any(|(_, use_ssh)| *use_ssh);
    let route = if any_ssh { "ssh" } else { "hc" };
    let dest_label = if ephemeral {
        if any_ssh {
            STAGING_TMP_DIR.to_owned()
        } else {
            "staging".to_owned()
        }
    } else {
        dest_cwd.clone().unwrap_or_else(|| "~".to_owned())
    };
    let summary_items: Vec<ScannedItem> = active_items.iter().map(|(it, _)| it.clone()).collect();
    let label = summarize_label(&summary_items);
    let total_count = active_items.len();

    let mut progress = ProgressEmitter::new(
        shared,
        ProgressInit {
            req_id,
            route,
            dest: dest_label,
            ephemeral,
            bytes_total: total_bytes,
            files_total: total_count,
            label,
        },
    );
    progress.emit("uploading", true);

    for (idx, (item, use_ssh)) in active_items.into_iter().enumerate() {
        let is_last = idx + 1 == total_count;
        if total_count > 1 {
            progress.label = item.name.clone();
            progress.emit("uploading", true);
        }

        if use_ssh {
            let Some((ref ssh_dest, ssh_port)) = ssh_info else {
                refused.push(json!({
                    "name": item.name,
                    "reason": "SSH target unavailable",
                }));
                continue;
            };
            let target_dir = if ephemeral {
                STAGING_TMP_DIR
            } else {
                dest_cwd.as_deref().unwrap_or("")
            };
            let res = match item.kind {
                ScannedKind::File { size } => {
                    stream_ssh_file(
                        SshEndpoint {
                            dest: ssh_dest,
                            port: ssh_port,
                            remote_dir: target_dir,
                            create_dir: ephemeral,
                        },
                        &item.path,
                        &item.name,
                        size,
                        is_last,
                        &mut progress,
                    )
                    .await
                }
                ScannedKind::Dir { .. } => {
                    stream_ssh_dir(
                        ssh_dest,
                        ssh_port,
                        target_dir,
                        &item.path,
                        &item.name,
                        is_last,
                        &mut progress,
                    )
                    .await
                }
                ScannedKind::Refused(r) => Err(r),
            };
            match res {
                Ok(remote_path) => {
                    uploaded.push(remote_path);
                    progress.files_done += 1;
                }
                Err(reason) => {
                    refused.push(json!({"name": item.name, "reason": reason}));
                }
            }
            continue;
        }

        // herdr-core RPC path (`file.write` to CWD on non-SSH, or `terminal.put` staging).
        let pbuf = item.path.clone();
        let size = match item.kind {
            ScannedKind::File { size } => size,
            _ => 0,
        };
        let read_res = tokio::task::spawn_blocking(move || read_and_encode_small_file(&pbuf))
            .await
            .map_err(|e| RpcError::runtime(format!("file upload reader failed: {e}")))?;
        let (name, b64) = match read_res {
            Ok(pair) => pair,
            Err(reason) => {
                refused.push(json!({"name": item.name, "reason": reason}));
                continue;
            }
        };

        let hc_result: Result<String, RpcError> = if !ephemeral
            && let (Some(m), Some(cwd)) = (addr_machine(addr), dest_cwd.as_deref())
        {
            match upload_via_hc_cwd(&shared.transport, m, cwd, &name, &b64).await {
                Ok(Some(path)) => Ok(path),
                Ok(None) => upload_via_terminal_put(&shared.transport, addr, &name, &b64).await,
                Err(err) => Err(err),
            }
        } else {
            upload_via_terminal_put(&shared.transport, addr, &name, &b64).await
        };

        match hc_result {
            Ok(remote_path) => {
                uploaded.push(remote_path);
                progress.files_done += 1;
                progress.bytes_sent = progress.bytes_sent.saturating_add(size);
                progress.emit(if is_last { "finalizing" } else { "uploading" }, true);
            }
            Err(err) if err.class == "rpc" => {
                refused.push(json!({
                    "name": name,
                    "reason": err.display_message(),
                }));
            }
            Err(err) => {
                if uploaded.is_empty() && refused.is_empty() {
                    return Err(err);
                }
                refused.push(json!({
                    "name": name,
                    "reason": err.display_message(),
                }));
                break;
            }
        }
    }

    Ok(json!({
        "paths": uploaded,
        "refused": refused,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn validate_paths_rejects_empty_and_control_chars() {
        assert!(validate_paths(&[]).is_err());
        assert!(validate_paths(&[String::new()]).is_err());
        assert!(validate_paths(&["/tmp/a\nb".to_owned()]).is_err());
        assert!(validate_paths(&["/tmp/a\rb".to_owned()]).is_err());
        assert!(validate_paths(&["/tmp/a\x1bb".to_owned()]).is_err());
        assert!(validate_paths(&["/tmp/a\tb".to_owned()]).is_err());
        assert!(validate_paths(&["/tmp/a\x7fb".to_owned()]).is_err());
        assert!(validate_paths(&["/tmp/ok file's.png".to_owned()]).is_ok());
    }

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

    #[test]
    fn upload_refusal_rejects_dirs_missing_and_oversized_allows_8mib_exact() {
        let td = tempdir().unwrap();

        let dir_path = td.path().join("subdir");
        fs::create_dir(&dir_path).unwrap();
        assert!(upload_refusal(&dir_path).is_some());

        assert!(upload_refusal(&td.path().join("missing.bin")).is_some());

        let ok_path = td.path().join("ok.txt");
        fs::write(&ok_path, b"hello").unwrap();
        assert!(upload_refusal(&ok_path).is_none());

        let exact_path = td.path().join("exact_8m.bin");
        let f = fs::File::create(&exact_path).unwrap();
        f.set_len(MAX_UPLOAD_BYTES).unwrap();
        assert!(upload_refusal(&exact_path).is_none());

        let over_path = td.path().join("over_8m.bin");
        let mut f2 = fs::File::create(&over_path).unwrap();
        f2.set_len(MAX_UPLOAD_BYTES).unwrap();
        f2.write_all(&[0u8]).unwrap();
        f2.set_len(MAX_UPLOAD_BYTES + 1).unwrap();
        assert!(upload_refusal(&over_path).is_some());
    }

    #[test]
    fn remote_ssh_file_and_dir_scripts_are_atomic_collision_safe_and_verify_size() {
        let td = tempdir().unwrap();
        let remote_dir = td.path().join("cwd");
        fs::create_dir(&remote_dir).unwrap();

        // 1. Upload file with spaces & single quote into remote_dir -> lands intact.
        let payload = b"hello world 12345";
        let run_file_script = |dir: &Path, name: &str, expected: usize, data: &[u8]| {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(REMOTE_SSH_FILE_SCRIPT)
                .arg("_")
                .arg(dir)
                .arg(name)
                .arg(random_part_id())
                .arg(expected.to_string())
                .arg("0")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(data).unwrap();
            child.wait_with_output().unwrap()
        };

        let out1 = run_file_script(&remote_dir, "my file's.txt", payload.len(), payload);
        assert!(out1.status.success(), "{out1:?}");
        let p1 = PathBuf::from(String::from_utf8(out1.stdout).unwrap().trim());
        assert_eq!(p1, remote_dir.join("my file's.txt"));
        assert_eq!(fs::read(&p1).unwrap(), payload);

        // 2. Second upload with same name gets collision-safe `-2` suffix without clobbering.
        let payload2 = b"second copy";
        let out2 = run_file_script(&remote_dir, "my file's.txt", payload2.len(), payload2);
        assert!(out2.status.success(), "{out2:?}");
        let p2 = PathBuf::from(String::from_utf8(out2.stdout).unwrap().trim());
        assert_eq!(p2, remote_dir.join("my file's-2.txt"));
        assert_eq!(fs::read(&p1).unwrap(), payload);
        assert_eq!(fs::read(&p2).unwrap(), payload2);

        // 3. Truncated stream (simulating cancel mid-upload) fails & leaves ZERO `.herdr-part-*` files.
        let out_trunc = run_file_script(&remote_dir, "aborted.bin", 1000, b"partial");
        assert!(!out_trunc.status.success());
        assert!(!remote_dir.join("aborted.bin").exists());
        let left_parts: Vec<_> = fs::read_dir(&remote_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".herdr-part-"))
            .collect();
        assert!(left_parts.is_empty(), "leaked part files: {left_parts:?}");

        // 4. Directory tar stream lands atomically and auto-numbers on collision.
        let src_parent = td.path().join("src");
        let src_dir = src_parent.join("proj dir");
        fs::create_dir_all(src_dir.join("nested")).unwrap();
        fs::write(src_dir.join("nested/a.txt"), b"alpha").unwrap();

        let run_dir_script = |dest: &Path, name: &str| {
            let tar_bytes = std::process::Command::new("tar")
                .args(["-cf", "-", "-C"])
                .arg(&src_parent)
                .args(["--", name])
                .output()
                .unwrap();
            assert!(tar_bytes.status.success());
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(REMOTE_SSH_DIR_SCRIPT)
                .arg("_")
                .arg(dest)
                .arg(name)
                .arg(random_part_id())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&tar_bytes.stdout)
                .unwrap();
            child.wait_with_output().unwrap()
        };

        let d1 = run_dir_script(&remote_dir, "proj dir");
        assert!(d1.status.success(), "{d1:?}");
        let dp1 = PathBuf::from(String::from_utf8(d1.stdout).unwrap().trim());
        assert_eq!(dp1, remote_dir.join("proj dir"));
        assert_eq!(fs::read(dp1.join("nested/a.txt")).unwrap(), b"alpha");

        let d2 = run_dir_script(&remote_dir, "proj dir");
        assert!(d2.status.success(), "{d2:?}");
        let dp2 = PathBuf::from(String::from_utf8(d2.stdout).unwrap().trim());
        assert_eq!(dp2, remote_dir.join("proj dir-2"));
        assert_eq!(fs::read(dp2.join("nested/a.txt")).unwrap(), b"alpha");
    }
}
