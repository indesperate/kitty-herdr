use crate::daemon::store::LABEL_KITTY_SESSION;
use crate::daemon::transport::{
    PROTOCOL_GENERATION, find_hc_binary, parse_rpc_error, resolve_socket_path,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use clap::Args;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACH_HISTORY: &str = "2000";
const SHELL_BIN_NAMES: [&str; 6] = ["sh", "bash", "zsh", "fish", "dash", "ash"];
const WRAPPER_BIN_NAMES: [&str; 5] = [
    "hc",
    "herdr-core",
    "herdr-hc-wrap",
    "herdr-hc-task",
    "herdr-hc-peek",
];

#[derive(Debug, Clone, Args)]
pub struct LaunchPaneArgs {
    /// Target herdr-core machine name.
    #[arg(long, value_name = "MACHINE")]
    pub machine: String,
    /// Kitty session name (without machine prefix).
    #[arg(long, value_name = "SESSION")]
    pub session: String,
    /// Initial working directory on the remote machine.
    #[arg(long, value_name = "CWD")]
    pub cwd: Option<String>,
    /// Initial terminal columns.
    #[arg(long, value_name = "COLS")]
    pub cols: Option<u16>,
    /// Initial terminal rows.
    #[arg(long, value_name = "ROWS")]
    pub rows: Option<u16>,
    /// Keep terminal alive when the process exits.
    #[arg(long)]
    pub keep: bool,
    /// Launch the remote default shell (implies --keep and ignores Kitty-appended local shell argv).
    #[arg(long)]
    pub default_shell: bool,
    /// Override herdr-core Unix socket path.
    #[arg(long, value_name = "PATH")]
    pub socket: Option<PathBuf>,
    /// Optional command argv to run instead of the remote default shell.
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGV"
    )]
    pub argv: Vec<String>,
}

pub fn build_terminal_run_params(
    args: &LaunchPaneArgs,
    fallback_size: Option<(u16, u16)>,
) -> Value {
    let effective_keep = args.keep || args.default_shell;
    let effective_argv: &[String] = if args.default_shell { &[] } else { &args.argv };
    let size = match (args.cols, args.rows) {
        (Some(c), Some(r)) if c > 0 && r > 0 => json!({"cols": c, "rows": r}),
        _ => match fallback_size {
            Some((c, r)) if c > 0 && r > 0 => json!({"cols": c, "rows": r}),
            _ => Value::Null,
        },
    };
    json!({
        "no_parent": true,
        "keep": effective_keep,
        "rm": true,
        "on": args.machine,
        "argv": effective_argv,
        "line": Value::Null,
        "cwd": args.cwd,
        "env": {},
        "labels": { LABEL_KITTY_SESSION: args.session },
        "size": size,
    })
}

fn collapse_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn argv_program_title(argv: &[String]) -> Option<String> {
    let parts: Vec<&str> = argv
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let first = *parts.first()?;
    let base = Path::new(first)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first)
        .trim_start_matches('-');
    if base.is_empty() {
        return None;
    }
    if SHELL_BIN_NAMES.contains(&base) && parts.len() >= 3 && matches!(parts[1], "-c" | "-lc") {
        let cmd = collapse_ws(parts[2]);
        if !cmd.is_empty() {
            let truncated: String = cmd.chars().take(40).collect();
            return Some(truncated);
        }
    }
    if WRAPPER_BIN_NAMES.contains(&base) {
        return None;
    }
    Some(base.to_owned())
}

