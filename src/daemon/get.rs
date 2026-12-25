use crate::daemon::Shared;
use crate::daemon::put::{
    CHUNK_SIZE, MAX_UPLOAD_BYTES, MachineTarget, PUT_FILE_TIMEOUT, ProgressEmitter, ProgressInit,
    build_ssh_command, candidate_name, parse_ssh_target, random_part_id,
    resolve_machine_target_by_name, shell_single_quote,
};
use crate::daemon::transport::RpcError;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const STAT_TIMEOUT: Duration = Duration::from_secs(10);

/// Fast POSIX sh metadata probe: classifies a remote path as `file`, `dir`, `missing`, or `other`
/// with O(1) `stat` for files and 1-second bounded `du` for folders (never reading file contents).
const REMOTE_STAT_SCRIPT: &str = r#"set -u
p=$1
if [ ! -e "$p" ]; then
    printf 'missing\t0\n'
    exit 0
fi
if [ -d "$p" ]; then
    sz=''
    if command -v timeout >/dev/null 2>&1; then
        sz=$(timeout 1 du -sk -- "$p" 2>/dev/null | awk 'NR==1{print $1 * 1024}')
    fi
    printf 'dir\t%s\n' "${sz:-0}"
    exit 0
fi
if [ -f "$p" ]; then
    sz=$(stat -Lc '%s' -- "$p" 2>/dev/null || stat -Lf '%z' -- "$p" 2>/dev/null || ls -dnL -- "$p" 2>/dev/null | awk '{print $5}')
    printf 'file\t%s\n' "${sz:-0}"
    exit 0
fi
printf 'other\t0\n'
"#;

/// Stream a single remote file over SSH stdout.
const REMOTE_SSH_CAT_SCRIPT: &str = r#"set -eu
p=$1
[ -f "$p" ] || { echo "not a regular file: $p" >&2; exit 1; }
exec cat -- "$p"
"#;

/// Stream a remote directory as a tar archive rooted at `.` over SSH stdout.
/// Using `-C "$p" .` follows symlinks to directories and lets the receiver rename freely.
const REMOTE_SSH_TAR_DIR_SCRIPT: &str = r#"set -eu
p=$1
[ -d "$p" ] || { echo "not a directory: $p" >&2; exit 1; }
exec tar -C "$p" -cf - .
"#;

/// Size-guarded POSIX sh reader for non-SSH (`via` / network) machines via `machine.exec`.
const REMOTE_HC_CAT_SCRIPT: &str = r#"set -eu
p=$1
if [ -d "$p" ]; then
    echo "folder download requires an SSH machine" >&2
    exit 2
fi
[ -f "$p" ] || { echo "not a regular file: $p" >&2; exit 1; }
sz=$(stat -Lc '%s' -- "$p" 2>/dev/null || stat -Lf '%z' -- "$p" 2>/dev/null || ls -dnL -- "$p" 2>/dev/null | awk '{print $5}')
if [ -n "$sz" ] && [ "$sz" -gt 8388608 ]; then
    echo "file exceeds 8 MiB limit on non-SSH machine" >&2
    exit 3
fi
exec cat -- "$p"
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStat {
    pub kind: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct GetFileParams<'a> {
    pub req_id: u64,
    pub machine: &'a str,
    pub remote_path: &'a str,
    pub dest: &'a str,
    pub open_temp: bool,
    pub expected_kind: Option<&'a str>,
    pub expected_size: Option<u64>,
}

struct FileCleanup(Option<PathBuf>);

