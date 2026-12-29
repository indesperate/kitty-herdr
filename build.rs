use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_ext_files(base: &Path, dir: &Path, ext: &str, out: &mut Vec<String>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        if path.is_dir() {
            collect_ext_files(base, &path, ext, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            println!("cargo:rerun-if-changed={}", path.display());
            let rel = path
                .strip_prefix(base)
                .expect("path under kitty dir")
                .to_str()
                .expect("utf-8 relative path")
                .replace('\\', "/");
            out.push(rel);
        }
    }
}

fn write_table(code: &mut String, const_name: &str, files: &[String]) {
    writeln!(code, "pub(super) const {const_name}: &[(&str, &str)] = &[").unwrap();
    for rel in files {
        writeln!(
            code,
            "    ({rel:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/kitty/{rel}\"))),"
        )
        .unwrap();
    }
    code.push_str("];\n\n");
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let kitty_dir = manifest_dir.join("kitty");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    println!("cargo:rerun-if-changed={}", kitty_dir.display());

    let mut boss_files = Vec::new();
    let launch_wrapper = kitty_dir.join("launch_wrapper.py");
    assert!(
        launch_wrapper.is_file(),
        "missing {}",
        launch_wrapper.display()
    );
    println!("cargo:rerun-if-changed={}", launch_wrapper.display());
    boss_files.push("launch_wrapper.py".to_string());

    let herdr_dir = kitty_dir.join("herdr");
    assert!(herdr_dir.is_dir(), "missing {}", herdr_dir.display());
    collect_ext_files(&kitty_dir, &herdr_dir, "py", &mut boss_files);
    boss_files.sort();

    let mut config_files = Vec::new();
    let kitty_conf = kitty_dir.join("kitty.conf");
    assert!(kitty_conf.is_file(), "missing {}", kitty_conf.display());
    println!("cargo:rerun-if-changed={}", kitty_conf.display());
    config_files.push("kitty.conf".to_string());

    let conf_d = kitty_dir.join("conf.d");
    assert!(conf_d.is_dir(), "missing {}", conf_d.display());
    collect_ext_files(&kitty_dir, &conf_d, "conf", &mut config_files);
    config_files.sort();

    let mut code = String::new();
    write_table(&mut code, "BOSS_FILES", &boss_files);
    write_table(&mut code, "CONFIG_FILES", &config_files);

    fs::write(out_dir.join("embedded_kitty.rs"), code).expect("write embedded_kitty.rs");
}
