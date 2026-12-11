# kitty-herdr

Kitty terminal integration and native Rust Hub / Dock Bar TUI for [`herdr-core`](https://github.com/herdrdev/herdr-core) (`hc`).

## Architecture (Phased)

- **Native Rust UI binary (`src/`, `kitty-herdr`)** — replaces the per-OS-window Python kittens (`bar/app.py` and `hub/status.py`) with a single compiled binary built on `ratatui`, `crossterm`, `vte`, and `tui-input`.
  - `kitty-herdr bar` — 1-row `os-window-dock` session, tab, and status bar.
  - `kitty-herdr hub [--view inbox|tree]` — floating 3-column Hub overlay (machine rail, sessions/programs, split-pane tiles, prompt/confirm bars).
  - Speaks Kitty's in-band PTY protocol directly with Boss (`DCS @kitty-cmd{...}\x1b\\` in, `OSC 1337;SetUserVar=hc_act=<b64>\x07` out), sleeping at 0% CPU in `poll()` when idle.
- **Kitty Boss engine (`kitty/`)** — Kitty's in-process watcher & `launch_wrapper.py` owning the single framed `herdr-core` socket, layout snapshots, stream-drop recovery, and Kitty window/float lifecycle. *(Planned Phase 2: port the engine to a single Rust daemon behind a minimal Boss socket shim.)*

## Requirements

- Kitty >= 0.51 (with `launch_wrapper.py`, `os-window-dock`, and `float-os-window` support)
- [`herdr-core`](https://github.com/herdrdev/herdr-core) (`hc`) on `PATH` or in `~/.local/bin`
- Rust toolchain (`cargo`)

## Quick Install

```sh
./install.sh
```

This builds `target/release/kitty-herdr` and installs it to `~/.local/bin/kitty-herdr`.

To wire Kitty to this checkout without modifying your dotfiles permanently, symlink into `~/.config/kitty`:

```sh
ln -sfn "$PWD/kitty/launch_wrapper.py" ~/.config/kitty/launch_wrapper.py
ln -sfn "$PWD/kitty/herdr.conf" ~/.config/kitty/conf.d/herdr.conf
```

(`launch_wrapper.py` resolves its own `realpath`, so symlinking it automatically loads `kitty/herdr/` from this repo. [`find_ui_binary`](kitty/herdr/hub/manager.py) checks `$KITTY_HERDR_BIN`, `PATH`, `~/.local/bin/kitty-herdr`, `~/.cargo/bin/kitty-herdr`, and repo-local `target/release/kitty-herdr` / `target/debug/kitty-herdr`.)

## Development & Tests

```sh
cargo test
cargo clippy --all-targets
cargo build --release
```