impl FileCleanup {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for FileCleanup {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

struct DirCleanup(Option<PathBuf>);

impl DirCleanup {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for DirCleanup {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

pub fn validate_remote_path(path: &str) -> Result<String, String> {
    if path.is_empty() {
        return Err("empty remote path".to_owned());
    }
    if path.chars().any(char::is_control) {
        return Err(format!("remote path contains control character: {path:?}"));
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("cannot download root directory '/'".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub fn remote_basename(remote_path: &str) -> Result<String, String> {
    let base = crate::protocol::path_basename(remote_path);
    if base.is_empty() || matches!(base, "." | "..") {
        return Err(format!("invalid remote filename in {remote_path:?}"));
    }
    if base.chars().any(char::is_control) || base.contains('/') || base.contains('\\') {
        return Err(format!("invalid filename {base:?}"));
    }
    Ok(base.to_owned())
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

pub fn resolve_local_dest(
    raw_dest: &str,
    fallback_name: &str,
    is_dir_download: bool,
) -> Result<PathBuf, String> {
    let clean = raw_dest.trim();
    if clean.is_empty() {
        return Err("destination path is empty".to_owned());
    }
    if clean.chars().any(char::is_control) {
        return Err("destination path contains control characters".to_owned());
    }
    let trailing_sep = clean.ends_with('/');
    let expanded = expand_tilde(clean);
    let target = if trailing_sep || (!is_dir_download && expanded.is_dir()) {
        expanded.join(fallback_name)
    } else {
        expanded
    };
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if name.is_empty() || matches!(name, "." | "..") {
        return Err(format!("invalid destination path: {}", target.display()));
    }
    if target.parent().is_none() {
        return Err(format!("invalid destination parent: {}", target.display()));
    }
    Ok(target)
}

pub fn parse_stat_output(stdout: &str) -> Result<RemoteStat, String> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| "remote stat returned empty output".to_owned())?;
    let (kind_raw, size_raw) = line.split_once('\t').unwrap_or((line, "0"));
    let kind = match kind_raw.trim() {
        "file" | "dir" | "missing" | "other" => kind_raw.trim().to_owned(),
        other => return Err(format!("unexpected remote stat kind: {other:?}")),
    };
    let size = size_raw.trim().parse::<u64>().unwrap_or(0);
    Ok(RemoteStat { kind, size })
}

fn evaluate_download_policy(stat: &RemoteStat, is_ssh: bool) -> (bool, String) {
    match stat.kind.as_str() {
        "missing" => (false, "Remote path not found".to_owned()),
        "other" => (false, "Only regular files and folders can be downloaded".to_owned()),
        "dir" if !is_ssh => (false, "Folder download requires an SSH machine".to_owned()),
        "file" if !is_ssh && stat.size > MAX_UPLOAD_BYTES => (
            false,
            format!(
                "File exceeds 8 MiB limit on non-SSH machine ({} bytes)",
                stat.size
            ),
        ),
        _ => (true, String::new()),
    }
}

async fn probe_remote_ssh(
    dest: &str,
    port: Option<u16>,
    remote_path: &str,
) -> Result<RemoteStat, String> {
    let remote_cmd = format!(
        "sh -c {} _ {}",
        shell_single_quote(REMOTE_STAT_SCRIPT),
        shell_single_quote(remote_path),
    );
    let mut cmd = build_ssh_command(dest, port, &remote_cmd);
    cmd.stdin(Stdio::null());
    let output = tokio::time::timeout(STAT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "ssh stat timed out".to_owned())?
        .map_err(|e| format!("failed to launch ssh: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("ssh stat failed (exit {:?})", output.status.code())
        } else {
            err
        });
    }
    parse_stat_output(&String::from_utf8_lossy(&output.stdout))
}

async fn probe_remote_hc(
    shared: &Shared,
    machine_name: &str,
    remote_path: &str,
) -> Result<RemoteStat, RpcError> {
    let reply = shared
        .transport
        .call(
            "machine.exec",
            json!({
                "on": machine_name,
                "argv": ["/bin/sh", "-c", REMOTE_STAT_SCRIPT, "_", remote_path],
                "timeout": STAT_TIMEOUT.as_secs_f64(),
            }),
            STAT_TIMEOUT + Duration::from_secs(2),
        )
        .await?;
    let code = reply.get("code").and_then(Value::as_i64);
    let stdout_b64 = reply.get("stdout").and_then(Value::as_str).unwrap_or("");
    let stderr_b64 = reply.get("stderr").and_then(Value::as_str).unwrap_or("");
    if code != Some(0) {
        let err = B64
            .decode(stderr_b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("remote stat failed (exit {code:?})"));
        return Err(RpcError::rpc("io", err, ""));
    }
    let stdout_bytes = B64
        .decode(stdout_b64)
        .map_err(|e| RpcError::rpc("invalid", format!("invalid base64 from exec: {e}"), ""))?;
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    parse_stat_output(&stdout).map_err(|e| RpcError::rpc("invalid", e, ""))
}

async fn probe_remote_with_target(
    shared: &Shared,
    target: &MachineTarget,
    remote_path: &str,
) -> Result<RemoteStat, RpcError> {
    if target.is_ssh() {
        let (dest, port) = parse_ssh_target(&target.target).map_err(RpcError::value)?;
        probe_remote_ssh(&dest, port, remote_path)
            .await
            .map_err(|e| RpcError::rpc("ssh", e, ""))
    } else {
        probe_remote_hc(shared, &target.name, remote_path).await
    }
}

pub async fn stat_remote(
    shared: &Rc<Shared>,
    machine_name: &str,
    raw_path: &str,
) -> Result<Value, RpcError> {
    let mname = machine_name.trim();
    if mname.is_empty() {
        return Err(RpcError::value("missing machine name"));
    }
    let remote_path = validate_remote_path(raw_path).map_err(RpcError::value)?;
    let target = resolve_machine_target_by_name(shared, mname)
        .await
        .ok_or_else(|| RpcError::rpc("not_found", format!("unknown machine {mname:?}"), ""))?;
    let stat = probe_remote_with_target(shared, &target, &remote_path).await?;
    let is_ssh = target.is_ssh();
    let (can_download, refusal) = evaluate_download_policy(&stat, is_ssh);
    Ok(json!({
        "kind": stat.kind,
        "size": stat.size,
        "route": if is_ssh { "ssh" } else { "hc" },
        "can_download": can_download,
        "refusal": refusal,
    }))
}

fn publish_local_file(part_path: &Path, desired_dest: &Path) -> Result<PathBuf, String> {
    let parent = desired_dest
        .parent()
        .ok_or_else(|| format!("missing parent directory for {}", desired_dest.display()))?;
    let base = desired_dest
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid filename in {}", desired_dest.display()))?;

    for attempt in 1..=256 {
        let cand = parent.join(candidate_name(base, attempt));
        match fs::hard_link(part_path, &cand) {
            Ok(()) => {
                let _ = fs::remove_file(part_path);
                return Ok(cand);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                if cand.symlink_metadata().is_ok() {
                    continue;
                }
                fs::rename(part_path, &cand)
                    .map_err(|re| format!("failed to finalize {}: {re}", cand.display()))?;
                return Ok(cand);
            }
        }
    }
    Err(format!(
        "too many existing files matching {}",
        desired_dest.display()
    ))
}

fn publish_local_dir(stage_dir: &Path, desired_dest: &Path) -> Result<PathBuf, String> {
    let parent = desired_dest
        .parent()
        .ok_or_else(|| format!("missing parent directory for {}", desired_dest.display()))?;
    let base = desired_dest
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid directory name in {}", desired_dest.display()))?;

    for attempt in 1..=256 {
        let cand = parent.join(candidate_name(base, attempt));
        if cand.symlink_metadata().is_ok() {
            continue;
        }
        match fs::rename(stage_dir, &cand) {
            Ok(()) => return Ok(cand),
            Err(e) if cand.symlink_metadata().is_ok() => {
                let _ = e;
                continue;
            }
            Err(e) => return Err(format!("failed to finalize {}: {e}", cand.display())),
        }
    }
    Err(format!(
        "too many existing folders matching {}",
        desired_dest.display()
    ))
}

fn create_private_open_temp_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("kitty-herdr-open-{}", random_part_id()));
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create temp dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

async fn download_ssh_file(
    dest_host: &str,
    port: Option<u16>,
    remote_path: &str,
    local_dest: &Path,
    expected_size: Option<u64>,
    progress: &mut ProgressEmitter<'_>,
) -> Result<(PathBuf, u64), String> {
    let parent = local_dest
        .parent()
        .ok_or_else(|| format!("missing parent directory for {}", local_dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;

    let part_path = parent.join(format!(".herdr-part-{}", random_part_id()));
    let mut part_guard = FileCleanup::new(part_path.clone());

    let remote_cmd = format!(
        "sh -c {} _ {}",
        shell_single_quote(REMOTE_SSH_CAT_SCRIPT),
        shell_single_quote(remote_path),
    );
    let mut cmd = build_ssh_command(dest_host, port, &remote_cmd);
    cmd.stdin(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch ssh: {e}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ssh stdout unavailable".to_owned())?;

    let part_owned = part_path.clone();
    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let writer_task = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        use std::io::Write as _;
        let mut file = fs::File::create(&part_owned)
            .map_err(|e| format!("cannot create staging file: {e}"))?;
        let mut written: u64 = 0;
        while let Some(buf) = chunk_rx.blocking_recv() {
            file.write_all(&buf)
                .map_err(|e| format!("cannot write local file: {e}"))?;
            written = written.saturating_add(buf.len() as u64);
        }
        file.flush()
            .map_err(|e| format!("cannot flush local file: {e}"))?;
        Ok(written)
    });

    let mut read_err: Option<String> = None;
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if chunk_tx.send(buf[..n].to_vec()).await.is_err() {
                    read_err = Some("local file writer stopped early".to_owned());
                    break;
                }
                progress.add_bytes_phase(n as u64, "downloading");
            }
            Err(e) => {
                read_err = Some(format!("ssh stream read failed: {e}"));
                break;
            }
        }
    }
    drop(chunk_tx);
    drop(stdout);

