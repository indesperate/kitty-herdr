# kitty-herdr

Kitty terminal integration and native Rust Hub / Dock Bar TUI for [`herdr-core`](https://github.com/herdrdev/herdr-core) (`hc`).

## Architecture (Phased)

- **Native Rust UI & installer binary (`src/`, `kitty-herdr`)** — single compiled binary built on `ratatui`, `crossterm`, `vte`, and `tui-input`, embedding the Kitty Boss integration files so one install keeps the UI binary and Boss package in lockstep.
  - `kitty-herdr bar` — 1-row `os-window-dock` session, tab, and status bar.
  - `kitty-herdr hub [--view inbox|tree]` — floating 3-column Hub overlay (machine rail, sessions/programs, split-pane tiles, prompt/confirm bars).
  - `kitty-herdr install [--kitty-dir DIR] [--with-conf] [--dry-run]` — installs the embedded `launch_wrapper.py` and `herdr/` package into `$XDG_CONFIG_HOME/kitty` (or `~/.config/kitty`), records the installed binary path in `herdr/_bin_path`, and prunes stale `.py` files.
  - Speaks Kitty's in-band PTY protocol directly with Boss (`DCS @kitty-cmd{...}\x1b\\` in, `OSC 1337;SetUserVar=hc_act=<b64>\x07` out), sleeping at 0% CPU in `poll()` when idle.
- **Kitty Boss engine (`kitty/`)** — Kitty's in-process watcher & `launch_wrapper.py` owning the single framed `herdr-core` socket, layout snapshots, stream-drop recovery, and Kitty window/float lifecycle. *(Planned Phase 2: port the engine to a single Rust daemon behind a minimal Boss socket shim.)*

## Requirements

- Kitty >= 0.51 (with `launch_wrapper.py`, `os-window-dock`, and `float-os-window` support)
- [`herdr-core`](https://github.com/herdrdev/herdr-core) (`hc`) on `PATH` or in `~/.local/bin`
- Rust toolchain (`cargo`)

## Install

### With `mise` (recommended)

Add to your global `mise` `config.toml`:

```toml
[tools]
"cargo:https://github.com/indesperate/kitty-herdr" = { version = "latest", os = ["linux"], postinstall = "kitty-herdr install" }
```

Then install or upgrade:

```sh
mise install
# Pull and rebuild the latest commit on main:
mise install --force cargo:https://github.com/indesperate/kitty-herdr
```

If you don't manage `conf.d/herdr.conf` via dotfiles, run `kitty-herdr install --with-conf` once to install the sample Kitty config as well.

### From a local checkout

```sh
./install.sh
```

This builds `target/release/kitty-herdr`, installs it to `~/.local/bin/kitty-herdr`, and runs `kitty-herdr install` (forwarding any extra flags such as `--with-conf` or `--dry-run`).

For live Python iteration directly against a git checkout, symlink `launch_wrapper.py` instead (its `realpath` resolution loads `kitty/herdr/` from the repo):

```sh
ln -sfn "$PWD/kitty/launch_wrapper.py" ~/.config/kitty/launch_wrapper.py
```

## Development & Tests

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
python3 tests/pty_roundtrip.py
```
