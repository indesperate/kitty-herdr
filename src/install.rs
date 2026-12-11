use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_kitty.rs"));
}

const BIN_PATH_REL: &str = "herdr/_bin_path";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct InstallReport {
    pub written: Vec<String>,
    pub unchanged: usize,
    pub pruned: Vec<String>,
}

pub fn run(kitty_dir: Option<PathBuf>, no_config: bool, dry_run: bool) -> io::Result<()> {
    let target = resolve_kitty_dir(kitty_dir)?;
    let bin_path = env::current_exe()
        .ok()
        .map(|p| fs::canonicalize(&p).unwrap_or(p));
    let report = install_to(&target, bin_path.as_deref(), !no_config, dry_run)?;

    let prefix = if dry_run { "[dry-run] " } else { "" };
    if dry_run {
        for rel in &report.written {
            println!("{prefix}write {rel}");
        }
        for rel in &report.pruned {
            println!("{prefix}prune {rel}");
        }
    }
    println!(
        "{prefix}kitty-herdr {} -> {} ({} written, {} unchanged, {} pruned)",
        env!("CARGO_PKG_VERSION"),
        target.display(),
        report.written.len(),
        report.unchanged,
        report.pruned.len(),
    );
    Ok(())
}

pub fn resolve_kitty_dir(override_dir: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(dir) = override_dir {
        return Ok(dir);
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("kitty"));
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(home).join(".config").join("kitty"));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "could not determine Kitty config dir (set --kitty-dir, XDG_CONFIG_HOME, or HOME)",
    ))
}

pub fn install_to(
    kitty_dir: &Path,
    bin_path: Option<&Path>,
    install_config: bool,
    dry_run: bool,
) -> io::Result<InstallReport> {
    let mut report = InstallReport::default();

    // Never follow symlinked managed directories back into a source checkout.
    let herdr_dir = kitty_dir.join("herdr");
    let herdr_was_symlink = is_symlink(&herdr_dir)?;
    if herdr_was_symlink && !dry_run {
        fs::remove_file(&herdr_dir)?;
    }

    if install_config {
        let conf_d = kitty_dir.join("conf.d");
        if is_symlink(&conf_d)? && !dry_run {
            fs::remove_file(&conf_d)?;
        }
        for &(rel, content) in embedded::CONFIG_FILES {
            sync_file(kitty_dir, rel, content.as_bytes(), dry_run, &mut report)?;
        }
    }

    let mut manifest: HashSet<&str> = HashSet::with_capacity(embedded::BOSS_FILES.len());
    for &(rel, content) in embedded::BOSS_FILES {
        manifest.insert(rel);
        sync_file(kitty_dir, rel, content.as_bytes(), dry_run, &mut report)?;
    }

    if let Some(exe) = bin_path {
        let mut buf = exe.to_string_lossy().into_owned();
        buf.push('\n');
        sync_file(
            kitty_dir,
            BIN_PATH_REL,
            buf.as_bytes(),
            dry_run,
            &mut report,
        )?;
    }

    if !herdr_was_symlink && herdr_dir.is_dir() {
        prune_stale_py(kitty_dir, &herdr_dir, &manifest, dry_run, &mut report)?;
        if !dry_run && (!report.written.is_empty() || !report.pruned.is_empty()) {
            clean_pycache(&herdr_dir)?;
        }
        if !dry_run {
            prune_empty_dirs(&herdr_dir, true)?;
        }
    }

    Ok(report)
}

