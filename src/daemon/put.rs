use crate::daemon::transport::{RpcError, TransportHandle};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;
pub const PUT_FILE_TIMEOUT: Duration = Duration::from_secs(120);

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

fn is_safe_unquoted(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '/' | '.' | '_' | '-' | '+' | '=' | ':' | '@' | '%' | '~' | ','
        )
}

pub fn quote_path(path: &str) -> String {
    if !path.is_empty() && path.chars().all(is_safe_unquoted) {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('\'');
    for ch in path.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// POSIX-quote file paths, space-joined with a trailing `' '` (never `'\n'`).
pub fn quote_paths(paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for p in paths {
        out.push_str(&quote_path(p));
        out.push(' ');
    }
    out
}

/// Return `Some(reason)` if `path` cannot be uploaded via `terminal.put`.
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

fn path_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn read_and_encode_file(path: &Path) -> Result<(String, String), String> {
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

pub async fn put_files(
    transport: &TransportHandle,
    addr: &str,
    paths: &[String],
    unlink_after: bool,
) -> Result<Value, RpcError> {
    if addr.is_empty() {
        return Err(RpcError::value("missing terminal address"));
    }
    validate_paths(paths).map_err(RpcError::value)?;

    let _unlink = UnlinkGuard {
        paths: paths.iter().map(PathBuf::from).collect(),
        enabled: unlink_after,
    };

    let mut uploaded: Vec<String> = Vec::new();
    let mut refused: Vec<Value> = Vec::new();

    for raw in paths {
        let pbuf = PathBuf::from(raw);
        let fallback_name = path_display_name(&pbuf);
        let read_res = tokio::task::spawn_blocking(move || read_and_encode_file(&pbuf))
            .await
            .map_err(|e| RpcError::runtime(format!("file upload reader failed: {e}")))?;
        let (name, b64) = match read_res {
            Ok(pair) => pair,
            Err(reason) => {
                refused.push(json!({"name": fallback_name, "reason": reason}));
                continue;
            }
        };

        match transport
            .call(
                "terminal.put",
                json!({
                    "terminal": addr,
                    "name": name,
                    "data": b64,
                }),
                PUT_FILE_TIMEOUT,
            )
            .await
        {
            Ok(reply) => {
                let remote = reply.get("path").and_then(Value::as_str).unwrap_or("");
                if remote.is_empty() || remote.chars().any(char::is_control) {
                    refused.push(json!({
                        "name": name,
                        "reason": "herdr-core returned invalid remote path",
                    }));
                } else {
                    uploaded.push(remote.to_owned());
                }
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

    let quoted = quote_paths(&uploaded);
    Ok(json!({
        "paths": uploaded,
        "quoted": quoted,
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
    fn quote_paths_follows_posix_rules_with_trailing_space_no_newline() {
        assert_eq!(quote_paths(&[]), "");
        assert_eq!(
            quote_paths(&["/tmp/a_b-1.2+3=4:5@6%7~8,9/file.png".to_owned()]),
            "/tmp/a_b-1.2+3=4:5@6%7~8,9/file.png "
        );
        assert_eq!(
            quote_paths(&[
                "/tmp/simple.txt".to_owned(),
                "/tmp/my file.png".to_owned(),
                "/tmp/it's$here".to_owned(),
            ]),
            "/tmp/simple.txt '/tmp/my file.png' '/tmp/it'\\''s$here' "
        );
        let q = quote_paths(&["/tmp/a".to_owned()]);
        assert!(q.ends_with(' '));
        assert!(!q.contains('\n'));
    }

    #[test]
    fn upload_refusal_rejects_dirs_missing_and_oversized_allows_8mib_exact() {
        let td = tempdir().unwrap();

        // Directory refused.
        let dir_path = td.path().join("subdir");
        fs::create_dir(&dir_path).unwrap();
        assert!(upload_refusal(&dir_path).is_some());

        // Missing file refused.
        assert!(upload_refusal(&td.path().join("missing.bin")).is_some());

        // Regular small file allowed.
        let ok_path = td.path().join("ok.txt");
        fs::write(&ok_path, b"hello").unwrap();
        assert!(upload_refusal(&ok_path).is_none());

        // Exact 8 MiB allowed (sparse file via set_len).
        let exact_path = td.path().join("exact_8m.bin");
        let f = fs::File::create(&exact_path).unwrap();
        f.set_len(MAX_UPLOAD_BYTES).unwrap();
        assert!(upload_refusal(&exact_path).is_none());

        // 8 MiB + 1 byte refused.
        let over_path = td.path().join("over_8m.bin");
        let mut f2 = fs::File::create(&over_path).unwrap();
        f2.set_len(MAX_UPLOAD_BYTES).unwrap();
        f2.write_all(&[0u8]).unwrap();
        // Actually write at end via set_len(MAX_UPLOAD_BYTES + 1) to be exact.
        f2.set_len(MAX_UPLOAD_BYTES + 1).unwrap();
        assert!(upload_refusal(&over_path).is_some());
    }
}