    if read_err.is_none() {
        progress.emit("finalizing", true);
    }

    let (write_join, ssh_res) = tokio::join!(writer_task, child.wait_with_output());
    let written = write_join
        .map_err(|e| format!("file writer task panicked: {e}"))??;
    let ssh_output = ssh_res.map_err(|e| format!("ssh wait failed: {e}"))?;

    if let Some(err) = read_err {
        let stderr = String::from_utf8_lossy(&ssh_output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { err } else { stderr });
    }
    if !ssh_output.status.success() {
        let stderr = String::from_utf8_lossy(&ssh_output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("ssh download failed (exit {:?})", ssh_output.status.code())
        } else {
            stderr
        });
    }
    if let Some(exp) = expected_size
        && written != exp
    {
        return Err(format!(
            "incomplete download: received {written} of {exp} bytes"
        ));
    }

    let final_path = publish_local_file(&part_path, local_dest)?;
    part_guard.disarm();
    Ok((final_path, written))
}

async fn download_ssh_dir(
    dest_host: &str,
    port: Option<u16>,
    remote_path: &str,
    local_dest: &Path,
    progress: &mut ProgressEmitter<'_>,
) -> Result<(PathBuf, u64), String> {
    let parent = local_dest
        .parent()
        .ok_or_else(|| format!("missing parent directory for {}", local_dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;

    let stage_dir = parent.join(format!(".herdr-dir-{}", random_part_id()));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("cannot create staging directory: {e}"))?;
    let mut dir_guard = DirCleanup::new(stage_dir.clone());

    let remote_cmd = format!(
        "sh -c {} _ {}",
        shell_single_quote(REMOTE_SSH_TAR_DIR_SCRIPT),
        shell_single_quote(remote_path),
    );
    let mut ssh_cmd = build_ssh_command(dest_host, port, &remote_cmd);
    ssh_cmd.stdin(Stdio::null());
    let mut ssh_child = ssh_cmd
        .spawn()
        .map_err(|e| format!("failed to launch ssh: {e}"))?;
    let mut ssh_out = ssh_child
        .stdout
        .take()
        .ok_or_else(|| "ssh stdout unavailable".to_owned())?;

    let mut tar_child = Command::new("tar")
        .kill_on_drop(true)
        .arg("-C")
        .arg(&stage_dir)
        .args(["-xf", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch local tar: {e}"))?;
    let mut tar_in = tar_child
        .stdin
        .take()
        .ok_or_else(|| "tar stdin unavailable".to_owned())?;

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut total: u64 = 0;
    let mut stream_err: Option<String> = None;
    loop {
        match ssh_out.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = tar_in.write_all(&buf[..n]).await {
                    stream_err = Some(format!("local tar write failed: {e}"));
                    break;
                }
                total = total.saturating_add(n as u64);
                progress.add_bytes_phase(n as u64, "downloading");
            }
            Err(e) => {
                stream_err = Some(format!("ssh tar stream read failed: {e}"));
                break;
            }
        }
    }
    let _ = tar_in.shutdown().await;
    drop(tar_in);
    drop(ssh_out);

    if stream_err.is_none() {
        progress.emit("finalizing", true);
    }

    let (ssh_res, tar_res) = tokio::join!(ssh_child.wait_with_output(), tar_child.wait_with_output());
    let ssh_output = ssh_res.map_err(|e| format!("ssh wait failed: {e}"))?;
    let tar_output = tar_res.map_err(|e| format!("tar wait failed: {e}"))?;

    if let Some(err) = stream_err {
        let ssh_err = String::from_utf8_lossy(&ssh_output.stderr).trim().to_owned();
        let tar_err = String::from_utf8_lossy(&tar_output.stderr).trim().to_owned();
        let detail = if !ssh_err.is_empty() {
            ssh_err
        } else if !tar_err.is_empty() {
            tar_err
        } else {
            err
        };
        return Err(detail);
    }
    if !ssh_output.status.success() {
        let stderr = String::from_utf8_lossy(&ssh_output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("ssh folder download failed (exit {:?})", ssh_output.status.code())
        } else {
            stderr
        });
    }
    if !tar_output.status.success() {
        let stderr = String::from_utf8_lossy(&tar_output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("local tar extract failed (exit {:?})", tar_output.status.code())
        } else {
            stderr
        });
    }

