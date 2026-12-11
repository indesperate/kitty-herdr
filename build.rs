use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_py_files(base: &Path, dir: &Path, out: &mut Vec<String>) {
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
            collect_py_files(base, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("py") {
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

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let kitty_dir = manifest_dir.join("kitty");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    println!("cargo:rerun-if-changed={}", kitty_dir.display());
    let conf_path = kitty_dir.join("herdr.conf");
    println!("cargo:rerun-if-changed={}", conf_path.display());

    let mut files = Vec::new();
    let launch_wrapper = kitty_dir.join("launch_wrapper.py");
    assert!(
        launch_wrapper.is_file(),
        "missing {}",
        launch_wrapper.display()
    );
    println!("cargo:rerun-if-changed={}", launch_wrapper.display());
    files.push("launch_wrapper.py".to_string());

    let herdr_dir = kitty_dir.join("herdr");
    assert!(herdr_dir.is_dir(), "missing {}", herdr_dir.display());
    collect_py_files(&kitty_dir, &herdr_dir, &mut files);
    files.sort();

    let mut code = String::from("pub const BOSS_FILES: &[(&str, &str)] = &[\n");
    for rel in &files {
        writeln!(
            code,
            "    ({rel:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/kitty/{rel}\"))),"
        )
        .unwrap();
    }
    code.push_str("];\n\n");
    code.push_str(
        "pub const HERDR_CONF: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/kitty/herdr.conf\"));\n",
    );

    fs::write(out_dir.join("embedded_kitty.rs"), code).expect("write embedded_kitty.rs");
}
