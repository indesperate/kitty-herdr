use crate::path_util::{candidate_name_for, expand_tilde, resolve_local_dest};
use crate::protocol::RemoteFileMessage;
use std::fs;
use std::path::{Path, PathBuf};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn abbreviate_home(path: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        let trimmed = home_str.trim_end_matches('/');
        if !trimmed.is_empty() {
            if path == trimmed {
                return "~".to_owned();
            }
            if let Some(rest) = path.strip_prefix(trimmed)
                && rest.starts_with('/')
            {
                return format!("~{rest}");
            }
        }
    }
    path.to_owned()
}

pub(super) fn default_save_input(state: &RemoteFileMessage) -> String {
    let base_dir = state.default_save_dir.trim();
    let dir = if base_dir.is_empty() {
        dirs::download_dir()
            .or_else(dirs::home_dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_owned())
    } else {
        base_dir.to_owned()
    };
    let name = state.name.trim();
    let joined = if name.is_empty() {
        dir
    } else {
        Path::new(&dir).join(name).to_string_lossy().into_owned()
    };
    abbreviate_home(&joined)
}

pub(super) fn graphemes(s: &str) -> Vec<&str> {
    s.graphemes(true).collect()
}

pub(super) fn byte_index_at_grapheme(s: &str, g_idx: usize) -> usize {
    s.grapheme_indices(true)
        .nth(g_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

pub(super) fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in &items[1..] {
        let mut keep = 0usize;
        for (a, b) in prefix.iter().zip(item.chars()) {
            if *a == b {
                keep += 1;
            } else {
                break;
            }
        }
        prefix.truncate(keep);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

pub(super) fn find_path_candidates(raw_input: &str) -> Option<(String, String, Vec<String>)> {
    let (dir_display, prefix) = match raw_input.rfind('/') {
        Some(idx) => (&raw_input[..=idx], &raw_input[idx + 1..]),
        None => ("", raw_input),
    };
    let fs_dir = if dir_display.is_empty() {
        PathBuf::from(".")
    } else {
        expand_tilde(dir_display)
    };
    let entries = fs::read_dir(&fs_dir).ok()?;
    let show_hidden = prefix.starts_with('.');
    let mut dirs_out = Vec::new();
    let mut files_out = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if !name.starts_with(prefix) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
            || entry.path().is_dir();
        if is_dir {
            dirs_out.push(format!("{name}/"));
        } else {
            files_out.push(name);
        }
    }
    dirs_out.sort_unstable();
    files_out.sort_unstable();
    dirs_out.extend(files_out);
    if dirs_out.is_empty() {
        return None;
    }
    Some((dir_display.to_owned(), prefix.to_owned(), dirs_out))
}

pub(super) fn preview_collision_name(
    raw_input: &str,
    fallback_name: &str,
    is_dir: bool,
) -> Option<String> {
    let target = resolve_local_dest(raw_input, fallback_name, is_dir).ok()?;
    if target.symlink_metadata().is_err() {
        return None;
    }
    let parent = target.parent()?;
    let base = target.file_name()?.to_str()?;
    for attempt in 2..=256 {
        let cand_name = candidate_name_for(base, attempt, is_dir);
        if parent.join(&cand_name).symlink_metadata().is_err() {
            return Some(cand_name);
        }
    }
    None
}