fn is_symlink(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn sync_file(
    kitty_dir: &Path,
    rel: &str,
    desired: &[u8],
    dry_run: bool,
    report: &mut InstallReport,
) -> io::Result<()> {
    let dest = kitty_dir.join(rel);
    let dest_is_symlink = is_symlink(&dest)?;
    let same = !dest_is_symlink
        && fs::read(&dest)
            .map(|existing| existing == desired)
            .unwrap_or(false);
    if same {
        report.unchanged += 1;
        return Ok(());
    }

    if !dry_run {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if dest_is_symlink {
            fs::remove_file(&dest)?;
        }
        atomic_write(&dest, desired)?;
    }
    report.written.push(rel.to_string());
    Ok(())
}

fn atomic_write(dest: &Path, data: &[u8]) -> io::Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::other("missing parent dir"))?;
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let tmp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        fastrand::u32(..)
    ));
    fs::write(&tmp, data)?;
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn prune_stale_py(
    kitty_dir: &Path,
    dir: &Path,
    manifest: &HashSet<&str>,
    dry_run: bool,
    report: &mut InstallReport,
) -> io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    entries.sort();

    for path in entries {
        let meta = fs::symlink_metadata(&path)?;
        let ftype = meta.file_type();
        if ftype.is_symlink() {
            continue;
        }
        if ftype.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("__pycache__") {
                continue;
            }
            prune_stale_py(kitty_dir, &path, manifest, dry_run, report)?;
        } else if ftype.is_file() && path.extension().and_then(|e| e.to_str()) == Some("py") {
            let rel = path
                .strip_prefix(kitty_dir)
                .map_err(io::Error::other)?
                .to_string_lossy()
                .replace('\\', "/");
            if !manifest.contains(rel.as_str()) {
                if !dry_run {
                    fs::remove_file(&path)?;
                }
                report.pruned.push(rel);
            }
        }
    }
    Ok(())
}

fn clean_pycache(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("__pycache__") {
            fs::remove_dir_all(&path)?;
        } else {
            clean_pycache(&path)?;
        }
    }
    Ok(())
}