    let final_dir = publish_local_dir(&stage_dir, local_dest)?;
    dir_guard.disarm();
    Ok((final_dir, total))
}

async fn download_hc_file(
    shared: &Shared,
    machine_name: &str,
    remote_path: &str,
    local_dest: &Path,
) -> Result<(PathBuf, u64), RpcError> {
    let reply = shared
        .transport
        .call(
            "machine.exec",
            json!({
                "on": machine_name,
                "argv": ["/bin/sh", "-c", REMOTE_HC_CAT_SCRIPT, "_", remote_path],
                "timeout": PUT_FILE_TIMEOUT.as_secs_f64(),
            }),
            PUT_FILE_TIMEOUT + Duration::from_secs(5),
        )
        .await?;
    let code = reply.get("code").and_then(Value::as_i64);
    let truncated = reply.get("truncated").and_then(Value::as_bool).unwrap_or(false);
    let stdout_b64 = reply.get("stdout").and_then(Value::as_str).unwrap_or("");
    let stderr_b64 = reply.get("stderr").and_then(Value::as_str).unwrap_or("");
    if code != Some(0) {
        let err = B64
            .decode(stderr_b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("remote download failed (exit {code:?})"));
        return Err(RpcError::rpc("io", err, ""));
    }
    if truncated {
        return Err(RpcError::rpc(
            "limit",
            "file exceeds 8 MiB limit on non-SSH machine",
            "requires an SSH machine",
        ));
    }
    let bytes = B64
        .decode(stdout_b64)
        .map_err(|e| RpcError::rpc("invalid", format!("invalid base64 from exec: {e}"), ""))?;
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(RpcError::rpc(
            "limit",
            "file exceeds 8 MiB limit on non-SSH machine",
            "requires an SSH machine",
        ));
    }

    let parent = local_dest
        .parent()
        .ok_or_else(|| RpcError::value(format!("invalid destination {}", local_dest.display())))?;
    fs::create_dir_all(parent)
        .map_err(|e| RpcError::rpc("io", format!("cannot create {}: {e}", parent.display()), ""))?;
    let part_path = parent.join(format!(".herdr-part-{}", random_part_id()));
    let mut part_guard = FileCleanup::new(part_path.clone());
    fs::write(&part_path, &bytes)
        .map_err(|e| RpcError::rpc("io", format!("cannot write staging file: {e}"), ""))?;
    let final_path = publish_local_file(&part_path, local_dest)
        .map_err(|e| RpcError::rpc("io", e, ""))?;
    part_guard.disarm();
    Ok((final_path, bytes.len() as u64))
}

