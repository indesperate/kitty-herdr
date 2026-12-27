# File & Image Transfer (`drop` / `paste`)

Drag-and-drop (`text/uri-list`) and clipboard paste (`Ctrl+V` / `paste_from_clipboard` for files and images) work seamlessly across both local and remote `herdr-core` panes, quoting the resulting full remote path(s) straight into the target terminal once the transfer finishes.

## 1. Transport & Destination Routing Matrix

Transfer routing is decided automatically in `kitty-herdr daemon` (`src/daemon/put.rs`) from the target pane's `herdr-core` machine metadata (`target`, `via`, `network`) and whether the payload is an ephemeral clipboard image (`stage_only` / `unlink_after`) or real file/folder path(s):

| Target Pane | Real Files (`text/uri-list`) | Folders (`text/uri-list`) | Clipboard Images (`image/*`) |
|---|---|---|---|
| **Local pane** *(no remote machine)* | Any size — quotes & pastes existing local full path directly (no copy) | Any size — quotes & pastes existing local full path directly | Written to local temp file (`herdr-drop-*.ext`) and pasted as local full path |
| **Remote SSH machine** *(`!via && !network` with `target`)* | **Any size via raw SSH binary stream** → lands in **pane CWD** | **Any size via `tar` stream over SSH** → lands in **pane CWD** | `<= 8 MiB` via `herdr-core` `terminal.put` (auto-cleaned `hc` staging dir); `> 8 MiB` overflows via SSH → `/tmp/herdr-paste/` |
| **Remote non-SSH machine** *(`via` command or Herdr Network)* | `<= 8 MiB` via `herdr-core` `file.write` → **pane CWD** (falling back to `terminal.put` on older cores); `> 8 MiB` **refused** (*requires SSH machine*) | **Refused** (*folders require an SSH machine*) | `<= 8 MiB` via `herdr-core` `terminal.put` staging; `> 8 MiB` **refused** |

### Why Real Files Land in CWD While Clipboard Images Use Staging

