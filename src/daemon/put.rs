use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::fs;
use std::io::Read as _;
use std::path::Path;

/// Matches herdr-core's `put::MAX_BYTES` (8 MiB raw).
pub const MAX_PUT_BYTES: u64 = 8 << 20;

fn path_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.display().to_string())
}

/// Validate and read a local file for `herdr-core` `terminal.put`.
///
/// Returns `(filename, standard_base64_payload)` on success, or a human-readable
/// error message suitable for Kitty's error popup.
pub fn read_local_file_for_put(path: &Path, max_bytes: u64) -> Result<(String, String), String> {
    let label = path_label(path);
    let meta = fs::metadata(path).map_err(|e| format!("{label}: {e}"))?;
    if meta.is_dir() {
        return Err(format!(
            "{label}: directories are not supported for remote drop"
        ));
    }
    if !meta.is_file() {
        return Err(format!(
            "{label}: only regular files are supported for remote drop"
        ));
    }
    if meta.len() > max_bytes {
        let size_mib = meta.len() as f64 / (1u64 << 20) as f64;
        let limit_mib = max_bytes as f64 / (1u64 << 20) as f64;
        return Err(format!(
            "{label}: file is {size_mib:.1} MiB (limit is {limit_mib:.0} MiB)"
        ));
    }

    let file = fs::File::open(path).map_err(|e| format!("{label}: {e}"))?;
    let mut raw = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| format!("{label}: {e}"))?;
    if raw.len() as u64 > max_bytes {
        let limit_mib = max_bytes as f64 / (1u64 << 20) as f64;
        return Err(format!("{label}: file exceeds {limit_mib:.0} MiB limit"));
    }

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_owned();
    Ok((name, STANDARD.encode(&raw)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn validates_and_encodes_regular_empty_symlink_dir_missing_and_oversize() {
        let td = tempdir().unwrap();
        let dir = td.path();

        let regular = dir.join("hello.txt");
        fs::write(&regular, b"hello world").unwrap();
        let (name, b64) = read_local_file_for_put(&regular, MAX_PUT_BYTES).unwrap();
        assert_eq!(name, "hello.txt");
        assert_eq!(b64, STANDARD.encode(b"hello world"));

        let empty = dir.join("empty.bin");
        fs::write(&empty, b"").unwrap();
        let (name, b64) = read_local_file_for_put(&empty, MAX_PUT_BYTES).unwrap();
        assert_eq!(name, "empty.bin");
        assert_eq!(b64, "");

        let link = dir.join("alias.txt");
        symlink(&regular, &link).unwrap();
        let (name, b64) = read_local_file_for_put(&link, MAX_PUT_BYTES).unwrap();
        assert_eq!(name, "alias.txt");
        assert_eq!(b64, STANDARD.encode(b"hello world"));

        let sub = dir.join("folder");
        fs::create_dir(&sub).unwrap();
        let err = read_local_file_for_put(&sub, MAX_PUT_BYTES).unwrap_err();
        assert!(err.contains("directories"), "{err}");

        let missing = dir.join("nope.txt");
        assert!(read_local_file_for_put(&missing, MAX_PUT_BYTES).is_err());

        let big = dir.join("big.bin");
        fs::write(&big, vec![b'x'; 1024]).unwrap();
        let err = read_local_file_for_put(&big, 512).unwrap_err();
        assert!(err.contains("limit"), "{err}");
    }
}