fn json_argv(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn extract_initial_title(
    term: &Value,
    fallback_argv: &[String],
    machine: &str,
    session: &str,
) -> String {
    if let Some(title) = term.get("title").and_then(Value::as_str) {
        let clean = collapse_ws(title);
        if !clean.is_empty() {
            return clean;
        }
    }
    let fg_argv = json_argv(term.get("foreground").and_then(|fg| fg.get("argv")));
    if let Some(t) = argv_program_title(&fg_argv) {
        return t;
    }
    let root_argv = json_argv(term.get("argv"));
    if let Some(t) = argv_program_title(&root_argv) {
        return t;
    }
    if let Some(t) = argv_program_title(fallback_argv) {
        return t;
    }
    if machine.is_empty() {
        session.to_owned()
    } else {
        format!("{machine}:{session}")
    }
}

/// Format Kitty `OSC 1337 SetUserVar` (`hc_id`, `hc_session`) and `OSC 0` title sequences.
pub fn format_pane_osc(address: &str, machine: &str, session: &str, title: &str) -> String {
    let session_display = if machine.is_empty() {
        session.to_owned()
    } else {
        format!("{machine}:{session}")
    };
    let id_b64 = B64.encode(address.as_bytes());
    let sess_b64 = B64.encode(session_display.as_bytes());
    let clean_title: String = title.chars().filter(|c| !c.is_control()).collect();

    let mut out = format!(
        "\x1b]1337;SetUserVar=hc_id={id_b64}\x07\x1b]1337;SetUserVar=hc_session={sess_b64}\x07"
    );
    if !clean_title.is_empty() {
        out.push_str(&format!("\x1b]0;{clean_title}\x07"));
    }
    out
}

fn send_line_rpc(
    reader: &mut BufReader<UnixStream>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let mut payload = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .map_err(|e| format!("failed to encode {method}: {e}"))?;
    payload.push(b'\n');

    {
        let stream = reader.get_mut();
        stream
            .write_all(&payload)
            .and_then(|()| stream.flush())
            .map_err(|e| format!("herdr-core write failed ({method}): {e}"))?;
    }

    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("herdr-core read failed ({method}): {e}"))?;
    if n == 0 {
        return Err(format!("herdr-core closed connection during {method}"));
    }
    let resp: Value = serde_json::from_str(line.trim_end())
        .map_err(|e| format!("invalid JSON-RPC response for {method}: {e}"))?;
    if let Some(err) = resp.get("error") {
        return Err(parse_rpc_error(err).display_message());
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

pub fn create_remote_terminal(
    sock_path: &Path,
    args: &LaunchPaneArgs,
    fallback_size: Option<(u16, u16)>,
) -> Result<(String, String), String> {
    let stream = UnixStream::connect(sock_path).map_err(|e| {
        format!(
            "could not connect to herdr-core ({}): {e}",
            sock_path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(RPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(RPC_TIMEOUT));
    let mut reader = BufReader::new(stream);

    let hello = send_line_rpc(
        &mut reader,
        0,
        "hello",
        json!({"generation": PROTOCOL_GENERATION}),
    )?;
    let generation = hello.get("generation").and_then(Value::as_u64);
    if generation != Some(PROTOCOL_GENERATION) {
        return Err(format!(
            "unsupported herdr-core protocol generation {generation:?} (expected {PROTOCOL_GENERATION})"
        ));
    }

    let params = build_terminal_run_params(args, fallback_size);
    let created = send_line_rpc(&mut reader, 1, "terminal.run", params)?;
    let address = created
        .get("address")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "herdr-core terminal.run returned no terminal address".to_owned())?
        .to_owned();

    let fallback_argv: &[String] = if args.default_shell { &[] } else { &args.argv };
    let title = extract_initial_title(&created, fallback_argv, &args.machine, &args.session);
    Ok((address, title))
}

fn try_launch(args: &LaunchPaneArgs) -> Result<(), String> {
    let hc_bin = find_hc_binary()
        .ok_or_else(|| "could not find `hc` or `herdr-core` in PATH or ~/.local/bin".to_owned())?;
    let sock_path = match &args.socket {
        Some(p) => p.clone(),
        None => resolve_socket_path()?,
    };
    let fallback_size = crossterm::terminal::size()
        .ok()
        .filter(|&(c, r)| c > 0 && r > 0);
    let (address, title) = create_remote_terminal(&sock_path, args, fallback_size)?;

    let osc = format_pane_osc(&address, &args.machine, &args.session, &title);
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(osc.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("failed to write pane metadata OSC: {e}"))?;
    drop(stdout);

    let err = Command::new(&hc_bin)
        .args(["attach", "--history", ATTACH_HISTORY, &address])
        .exec();
    Err(format!("failed to exec {}: {err}", hc_bin.display()))
}

pub fn run(args: LaunchPaneArgs) -> io::Result<()> {
    match try_launch(&args) {
        Ok(()) => Ok(()),
        Err(msg) => {
            let mut stderr = io::stderr().lock();
            let _ = writeln!(
                stderr,
                "\x1b[31mherdr-core launch-pane failed:\x1b[0m {msg}"
            );
            if io::stdin().is_terminal() {
                let _ = write!(stderr, "\nPress Enter to close...");
                let _ = stderr.flush();
                drop(stderr);
                let mut line = String::new();
                let _ = io::stdin().read_line(&mut line);
            } else {
                let _ = stderr.flush();
                drop(stderr);
                std::thread::sleep(Duration::from_secs(5));
            }
            Err(io::Error::other(msg))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use tempfile::tempdir;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: LaunchPaneArgs,
    }

    #[test]
    fn parses_cli_flags_default_shell_and_trailing_argv_with_hyphens() {
        // Default shell with Kitty-appended local shell flags after `--`
        let parsed = TestCli::try_parse_from([
            "launch-pane",
            "--machine",
            "vps",
            "--session",
            "dev",
            "--cwd",
            "/srv/app",
            "--cols",
            "120",
            "--rows",
            "40",
            "--default-shell",
            "--",
            "/usr/bin/login",
            "-f",
            "alice",
        ])
        .unwrap()
        .args;
        assert_eq!(parsed.machine, "vps");
        assert_eq!(parsed.session, "dev");
        assert_eq!(parsed.cwd.as_deref(), Some("/srv/app"));
        assert_eq!(parsed.cols, Some(120));
        assert_eq!(parsed.rows, Some(40));
        assert!(parsed.default_shell);
        let params = build_terminal_run_params(&parsed, None);
        assert_eq!(params["keep"], true);
        assert_eq!(params["argv"], json!([]));
        assert_eq!(params["size"], json!({"cols": 120, "rows": 40}));
        assert_eq!(params["labels"]["kitty_session"], "dev");
        assert_eq!(params["on"], "vps");
        assert_eq!(params["no_parent"], true);
        assert_eq!(params["rm"], true);

        // Custom command with hyphen flags after `--`
        let custom = TestCli::try_parse_from([
            "launch-pane",
            "--machine",
            "gpu",
            "--session",
            "train",
            "--keep",
            "--",
            "nvim",
            "-u",
            "NONE",
            "main.rs",
        ])
        .unwrap()
        .args;
        let cparams = build_terminal_run_params(&custom, Some((80, 24)));
        assert_eq!(cparams["keep"], true);
        assert_eq!(cparams["argv"], json!(["nvim", "-u", "NONE", "main.rs"]));
        assert_eq!(cparams["size"], json!({"cols": 80, "rows": 24}));
    }

    #[test]
    fn encodes_osc_1337_user_vars_and_sanitized_osc_0_title() {
        let osc = format_pane_osc("vps/t42", "vps", "dev", "nvim\x07\x1b main.rs");
        let expected_id = B64.encode("vps/t42");
        let expected_sess = B64.encode("vps:dev");
        assert!(osc.contains(&format!("\x1b]1337;SetUserVar=hc_id={expected_id}\x07")));
        assert!(osc.contains(&format!(
            "\x1b]1337;SetUserVar=hc_session={expected_sess}\x07"
        )));
        // Control chars stripped from OSC 0 title so framing cannot be broken.
        assert!(osc.ends_with("\x1b]0;nvim main.rs\x07"));
        // hc_id must precede hc_session so Boss sees hc_id when on_set_user_var fires for hc_session.
        let id_pos = osc.find("hc_id=").unwrap();
        let sess_pos = osc.find("hc_session=").unwrap();
        assert!(id_pos < sess_pos);
    }

    #[test]
    fn creates_remote_terminal_over_plain_jsonrpc_unix_socket() {
        let td = tempdir().unwrap();
        let sock = td.path().join("hc.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let srv = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);

            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(hello["method"], "hello");
            reader
                .get_mut()
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"generation\":1}}\n")
                .unwrap();

            line.clear();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], "terminal.run");
            assert_eq!(req["params"]["on"], "vps");
            assert_eq!(req["params"]["labels"]["kitty_session"], "dev");
            assert_eq!(req["params"]["cwd"], "/srv/app");
            assert_eq!(req["params"]["argv"], json!(["htop"]));
            assert_eq!(req["params"]["keep"], false);
            assert_eq!(req["params"]["rm"], true);
            assert_eq!(req["params"]["no_parent"], true);

            let reply = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "address": "vps/t7",
                    "argv": ["htop"],
                    "title": ""
                }
            });
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            reader.get_mut().write_all(&out).unwrap();
        });

        let args = LaunchPaneArgs {
            machine: "vps".to_owned(),
            session: "dev".to_owned(),
            cwd: Some("/srv/app".to_owned()),
            cols: Some(100),
            rows: Some(30),
            keep: false,
            default_shell: false,
            socket: Some(sock.clone()),
            argv: vec!["htop".to_owned()],
        };
        let (addr, title) = create_remote_terminal(&sock, &args, None).unwrap();
        assert_eq!(addr, "vps/t7");
        assert_eq!(title, "htop");
        srv.join().unwrap();
    }
}