pub async fn get_file(shared: &Rc<Shared>, params: GetFileParams<'_>) -> Result<Value, RpcError> {
    let mname = params.machine.trim();
    if mname.is_empty() {
        return Err(RpcError::value("missing machine name"));
    }
    let remote_path = validate_remote_path(params.remote_path).map_err(RpcError::value)?;
    let base_name = remote_basename(&remote_path).map_err(RpcError::value)?;

    let target = resolve_machine_target_by_name(shared, mname)
        .await
        .ok_or_else(|| RpcError::rpc("not_found", format!("unknown machine {mname:?}"), ""))?;
    let is_ssh = target.is_ssh();
    let route = if is_ssh { "ssh" } else { "hc" };

    let stat = match (params.expected_kind, params.expected_size) {
        (Some(k @ ("file" | "dir")), Some(sz)) => RemoteStat {
            kind: k.to_owned(),
            size: sz,
        },
        _ => probe_remote_with_target(shared, &target, &remote_path).await?,
    };
    let (can_download, refusal) = evaluate_download_policy(&stat, is_ssh);
    if !can_download {
        return Err(RpcError::rpc("refused", refusal, ""));
    }
    if params.open_temp && stat.kind != "file" {
        return Err(RpcError::value("open is only supported for remote files"));
    }

    let (local_dest, mut temp_guard, temp_dir_str) = if params.open_temp {
        let tdir = create_private_open_temp_dir().map_err(|e| RpcError::rpc("io", e, ""))?;
        let tdir_str = tdir.to_string_lossy().into_owned();
        let dst = tdir.join(&base_name);
        (dst, Some(DirCleanup::new(tdir)), Some(tdir_str))
    } else {
        let dst = resolve_local_dest(params.dest, &base_name, stat.kind == "dir")
            .map_err(RpcError::value)?;
        (dst, None, None)
    };

    let label = if stat.kind == "dir" {
        format!("{base_name}/")
    } else {
        base_name.clone()
    };
    let dest_display = local_dest
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut progress = ProgressEmitter::new(
        shared,
        ProgressInit {
            req_id: params.req_id,
            route,
            dest: dest_display,
            ephemeral: params.open_temp,
            bytes_total: stat.size,
            files_total: 1,
            label,
        },
    );
    progress.emit("downloading", true);

    let (final_path, bytes) = if is_ssh {
        let (host, port) = parse_ssh_target(&target.target).map_err(RpcError::value)?;
        if stat.kind == "dir" {
            download_ssh_dir(&host, port, &remote_path, &local_dest, &mut progress)
                .await
                .map_err(|e| RpcError::rpc("ssh", e, ""))?
        } else {
            let expected = (stat.size > 0 || params.expected_size == Some(0)).then_some(stat.size);
            download_ssh_file(
                &host,
                port,
                &remote_path,
                &local_dest,
                expected,
                &mut progress,
            )
            .await
            .map_err(|e| RpcError::rpc("ssh", e, ""))?
        }
    } else {
        let res = download_hc_file(shared, &target.name, &remote_path, &local_dest).await?;
        progress.bytes_sent = res.1;
        progress.bytes_total = res.1;
        progress.files_done = 1;
        progress.emit("finalizing", true);
        res
    };

    if let Some(guard) = temp_guard.as_mut() {
        guard.disarm();
    }

    Ok(json!({
        "path": final_path.to_string_lossy(),
        "temp_dir": temp_dir_str,
        "kind": stat.kind,
        "bytes": bytes,
        "route": route,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    #[test]
    fn validates_paths_and_parses_stat_output() {
        assert_eq!(
            validate_remote_path("/srv/work/logs/").unwrap(),
            "/srv/work/logs"
        );
        assert!(validate_remote_path("/").is_err());
        assert!(validate_remote_path("").is_err());
        assert!(validate_remote_path("/tmp/a\nb").is_err());

        assert_eq!(remote_basename("/srv/work/report.pdf").unwrap(), "report.pdf");
        assert_eq!(remote_basename("/srv/work/logs").unwrap(), "logs");

        assert_eq!(
            parse_stat_output("file\t123456\n").unwrap(),
            RemoteStat {
                kind: "file".into(),
                size: 123456
            }
        );
        assert_eq!(
            parse_stat_output("dir\t0\n").unwrap(),
            RemoteStat {
                kind: "dir".into(),
                size: 0
            }
        );
        assert_eq!(
            parse_stat_output("missing\t0\n").unwrap(),
            RemoteStat {
                kind: "missing".into(),
                size: 0
            }
        );
    }

    #[test]
    fn enforces_non_ssh_policy_and_collision_safe_local_publish() {
        let big_file = RemoteStat {
            kind: "file".into(),
            size: MAX_UPLOAD_BYTES + 1,
        };
        assert!(evaluate_download_policy(&big_file, true).0);
        assert!(!evaluate_download_policy(&big_file, false).0);

        let folder = RemoteStat {
            kind: "dir".into(),
            size: 1024,
        };
        assert!(evaluate_download_policy(&folder, true).0);
        assert!(!evaluate_download_policy(&folder, false).0);

        let dir = std::env::temp_dir().join(format!("kh-get-unit-{}", random_part_id()));
        fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("note.txt");
        fs::write(&existing, b"first").unwrap();

        let part = dir.join(".herdr-part-test");
        fs::write(&part, b"second").unwrap();
        let published = publish_local_file(&part, &existing).unwrap();
        assert_eq!(published, dir.join("note-2.txt"));
        assert_eq!(fs::read(&existing).unwrap(), b"first");
        assert_eq!(fs::read(&published).unwrap(), b"second");
        assert!(!part.exists());

        // Directory collision gets `-2` suffix without clobbering.
        let existing_dir = dir.join("logs");
        fs::create_dir_all(&existing_dir).unwrap();
        let stage_dir = dir.join(".herdr-dir-test");
        fs::create_dir_all(&stage_dir).unwrap();
        fs::write(stage_dir.join("a.txt"), b"ok").unwrap();
        let published_dir = publish_local_dir(&stage_dir, &existing_dir).unwrap();
        assert_eq!(published_dir, dir.join("logs-2"));
        assert_eq!(fs::read(published_dir.join("a.txt")).unwrap(), b"ok");
        assert!(!stage_dir.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_stat_and_tar_scripts_work_on_real_files_and_folders() {
        let dir = std::env::temp_dir().join(format!("kh-get-sh-{}", random_part_id()));
        let sub = dir.join("sub folder");
        fs::create_dir_all(&sub).unwrap();
        let file = dir.join("hello.bin");
        fs::write(&file, b"0123456789").unwrap();
        fs::write(sub.join("inside.txt"), b"nested").unwrap();

        let out_file = StdCommand::new("/bin/sh")
            .args(["-c", REMOTE_STAT_SCRIPT, "_", &file.to_string_lossy()])
            .output()
            .unwrap();
        assert!(out_file.status.success());
        assert_eq!(
            parse_stat_output(&String::from_utf8_lossy(&out_file.stdout)).unwrap(),
            RemoteStat {
                kind: "file".into(),
                size: 10
            }
        );

        let out_dir = StdCommand::new("/bin/sh")
            .args(["-c", REMOTE_STAT_SCRIPT, "_", &sub.to_string_lossy()])
            .output()
            .unwrap();
        assert!(out_dir.status.success());
        let st_dir = parse_stat_output(&String::from_utf8_lossy(&out_dir.stdout)).unwrap();
        assert_eq!(st_dir.kind, "dir");

        let out_miss = StdCommand::new("/bin/sh")
            .args([
                "-c",
                REMOTE_STAT_SCRIPT,
                "_",
                &dir.join("nope").to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out_miss.status.success());
        assert_eq!(
            parse_stat_output(&String::from_utf8_lossy(&out_miss.stdout))
                .unwrap()
                .kind,
            "missing"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
