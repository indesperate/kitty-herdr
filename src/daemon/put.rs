use crate::daemon::Shared;
use crate::daemon::transfer_common::{
    CHUNK_SIZE, MAX_UPLOAD_BYTES, MachineTarget, PUT_FILE_TIMEOUT, ProgressEmitter, ProgressInit,
    TempFileGuard, build_ssh_command, parse_ssh_target, random_part_id,
    resolve_machine_target_by_name, shell_single_quote, validate_basename,
};
use crate::daemon::transport::{RpcError, TransportHandle};
use crate::path_util::candidate_name;
use crate::protocol::addr_machine;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use walkdir::WalkDir;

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

/// Atomic POSIX sh receiver for a directory streamed as a `tar` archive rooted at `.` over SSH stdin.
/// Extracts into `.herdr-dir-*` and renames `$stage` into `$dest` only after `tar -xf -` exits 0,
/// so symlinked local directories upload their directory contents cleanly.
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
dest="$dir/$name"
n=2
while [ -e "$dest" ] || [ -L "$dest" ]; do
    dest="$dir/$name-$n"
    n=$((n + 1))
done
mv -- "$stage" "$dest"
trap - EXIT HUP INT TERM
printf '%s\n' "$dest"
"#;

fn validate_paths(paths: &[String]) -> Result<(), String> {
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
fn upload_refusal(path: &Path) -> Option<String> {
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

fn sanitize_basename(path: &Path) -> Result<String, String> {
    let raw = path.to_string_lossy();
    validate_basename(&raw, "cannot upload path")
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

#[derive(Clone, Copy)]
struct SshEndpoint<'a> {
    dest: &'a str,
    port: Option<u16>,
    remote_dir: &'a str,
    create_dir: bool,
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
        .arg("-C")
        .arg(local_dir)
        .args(["-cf", "-", "."])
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

fn partition_upload_items(
    scanned: Vec<ScannedItem>,
    ephemeral: bool,
    has_ssh: bool,
) -> (Vec<(ScannedItem, bool)>, Vec<Value>) {
    let mut active = Vec::new();
    let mut refused = Vec::new();
    for item in scanned {
        match &item.kind {
            ScannedKind::Refused(reason) => {
                refused.push(json!({"name": item.name, "reason": reason}));
            }
            ScannedKind::File { size } => {
                if ephemeral {
                    if *size <= MAX_UPLOAD_BYTES {
                        active.push((item, false));
                    } else if has_ssh {
                        active.push((item, true));
                    } else {
                        refused.push(json!({
                            "name": item.name,
                            "reason": format!("file exceeds 8 MiB limit ({size} bytes; large files require an SSH machine)"),
                        }));
                    }
                } else if has_ssh {
                    active.push((item, true));
                } else if *size > MAX_UPLOAD_BYTES {
                    refused.push(json!({
                        "name": item.name,
                        "reason": format!("file exceeds 8 MiB limit ({size} bytes; large files require an SSH machine)"),
                    }));
                } else {
                    active.push((item, false));
                }
            }
            ScannedKind::Dir { .. } => {
                if ephemeral {
                    refused.push(json!({
                        "name": item.name,
                        "reason": "directories cannot be staged as temporary files",
                    }));
                } else if has_ssh {
                    active.push((item, true));
                } else {
                    refused.push(json!({
                        "name": item.name,
                        "reason": "folders require an SSH machine",
                    }));
                }
            }
        }
    }
    (active, refused)
}

async fn put_item_ssh(
    item: &ScannedItem,
    ssh_info: Option<&(String, Option<u16>)>,
    ephemeral: bool,
    dest_cwd: Option<&str>,
    is_last: bool,
    progress: &mut ProgressEmitter<'_>,
) -> Result<String, String> {
    let Some((ssh_dest, ssh_port)) = ssh_info else {
        return Err("SSH target unavailable".to_owned());
    };
    let target_dir = if ephemeral {
        STAGING_TMP_DIR
    } else {
        dest_cwd.unwrap_or("")
    };
    match item.kind {
        ScannedKind::File { size } => {
            stream_ssh_file(
                SshEndpoint {
                    dest: ssh_dest,
                    port: *ssh_port,
                    remote_dir: target_dir,
                    create_dir: ephemeral,
                },
                &item.path,
                &item.name,
                size,
                is_last,
                progress,
            )
            .await
        }
        ScannedKind::Dir { .. } => {
            stream_ssh_dir(
                ssh_dest,
                *ssh_port,
                target_dir,
                &item.path,
                &item.name,
                is_last,
                progress,
            )
            .await
        }
        ScannedKind::Refused(ref r) => Err(r.clone()),
    }
}

enum HcItemOutcome {
    Uploaded(String),
    Refused(Value),
    Fatal(RpcError),
}

async fn put_item_hc(
    shared: &Shared,
    addr: &str,
    item: &ScannedItem,
    ephemeral: bool,
    dest_cwd: Option<&str>,
    is_last: bool,
    progress: &mut ProgressEmitter<'_>,
) -> HcItemOutcome {
    let pbuf = item.path.clone();
    let size = match item.kind {
        ScannedKind::File { size } => size,
        _ => 0,
    };
    let read_res = match tokio::task::spawn_blocking(move || read_and_encode_small_file(&pbuf))
        .await
    {
        Ok(res) => res,
        Err(e) => {
            return HcItemOutcome::Fatal(RpcError::runtime(format!(
                "file upload reader failed: {e}"
            )));
        }
    };
    let (name, b64) = match read_res {
        Ok(pair) => pair,
        Err(reason) => return HcItemOutcome::Refused(json!({"name": item.name, "reason": reason})),
    };

    let hc_result: Result<String, RpcError> = if !ephemeral
        && let (Some(m), Some(cwd)) = (addr_machine(addr), dest_cwd)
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
            progress.files_done += 1;
            progress.bytes_sent = progress.bytes_sent.saturating_add(size);
            progress.emit(if is_last { "finalizing" } else { "uploading" }, true);
            HcItemOutcome::Uploaded(remote_path)
        }
        Err(err) if err.class == "rpc" => HcItemOutcome::Refused(json!({
            "name": name,
            "reason": err.display_message(),
        })),
        Err(err) => HcItemOutcome::Fatal(err),
    }
}

pub(super) async fn put_files(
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

    let _unlink = TempFileGuard::many(paths.iter().map(PathBuf::from).collect(), unlink_after);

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

    let (active_items, mut refused) = partition_upload_items(scanned, ephemeral, ssh_info.is_some());
    let mut uploaded: Vec<String> = Vec::new();
    if active_items.is_empty() {
        return Ok(json!({ "paths": uploaded, "refused": refused }));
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
    let batch_label = summarize_label(&summary_items);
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
            label: batch_label.clone(),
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
            match put_item_ssh(
                &item,
                ssh_info.as_ref(),
                ephemeral,
                dest_cwd.as_deref(),
                is_last,
                &mut progress,
            )
            .await
            {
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

        match put_item_hc(
            shared,
            addr,
            &item,
            ephemeral,
            dest_cwd.as_deref(),
            is_last,
            &mut progress,
        )
        .await
        {
            HcItemOutcome::Uploaded(remote_path) => uploaded.push(remote_path),
            HcItemOutcome::Refused(entry) => refused.push(entry),
            HcItemOutcome::Fatal(err) => {
                if uploaded.is_empty() && refused.is_empty() {
                    return Err(err);
                }
                refused.push(json!({
                    "name": item.name,
                    "reason": err.display_message(),
                }));
                break;
            }
        }
    }

    if total_count > 1 {
        progress.label = batch_label;
        progress.emit("finalizing", true);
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

        // 4. Directory tar stream (including symlinked dirs) lands atomically and auto-numbers on collision.
        let src_parent = td.path().join("src");
        let src_dir = src_parent.join("proj dir");
        fs::create_dir_all(src_dir.join("nested")).unwrap();
        fs::write(src_dir.join("nested/a.txt"), b"alpha").unwrap();

        #[cfg(unix)]
        let sym_dir = {
            let link = src_parent.join("linked.v1");
            std::os::unix::fs::symlink(&src_dir, &link).unwrap();
            link
        };

        let run_dir_script = |dest: &Path, local_dir: &Path, name: &str| {
            let tar_bytes = std::process::Command::new("tar")
                .arg("-C")
                .arg(local_dir)
                .args(["-cf", "-", "."])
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

        let d1 = run_dir_script(&remote_dir, &src_dir, "proj dir");
        assert!(d1.status.success(), "{d1:?}");
        let dp1 = PathBuf::from(String::from_utf8(d1.stdout).unwrap().trim());
        assert_eq!(dp1, remote_dir.join("proj dir"));
        assert_eq!(fs::read(dp1.join("nested/a.txt")).unwrap(), b"alpha");

        let d2 = run_dir_script(&remote_dir, &src_dir, "proj dir");
        assert!(d2.status.success(), "{d2:?}");
        let dp2 = PathBuf::from(String::from_utf8(d2.stdout).unwrap().trim());
        assert_eq!(dp2, remote_dir.join("proj dir-2"));
        assert_eq!(fs::read(dp2.join("nested/a.txt")).unwrap(), b"alpha");

        #[cfg(unix)]
        {
            let ds = run_dir_script(&remote_dir, &sym_dir, "linked.v1");
            assert!(ds.status.success(), "{ds:?}");
            let dps = PathBuf::from(String::from_utf8(ds.stdout).unwrap().trim());
            assert_eq!(dps, remote_dir.join("linked.v1"));
            assert_eq!(fs::read(dps.join("nested/a.txt")).unwrap(), b"alpha");
        }
    }
}