fn prune_empty_dirs(dir: &Path, is_root: bool) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            continue;
        }
        prune_empty_dirs(&path, false)?;
    }
    if !is_root && fs::read_dir(dir)?.next().is_none() {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = env::temp_dir().join(format!(
                "kitty-herdr-test-{label}-{}-{}",
                std::process::id(),
                fastrand::u64(..)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn install_is_complete_idempotent_and_preserves_local_conf() {
        let tmp = TempDir::new("idempotent");
        let bin = Path::new("/opt/bin/kitty-herdr");
        let local_conf = tmp.0.join("local.conf");
        let extra_conf = tmp.0.join("conf.d/custom.conf");
        fs::create_dir_all(extra_conf.parent().unwrap()).unwrap();
        fs::write(&local_conf, "font_size 14\n").unwrap();
        fs::write(&extra_conf, "# user extra\n").unwrap();

        let expected = embedded::CONFIG_FILES.len() + embedded::BOSS_FILES.len() + 1;
        let first = install_to(&tmp.0, Some(bin), true, false).unwrap();
        assert_eq!(first.written.len(), expected);
        assert_eq!(first.unchanged, 0);
        assert!(first.pruned.is_empty());
        assert!(tmp.0.join("kitty.conf").is_file());
        assert!(tmp.0.join("conf.d/herdr.conf").is_file());
        assert!(tmp.0.join("conf.d/keybindings.conf").is_file());
        assert!(tmp.0.join("conf.d/mocha.conf").is_file());
        assert!(tmp.0.join("launch_wrapper.py").is_file());
        assert!(tmp.0.join("herdr/hooks.py").is_file());
        assert!(tmp.0.join("herdr/hub/manager.py").is_file());
        assert!(tmp.0.join("herdr/bar/bridge.py").is_file());
        assert_eq!(
            fs::read_to_string(tmp.0.join(BIN_PATH_REL)).unwrap(),
            "/opt/bin/kitty-herdr\n"
        );
        assert_eq!(fs::read_to_string(&local_conf).unwrap(), "font_size 14\n");
        assert_eq!(fs::read_to_string(&extra_conf).unwrap(), "# user extra\n");

        let second = install_to(&tmp.0, Some(bin), true, false).unwrap();
        assert!(second.written.is_empty());
        assert_eq!(second.unchanged, expected);
        assert!(second.pruned.is_empty());
    }

    #[test]
    fn install_no_config_skips_conf_files() {
        let tmp = TempDir::new("no-config");
        let report = install_to(&tmp.0, None, false, false).unwrap();
        assert_eq!(report.written.len(), embedded::BOSS_FILES.len());
        assert!(!tmp.0.join("kitty.conf").exists());
        assert!(!tmp.0.join("conf.d").exists());
        assert!(tmp.0.join("launch_wrapper.py").is_file());
    }

    #[test]
    fn install_prunes_legacy_py_and_cleans_pycache() {
        let tmp = TempDir::new("prune");
        let stale_bar = tmp.0.join("herdr/bar/app.py");
        let stale_sub = tmp.0.join("herdr/legacy/old.py");
        let pycache = tmp.0.join("herdr/__pycache__");
        fs::create_dir_all(stale_bar.parent().unwrap()).unwrap();
        fs::create_dir_all(stale_sub.parent().unwrap()).unwrap();
        fs::create_dir_all(&pycache).unwrap();
        fs::write(&stale_bar, "# legacy").unwrap();
        fs::write(&stale_sub, "# legacy").unwrap();
        fs::write(pycache.join("stale.pyc"), b"pyc").unwrap();

        let dry = install_to(&tmp.0, None, true, true).unwrap();
        assert_eq!(dry.pruned, vec!["herdr/bar/app.py", "herdr/legacy/old.py"]);
        assert!(stale_bar.exists());

        let report = install_to(&tmp.0, None, true, false).unwrap();
        assert_eq!(
            report.pruned,
            vec!["herdr/bar/app.py", "herdr/legacy/old.py"]
        );
        assert!(!stale_bar.exists());
        assert!(!stale_sub.exists());
        assert!(!tmp.0.join("herdr/legacy").exists());
        assert!(!pycache.exists());
        assert!(tmp.0.join("conf.d/herdr.conf").is_file());
    }

    #[test]
    fn install_replaces_symlinks_without_modifying_targets() {
        let tmp = TempDir::new("symlink");
        let src_dir = tmp.0.join("src_checkout");
        let src_herdr = src_dir.join("herdr");
        let src_conf_d = src_dir.join("conf.d");
        let kitty_dir = tmp.0.join("kitty_cfg");
        fs::create_dir_all(&src_herdr).unwrap();
        fs::create_dir_all(&src_conf_d).unwrap();
        fs::create_dir_all(&kitty_dir).unwrap();

        let src_wrapper = src_dir.join("launch_wrapper.py");
        let src_sentinel = src_herdr.join("sentinel.py");
        let src_conf = src_conf_d.join("herdr.conf");
        fs::write(&src_wrapper, "# untouched source wrapper\n").unwrap();
        fs::write(&src_sentinel, "# untouched source sentinel\n").unwrap();
        fs::write(&src_conf, "# untouched source conf\n").unwrap();

        symlink(&src_wrapper, kitty_dir.join("launch_wrapper.py")).unwrap();
        symlink(&src_herdr, kitty_dir.join("herdr")).unwrap();
        symlink(&src_conf_d, kitty_dir.join("conf.d")).unwrap();

        install_to(&kitty_dir, None, true, false).unwrap();

        assert!(!is_symlink(&kitty_dir.join("launch_wrapper.py")).unwrap());
        assert!(!is_symlink(&kitty_dir.join("herdr")).unwrap());
        assert!(!is_symlink(&kitty_dir.join("conf.d")).unwrap());
        assert_eq!(
            fs::read_to_string(&src_wrapper).unwrap(),
            "# untouched source wrapper\n"
        );
        assert!(src_sentinel.is_file());
        assert_eq!(
            fs::read_to_string(&src_conf).unwrap(),
            "# untouched source conf\n"
        );
    }
}