- **Real files & folders** land directly in the target pane's current working directory (resolved from `WindowRegistry::resolve_cwd`, falling back to `herdr-core` cached `cwd` / `terminal.get`, then remote `$HOME`, then `/tmp` if the directory is missing or read-only).
- **Clipboard images** (`image/png`, `image/jpeg`, `image/webp`, etc. when no `text/plain` MIME is present) stay in ephemeral staging (`herdr-core`'s terminal-owned `$HC_STATE/files/<tid>/` for `<= 8 MiB`, or `/tmp/herdr-paste/` with `0700` permissions via SSH if `> 8 MiB`) so pasting screenshots into coding agents never clutters `git status` in a repository.
- **Pasted path format**: Always pastes the POSIX-quoted **full remote path** with a trailing space and never a newline (e.g. `/home/user/work/api/dataset.tar.gz `), wrapped automatically in bracketed paste when the target pane enables it.

## 2. Atomicity, Collision Safety & SSH Multiplexing

### Single & Multiple Files over SSH
- Streams raw local bytes directly into `ssh`'s `stdin` in 64 KiB chunks through a bounded channel (constant ~256 KiB RAM even for multi-GB files, zero base64 inflation, zero 8 MiB cap).
- Uses OpenSSH `ControlMaster=auto` + `ControlPersist=60` inside a private `0700` socket directory (`$XDG_RUNTIME_DIR/kh-ssh` or `/tmp/kh-ssh-<uid>`) with `-T`, `BatchMode=yes`, `ConnectTimeout=15`, and `ServerAliveInterval=15` so repeat drops reuse the warm connection without hanging on interactive prompts.
- Writes into `<dir>/.herdr-part-<hex>` first, checks `got == expected_bytes` after EOF, and atomically publishes via `ln` + `rm` (falling back to `mv` on filesystems without hard links), auto-numbering on collision (`report.pdf` → `report-2.pdf` → `report-3.pdf`, preserving dotfiles like `.env` → `.env-2`).
- Installs `trap cleanup EXIT HUP INT TERM` on the remote shell: if a transfer is cancelled or the network drops mid-stream, `got != expected_bytes` prevents publishing and the `.herdr-part-*` file is deleted immediately.

### Folders over SSH
- Streams `tar -C <local_dir> -cf - .` (with `COPYFILE_DISABLE=1`) through the daemon's byte-counting forwarder into remote `tar -xf - -C <dir>/.herdr-dir-<hex>`.
- Only after `tar -xf -` exits `0` does the remote script move `<stage>` to `<dir>/<dirname>` (or `<dirname>-2` on collision). Premature EOF on abort causes `tar` to exit non-zero and `trap cleanup` removes `.herdr-dir-*`.

### Non-SSH (`via` / Herdr Network) CWD Uploads
- Before calling `herdr-core` `file.write`, the daemon probes `<cwd>/<name>` (`name`, `stem-2.ext`, …) via zero-line `file.read(..., offset=1, limit=0)` so existing files in CWD are never clobbered.
- Falls back cleanly to `terminal.put` if an older `herdr-core` does not implement `file.write`.

## 3. Per-Pane Floating Transfer Status (`kitty-herdr transfer`)

Transfer progress is rendered by a dedicated 2-row (`46×2`) Kitty `--type=float-window` (`src/transfer/mod.rs`) using Kitty's native 1pt rounded chrome (`border-radius=10pt shadow=none`, `opacity=effective_bg_opacity(os_wid)`, `OSC 11` `default_bg` + `--spacing=padding-v=7 --spacing=padding-h=10`) attached directly to the drop target pane (`--next-to=id:<target_wid>`, `focusable=no`, `--keep-focus`), so it causes **zero `SIGWINCH` reflow**, never steals keyboard focus, hides automatically when switching tabs, and closes if the target pane closes.

### Quiet Threshold (Small & Temporary Files)

- **Large real files / folders (`bytes_total > 1 MiB`, non-ephemeral)**: Opens the pane float **immediately** (`0 ms`) with live byte progress, smoothed throughput (`MB/s`), ETA, and a sub-cell `fmt=vg` capsule progress bar (`T::progress_bar_spans`).
- **Small files (`<= 1 MiB`) & clipboard images (`stage_only` / `unlink_after`)**: Stay **completely silent** unless the transfer is still running after **`500 ms`** (`_QUIET_TRANSFER_DELAY = 0.5`). Fast drops and screenshot pastes finish with zero visual flash.
- **Errors & refusals**: Always surface cleanly inside the pane float (even for small/refused drops) for `5.0 s` before auto-closing (falling back to Kitty's `show_error` if the float cannot be opened).

### Cursor-Anchored Placement & Auto-Flip

`compute_transfer_float_spec` (`kitty/herdr/hub/manager.py`) reads the target pane's live cursor `(screen.cursor.x, screen.cursor.y)` and dimensions `(columns, lines)`:

- **Default (below cursor / filename line)**: `anchor=top-left offset=<cx>,<cy + 1>` — sits directly underneath where the path will be pasted.
- **Bottom-prompt auto-flip**: When `cy + 1 + 2 > lines` (e.g. Claude Code / Codex bottom input box or a full scrollback shell), flips cleanly **above** the cursor (`offset=<cx>,max(0, cy - 2)`) so it never covers your input line.
- **Horizontal clamp**: Width adapts to `min(46, max(24, cols - 2))` clamped to pane width, and `x = max(0, min(cx, cols - width))` prevents right-edge clipping.

### Lifecycle, Cancellation & Zero Idle CPU

| Event | Visual State | Auto-Close / Cleanup |
|---|---|---|
| `uploading` / `finalizing` | Native 1pt rounded card (`#3e4b63` border), 3-dot running wave, route pill (`SSH`/`hc`), shimmer capsule progress bar, `% · speed · ETA` (holds at `99% · finalizing` while remote atomic rename finishes) | Stays open while active; `0` idle processes once closed |
| `done` (float already visible) | Static color change to green-tinted 1pt rounded card (`#3e5045`) + `✓` + 100% solid `GREEN` capsule bar (`100% · <size>`); drops straight to `0 FPS` (no separate countdown animation) | Auto-closes after `2.5 s`; left-click or right-click dismisses immediately |
| `cancelled` (click `×` or right-click while uploading) | Static red-tinted 1pt rounded card (`#5a3b4b`) + `Cancelled · partial cleaned` (`0 FPS`); daemon aborts task (`kill_on_drop` kills `ssh`/`tar`, remote `trap` removes `.part`/`.herdr-dir-*`) | Auto-closes after `1.5 s` |
| `error` / refusal | Static red-tinted 1pt rounded card (`#5a3b4b`) + reason text (`0 FPS`) | Auto-closes after `5.0 s`; left-click or right-click dismisses immediately |
| Target pane closed mid-upload | Cancels in-flight daemon upload and closes float immediately | Immediate |

## 4. Click-to-Download (`file://` Hyperlinks — `kitty-herdr remote-file`)

Clicking a remote `file://` hyperlink in a `herdr-core` pane completely replaces Kitty's built-in `remote_file` kitten with our Catppuccin native 1pt rounded floating UI (`src/remote_file/mod.rs`, `kitty/herdr/remote_file.py`) and hybrid daemon backend (`src/daemon/get.rs`).

### Click Flow & Actions

1. **Instant Click-Anchored Popover**: Captures the exact clicked cell via `window.current_mouse_position()` (falling back to cursor), opens a 3-row (`52×3`) focusable `--type=float-window` (`kitty-herdr remote-file`) with native 1pt rounded chrome (`border-radius=10pt shadow=none`, `opacity=effective_bg_opacity(os_wid)`) anchored directly underneath the link (auto-flipping above near the bottom edge), and probes the remote path via `stat_remote` (`O(1)` `stat` for files + 1 s bounded `du` for folders).
2. **Action Set by Remote Kind**:
   - **Remote file**: **`o Open`** (downloads to a private `0700` temp dir `kitty-herdr-open-*`, opens with Kitty's `open_url_with` / OS default app, cleaned up via `boss.atexit.rmtree`) and **`s Save`**.
   - **Remote folder**: **`s Save`** only.
   - Clicking outside the float, clicking `×`, or pressing `Esc` cancels cleanly and restores focus to the terminal pane.
3. **Catppuccin Floating Save Path Prompt (No OS Dialog)**:
   - Pressing `s` (or clicking `Save`) switches the float **in-place** to an editable path input prefilled with `<last-used-dir or ~/Downloads>/<name>` (abbreviated with `~`).
   - Supports full readline-style editing (`Ctrl+A`/`E`/`U`/`W`, bracketed paste), **`Tab` / `Shift+Tab` local filesystem path completion** (longest common prefix + forward/backward candidate cycling), and live collision preview (`Exists → name-2.ext`).
   - Remembers the last chosen directory in `$XDG_CACHE_HOME/kitty-herdr/download-dir.txt`.
4. **Download Progress & Transport**:
   - **SSH machines (`!via && !network`)**:
     - **Files (any size)**: Streams raw bytes via `ssh` (`ControlMaster=auto`) into local `<dir>/.herdr-part-<hex>` (using click-time `expected_size` as a progress hint so growing files succeed) and publishes atomically with collision-safe `-2` naming once `ssh` exits `0`.
     - **Folders (any size)**: Streams remote `COPYFILE_DISABLE=1 tar -C "$p" -cf - .` through the daemon byte counter into local `tar -C <dir>/.herdr-dir-<hex> -xf -`, moving atomically into place (collision-safe `-2`) only after both `ssh` and `tar` exit `0`.
   - **Non-SSH machines (`via` / Herdr Network)**:
     - **Files `<= 8 MiB`**: Downloaded as raw binary via `herdr-core` `machine.exec` (`cat` with explicit `8 MiB` + `truncated` guards).
     - **Files `> 8 MiB` and folders**: Refused cleanly right inside the action card (*requires SSH machine*).
   - **Progress UI**: Reuses the exact same non-focusable `48×4` `kitty-herdr transfer` float anchored at the click cell (`Open` stays quiet under `1 MiB` / `500 ms`; `Save` opens immediately and settles to static `GREEN` `100% · <size>` for `2.5 s`). Clicking `×` or right-clicking cancels `ssh`/`tar` immediately and removes `.herdr-part-*` / `.herdr-dir-*`.

## 5. Wire Protocol

- **Daemon → Boss (`NDJSON`)**: `{"event":"transfer_progress","req_id":...,"phase":"uploading"|"downloading"|"finalizing","label":...,"route":"ssh"|"hc","dest":...,"ephemeral":bool,"bytes_sent":u64,"bytes_total":u64,"speed_bps":u64,"files_done":usize,"files_total":usize}` (throttled to ~10 Hz plus immediate start/item/finalizing edges).
- **Boss → `kitty-herdr transfer` (`DCS @kitty-cmd`)**: `{"herdr":"transfer", ...}` (`BossMessage::Transfer(TransferMessage)`). Transient `float-window`s (`transfer` and `remote-file`) are closed directly via `boss.mark_window_for_close` (only persistent `float-os-window`s `hub` and `toast` receive `{"herdr":"hidden"}`).
- **`kitty-herdr transfer` → Boss (`OSC 1337 SetUserVar=hc_act`)**: `transfer_ready`, `cancel_transfer`, `dismiss_transfer`.
- **Boss → `kitty-herdr remote-file` (`DCS @kitty-cmd`)**: `{"herdr":"remote_file", ...}` (`BossMessage::RemoteFile(RemoteFileMessage)`).
- **`kitty-herdr remote-file` → Boss (`OSC 1337 SetUserVar=hc_act`)**: `remote_file_ready`, `remote_file_open`, `remote_file_save`, `remote_file_cancel`.
- **Boss → Daemon (`NDJSON`)**: `put_files` (`addr`, `paths`, `cwd`, `unlink_after`, `stage_only`), `stat_remote` (`machine`, `path`), `get_file` (`machine`, `path`, `dest`, `open_temp`, `expected_kind`, `expected_size`), and `cancel` (`target_id`).
