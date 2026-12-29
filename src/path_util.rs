use std::borrow::Cow;
use std::path::PathBuf;

/// Replace a leading current-user home directory prefix with `~`.
pub(crate) fn abbreviate_home(path: &str) -> Cow<'_, str> {
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        let trimmed = home_str.trim_end_matches('/');
        if !trimmed.is_empty() {
            if path == trimmed {
                return Cow::Borrowed("~");
            }
            if let Some(rest) = path.strip_prefix(trimmed)
                && rest.starts_with('/')
            {
                return Cow::Owned(format!("~{rest}"));
            }
        }
    }
    Cow::Borrowed(path)
}

/// Expand a leading `~` or `~/` against the current user's home directory.
pub(crate) fn expand_tilde(raw: &str) -> PathBuf {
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

/// Resolve a user-supplied destination path (supporting `~`, trailing `/`, and existing dir targets).
pub(crate) fn resolve_local_dest(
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

fn split_stem_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

/// Collision-safe file name for `attempt` (`1` = original, `2+` = `stem-N.ext` or `name-N`).
pub(crate) fn candidate_name(name: &str, attempt: usize) -> String {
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

/// Collision-safe directory name for `attempt` (`1` = original, `2+` = `name-N`, never splitting on `.`).
pub(crate) fn candidate_dir_name(name: &str, attempt: usize) -> String {
    if attempt <= 1 {
        name.to_owned()
    } else {
        format!("{name}-{attempt}")
    }
}

/// Collision-safe name choosing directory or file rules based on `is_dir`.
pub(crate) fn candidate_name_for(name: &str, attempt: usize, is_dir: bool) -> String {
    if is_dir {
        candidate_dir_name(name, attempt)
    } else {
        candidate_name(name, attempt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abbreviate_home_replaces_exact_or_nested_home_prefix() {
        assert_eq!(abbreviate_home("/tmp/work"), "/tmp/work");
        if let Some(home) = dirs::home_dir() {
            let h = home.to_string_lossy();
            let h = h.trim_end_matches('/');
            if !h.is_empty() {
                assert_eq!(abbreviate_home(h), "~");
                assert_eq!(abbreviate_home(&format!("{h}/proj/a")), "~/proj/a");
                assert_eq!(abbreviate_home(&format!("{h}_other")), format!("{h}_other"));
            }
        }
    }

    #[test]
    fn candidate_name_handles_files_dotfiles_and_directories() {
        assert_eq!(candidate_name("report.pdf", 1), "report.pdf");
        assert_eq!(candidate_name("report.pdf", 2), "report-2.pdf");
        assert_eq!(candidate_name("archive.tar.gz", 3), "archive.tar-3.gz");
        assert_eq!(candidate_name("README", 2), "README-2");
        assert_eq!(candidate_name(".env", 2), ".env-2");

        // Directories never split on dots (matching REMOTE_SSH_DIR_SCRIPT).
        assert_eq!(candidate_dir_name("app.v1", 1), "app.v1");
        assert_eq!(candidate_dir_name("app.v1", 2), "app.v1-2");
        assert_eq!(candidate_dir_name("repo.git", 3), "repo.git-3");
        assert_eq!(candidate_name_for("app.v1", 2, true), "app.v1-2");
        assert_eq!(candidate_name_for("app.v1", 2, false), "app-2.v1");
    }

    #[test]
    fn resolve_local_dest_handles_trailing_slash_existing_dir_and_validation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let existing = dir.path();

        let into_dir = resolve_local_dest(&existing.to_string_lossy(), "log.txt", false)
            .expect("file into existing dir");
        assert_eq!(into_dir, existing.join("log.txt"));

        let dir_explicit = resolve_local_dest(&existing.to_string_lossy(), "logs", true)
            .expect("dir download keeps explicit path");
        assert_eq!(dir_explicit, existing);

        let dir_trailing = resolve_local_dest(&format!("{}/", existing.display()), "logs", true)
            .expect("trailing slash appends fallback");
        assert_eq!(dir_trailing, existing.join("logs"));

        assert_eq!(
            resolve_local_dest("/", "a", false).unwrap(),
            PathBuf::from("/a")
        );
        assert!(resolve_local_dest("   ", "a", false).is_err());
        assert!(resolve_local_dest("/tmp/bad\nname", "a", false).is_err());
        assert!(resolve_local_dest("/", "", false).is_err());
        assert!(resolve_local_dest("/tmp/..", "a", true).is_err());
    }
}
