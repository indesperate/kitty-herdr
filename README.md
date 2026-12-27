# kitty-herdr

Kitty terminal integration and native Rust Hub / Dock Bar / Toast TUI for [`herdr-core`](https://github.com/herdrdev/herdr-core) (`hc`).

## Architecture

- **Native Rust binary (`src/`, `kitty-herdr`)** — single compiled binary built on `ratatui`, `crossterm`, `vte`, `tui-input`, and `nucleo-matcher`, embedding the full Kitty config (`kitty.conf`, `conf.d/*.conf`) and Boss adapter so one install keeps everything in lockstep.
  - `kitty-herdr bar` — 2-row `os-window-dock` session, tab, and status bar (browser-style attached tabs via custom `fmt=vg` vector caps, 3-dot running wave indicators, unified donut progress rings, and split-map glyphs).
  - `kitty-herdr hub [--view sessions|search|activity]` — three floating surfaces sharing a single pre-warmed Kitty `float-os-window`: compact `66×26` **Session Switcher** (`alt+k`, machine-grouped fuzzy jump + inline `host:name` session creation + `alt+h` hidden toggle), compact `66×26` **Activity** (`alt+.`, status-grouped alerts across all machines), and full 3-pane **Sessions Hub** (`ctrl+.`, Host Bar tabs, full-height Sessions cards, scrollable 2D split-pane tiles, live ANSI Peek, and centered floating prompt/confirm modals), all supporting native Kitty `--type=overlay` Peek (`p` in Hub, `ctrl+o` or right-click in compact floats).
  - `kitty-herdr toast` — bottom-right `48×4` Style A glass-rim floating attention notify card (`blocked` / `error` `10 s`, `done` `6 s`) that never steals focus, pauses its countdown on hover (`2 s` minimum grace on mouse-leave), and supports click-to-jump plus clickable `×` / right-click-to-dismiss at 0% idle CPU.
  - `kitty-herdr transfer` — transient cursor/click-anchored `48×4` per-pane `--type=float-window` Style A glass-rim progress card for remote file/folder uploads and downloads (streaming over SSH for arbitrary-size files & folders, keeping clipboard images in staging, quiet for fast/small drops, static green completion state, clickable `×` to cancel — see [`docs/TRANSFER.md`](docs/TRANSFER.md)).
  - `kitty-herdr remote-file` — transient focusable click-anchored `54×5` per-pane `--type=float-window` Style A glass-rim action card & Tab-completing save-path prompt replacing Kitty's built-in `remote_file` kitten (`Open`/`Save` for remote files, `Save` for remote folders, zero OS dialogs).
  - `kitty-herdr launch-pane` — creates a remote terminal in the child PTY over a one-shot connection, then execs `hc attach` without blocking Kitty’s GUI thread.
  - `kitty-herdr daemon` — Boss sidecar owning the long-lived framed `herdr-core` Unix socket (Tokio event loop, credit flow control, reconnect/auto-start), event tracking, `kitty-sessions` CAS document store, detached snapshot cache, attention routing (`next_attention`), hybrid SSH/`herdr-core` uploads & downloads, and `StatusSnapshot` builder (sharing wire types directly with `hub`, `bar`, `toast`, `transfer`, and `remote-file`).
  - `kitty-herdr install [--kitty-dir DIR] [--no-config] [--dry-run]` — installs the embedded `kitty.conf`, `conf.d/*.conf`, `launch_wrapper.py`, and `herdr/` package into `$XDG_CONFIG_HOME/kitty` (or `~/.config/kitty`), records the installed binary path in `herdr/_bin_path`, prunes stale `.py` files under `herdr/`, and leaves machine-local files such as `local.conf` untouched.
  - Hub, Bar, Toast, Transfer, and RemoteFile speak Kitty's in-band PTY protocol directly with Boss (`DCS @kitty-cmd{...}\x1b\\` in, `OSC 1337;SetUserVar=hc_act=<b64>\x07` out), sleeping at 0% CPU in `poll()` when idle.
- **Kitty config & thin Boss adapter (`kitty/`)** — declarative Kitty config (`kitty.conf`, `conf.d/{herdr,keybindings,mocha}.conf`) plus Kitty's in-process watcher & `launch_wrapper.py` handling Kitty-only APIs (window/float/dock lifecycle, event-driven split-layout persistence & restore, native overlay Peek & float Toast/Transfer/RemoteFile, `prefix_for_launch`, and NDJSON pipe bridge to `kitty-herdr daemon`).

### Rust / Python boundary

Rust owns session naming, labels, terminal creation, layout planning, and remote file/folder transfer streaming (SSH + `herdr-core`). The daemon and Hub share session rules in `src/session.rs`; the daemon and `launch-pane` build the same `terminal.run` request in `src/daemon/terminal.rs`. Python captures Kitty windows and applies the daemon's normalized plans in `kitty/herdr/layout.py`. File uploads return full remote paths (`kitty/herdr/drop.py`); clicked remote `file://` links open `kitty-herdr remote-file` and stream downloads via `kitty/herdr/remote_file.py`.

The daemon's NDJSON and the UI's DCS/OSC messages are private to the embedded adapter. Rebuild and install the binary and adapter together after protocol changes. When using a symlinked adapter, set `KITTY_HERDR_BIN` to the matching checkout's binary.

### UI code map

- **Bar:** `kitty/herdr/bar/bridge.py` reads Kitty layout groups, OSC 7501 records, and progress. Split leaves use **group IDs**, not window IDs. `src/bar/tab.rs` prepares each tab once, `src/bar/ui.rs` fits it to the strip and records hit regions, and `src/bar/mod.rs` handles input and drag reconciliation.
- **Hub:** `src/hub/state/` (`mod.rs`, `input.rs`, `search.rs`, `activity.rs`, `mouse.rs`) owns selection, keyboard/mouse input, and tri-surface transitions. `pending.rs` reconciles optimistic changes with snapshots and replies. `search.rs` implements machine-grouped multi-token field-scoped fuzzy matching (`nucleo-matcher`) with inline `host:name` creation and smart session vs deep-pane deduplication; `activity.rs` builds status-grouped activity feeds (see [`docs/SEARCH.md`](docs/SEARCH.md)). `tiles.rs` plans pane geometry and scroll stops for drawing, navigation, and inspection. `ui/` (`mod.rs`, `card.rs`, `chrome.rs`, `palette.rs`, `left.rs`, `search.rs`, `activity.rs`, `inspector.rs`, `overlays.rs`) dispatches the three surfaces and renders shared 3-row rounded card chrome, host/action bars, compact float input/scroll layout, full-height Sessions, compact Session Switcher, compact Activity float, Peek inspector, and modals (see [`docs/UI_DESIGN.md`](docs/UI_DESIGN.md)).

## Keybindings (`conf.d/herdr.conf`)

- `alt+k` — toggle compact floating **Session Switcher** (fuzzy jump, inline `host:name` create, `alt+h` hidden toggle, `ctrl+o` peek)
- `alt+.` — toggle compact floating **Activity** feed (status-grouped alerts across all machines, live filter, `ctrl+o` peek)
- `ctrl+.` — toggle full 3-pane **Sessions Hub** (Host Bar, Sessions, 2D split Panes, live ANSI Peek)
- `ctrl+a>o` / `ctrl+;` — jump to highest-priority unseen attention terminal
- `ctrl+a>d` — detach current session OS window (terminals keep running in `herdr-core`)
- `ctrl+\` — close overlay Peek window and return to Hub / float (when focused on Peek)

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

Put machine-local overrides (such as `font_size` or `background_opacity`) in `~/.config/kitty/local.conf` — `kitty.conf` loads it via `globinclude local.conf` and `kitty-herdr install` never touches it. Pass `--no-config` to `kitty-herdr install` if you want to manage `kitty.conf` and `conf.d/` separately.

### From a local checkout

```sh
./install.sh
```

This builds `target/release/kitty-herdr`, installs `kitty-herdr` to `~/.local/bin/`, and runs `kitty-herdr install` (forwarding any extra flags such as `--no-config` or `--dry-run`).

For live Python iteration directly against a git checkout, symlink `launch_wrapper.py` instead (its `realpath` resolution loads `kitty/herdr/` from the repo):

```sh
ln -sfn "$PWD/kitty/launch_wrapper.py" ~/.config/kitty/launch_wrapper.py
```

## Development & Tests

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo build
python3 -m unittest discover -s tests
python3 tests/pty_roundtrip.py
python3 tests/daemon_roundtrip.py
```

## License

kitty-herdr uses the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE).
The bundled [Catppuccin Mocha theme](kitty/conf.d/mocha.conf) retains its MIT license.
