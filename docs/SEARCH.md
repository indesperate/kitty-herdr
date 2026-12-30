# Compact Session Switcher & Activity Floats

`kitty-herdr` provides three dedicated floating surfaces hosted inside a single pre-warmed Kitty `float-os-window` (`0 ms` input latency, zero extra background TUI processes):

| Shortcut | CLI View | Float Spec | Purpose |
|---|---|---|---|
| `Alt+K` | `--view search` | `size=66x26 anchor=center` | Compact **Session Switcher** — fuzzy jump, inline `host:name` session creation, hidden toggle, and `Ctrl+O` interactive Peek |
| `Alt+.` | `--view activity` | `size=66x26 anchor=center` | Compact **Activity** — status-grouped alerts (`Error → Blocked → Working → Done`, unseen `Done` only) across all machines with live fuzzy filter and `Ctrl+O` Peek |
| `Ctrl+.` | `--view sessions` (default) | `size=80%x65% anchor=center` | Full 3-pane **Sessions Hub** — Host Bar tabs, full-height Sessions cards, proportional 2D split-layout Panes tiles, and live scrollable Peek |

All three surfaces share Kitty's unified native 1pt rounded Crust float chrome (`border-style=solid border-width=1pt border-radius=10pt border-color=#45475a border-active-color=#45475a shadow=none`, `--color=background=#11111b` + startup `OSC 11`, `--spacing=padding-v=6 --spacing=padding-h=10`), live view-switching (pressing another surface's shortcut resizes and swaps the float in place; pressing the active surface's shortcut closes it), silent `Ctrl+N`/`Ctrl+P` navigation, and zero live preview polling while in compact floats (`HubAction::Inspect { window_id: None }`).

## 1. Compact Session Switcher (`Alt+K`)

Unboxed single-column float (`66×26`) sitting directly inside the native 1pt rounded Crust shell (zero outer TUI wireframe box), using the same 3-row rounded glass-rim cards (`draw_rounded_card_clipped`, neutral `SURFACE0` focused fill + exclusive `CYAN` left rail) as the Sessions Hub, with no side Peek split and no destructive delete actions:

- **Top header row (`Row 0`)**: Clean unboxed `draw_header_row` with Rex 5:4 Session capsule (`ICON_REX_SESSION_LOCAL` / `ICON_REX_SESSION_REMOTE`) + bold `TEXT` `sessions` on the left; clickable `👻 N` hidden-daemon indicator (when hidden sessions exist) and `↑`/`↓` scroll hints (when overflowing) on the right.
- **Input card**: 3-row rounded `SURFACE0` filter card (`filter or create (host:name)…`, inset 1 cell horizontally) with search glyph (`OV1` idle / `CYAN` active) and clickable `×` clear button.
- **Machine-grouped Hub cards**: Groups results by machine (`local`, then connected remote hosts), rendering each item as a 3-row rounded glass-rim card with Rex 5:4 attached/detached/ghost (`ICON_ATTACHED`, `ICON_DETACHED`, `ICON_GHOST`, `ICON_GHOST_OPEN`) capsules, a rounded `current` pill on the active session, color + status icon only (Sonar Radar Beacons + breathing surface tints on `error`/`blocked`, 3-dot wave / radial progress donut on `working`, monochrome `ICON_CHECK` on `done`), and full-color `ICON_PROG_*` capsules on deep-pane match cards. Any connected machine with `0` visible sessions appears under its host header with an unboxed (transparent at rest, lifting to soft green when selected) hollow-dashed `[+]` italic `Create session on <host>` action row and right-aligned `↵ create` hint (`Enter` or click creates and opens a new session on that machine).
- **Inline + Host Pill Create-by-Typing**:
  - Typing a non-existent session name (`gpu-run`) appends an unboxed/soft-green hollow-dashed `[+]` italic `Create "gpu-run"` action row with a right-aligned `↵` hint and clickable target-host pill defaulting to the current OS window's machine (`Tab` / `Shift+Tab` or clicking the pill cycles eligible connected machines that do not already have that session name; auto-selected when 0 existing matches, and wrapping cleanly across match groups when existing matches are also present).
  - Typing explicit `host:name` (e.g. `remote:gpu-run` or `local:scratch`) locks the target-host pill to that machine.
  - Pressing `Enter` on a create row (or `Alt+N` / clicking the footer italic `Create random session` action) emits `HubAction::Create { session, open: true }`, closing the float and immediately creating + opening the new session.
- **Hidden (`👻`) Daemon Sessions**:
  - On empty query, detached hidden sessions stay tucked unless `show_hidden` is toggled on (`Alt+H` or clicking `👻 N`).
  - On non-empty query, positive tokens match hidden sessions immediately so you can jump to or `Ctrl+O` peek background services without toggling `Alt+H` first.
- **Bottom action bar**: Elevated keycap buttons (`#2c2e40` surface + `#1b1c2a` recessed keycaps) — `[⌃]+[o] peek` (or `[tab] host` when an unlocked create card is focused), `[⌥]+[n] new`, and right-aligned `[⌥]+[h] hidden` (no `↵ jump`, `esc`, `Ctrl+N`/`Ctrl+P`, or delete hints).

## 2. Compact Activity Float (`Alt+.`)

Identical `66×26` unboxed single-column float inside the native 1pt rounded Crust shell using Hub's 3-row rounded glass-rim cards, with no side Peek split and no delete actions:

- **Top header row (`Row 0`)**: Clean unboxed `draw_header_row` with adaptive Rex 5:4 Activity capsule (`ICON_REX_ACTIVITY_{QUIET,WORKING,BLOCKED,ERROR,DONE}`) + bold `TEXT` `activity` on the left; compact global status counts (or `✓ quiet` in green) and `↑`/`↓` scroll hints on the right.
- **Input card**: 3-row rounded `SURFACE0` filter card (`filter activity…`) matching app, title, message, session, host, state, or short CWD.
- **Status-grouped sections (All Machines)**: Groups primary OSC 7501 items strictly as `Error` (`ICON_ERR`) → `Blocked` (`ICON_WARN`) → `Working` (3-dot wave) → `Done` (`ICON_REX_ACTIVITY_DONE`, **unseen only**, matching Top Bar `snapshot_counts` 1-to-1 and clearing once visited).
- **Hub rounded activity cards**: Neutral `SURFACE0` focus fill + left-aligned cyan focus rail + full-color `ICON_PROG_*` Rex capsule (wearing the **Rex Signature Blue corner cutout dot** when unseen) + concise message/title + `· session` (omitting redundant app name when a recognizable capsule + message exist; host remains filterable and is shown in `Ctrl+O` Peek); right-aligned status/progress glyph (+ `%`) + elapsed time.
- **Empty state**: Centered unboxed `✓ All quiet` text on the Crust backdrop (or `No activity matching "…"` when filtered).
- **Bottom action bar**: Fixed 1-row elevated keycap bar displaying only `[⌃]+[o] peek` when an item is selected.

## 3. Multi-Token Field-Scoped Fuzzy Matching

Both compact floats use [`nucleo-matcher`](https://crates.io/crates/nucleo-matcher) (`CaseMatching::Smart`, `Normalization::Smart`) with word-boundary, camelCase, and path-separator bonuses.

- Queries split on whitespace into **independent `AND` tokens** evaluated in any order (`vp cl` == `cl vp`).
- Extended `fzf` operators per token: `'exact`, `^prefix`, `suffix$`, and `!term` negation.
- Single-field token scoping keeps tokens from scattering across unrelated metadata fields:
  - `session` (`+24`), `host:session` (`+20`), `host` (`+16`), `app` (`+14`), `title` (`+10`), `msg` (`+8`), `short_cwd` (`+4`, path mode after `~`-shortening).
- **Smart Session vs Deep-Pane Deduplication** (in `Alt+K`):
  - Empty query or session-identity matches (`vps`, `vps api`, `vapi`, `kh`) collapse to **1 `Session` row** (`Enter` → `HubAction::Open`).
  - Queries matching pane-specific metadata (`vps api btop`, `vp cl`, `oauth`, `herdr state.rs`) expand to exact **`Pane` row(s)** (`Enter` → `HubAction::Focus` or `HubAction::Attach`).

## 4. Continuous Row-Strip Scrolling & Mouse/Keyboard Collaboration

Both compact floats (`Alt+K` and `Alt+.`) lay out their grouped card lists (`1`-row headers + `3`-row rounded Hub cards) as a **continuous virtual row strip** (`layout_palette_strip` + `draw_rounded_card_clipped`):

- **1-row smooth scrolling & clean action-bar breathing room**: Both `66×26` floats reserve `Row 24` as a clean 1-row open Crust breathing gap above the Row 25 action buttons, giving overflowing lists `18` rows in `Alt+K` (above the Row 22 hairline divider and Row 23 footer) and `20` rows in `Alt+.`, slicing 3-row rounded cards cleanly at the top and bottom edges (`card_cap_top` / body / `card_cap_bot`) instead of jumping by whole 3-row cards or leaving blank trailing rows inside the list viewport. Mouse/trackpad wheel steps advance 1 cell row at a time (matching Kitty's 1-event-per-cell-height trackpad scroll scaling).
- **Last-input-wins pointer + keyboard coordination**:
  - Moving the mouse to a new cell directly focuses the hovered row (single highlight — no dual focus/hover clutter).
  - Stationary/duplicate pointer coordinates are ignored so keyboard navigation (`↑`/`↓`, `Ctrl+N`/`Ctrl+P`, `Ctrl+J`/`Ctrl+K`) is never hijacked by a parked cursor; `MouseLeave` resets pointer tracking.
  - Single left-click activates the row immediately (jump or create); right-click opens Kitty's interactive overlay Peek (`_PEEK_FLOAT_SPEC`, restoring `66×26` on close).

| Input | Session Switcher (`Alt+K`) | Activity (`Alt+.`) |
|---|---|---|
| Printable characters / Paste | Filter or type new `name` / `host:name` | Filter activity items |
| `↑`/`↓`, `Ctrl+N`/`Ctrl+P`, `Ctrl+J`/`Ctrl+K` | Move selection up / down | Move selection up / down |
| `Tab` / `Shift+Tab` | Jump across machine sections (`local` ↔ remote), and cycle eligible target hosts forward / backward on an unlocked `+ create` row | Jump across visible status sections (`Error` ↔ `Blocked` ↔ `Working` ↔ `Done`) |
| `PageUp` / `PageDown` | Page list | Page list |
| `Enter` / Left-click | Jump to session/pane, or create & open | Jump to terminal (`Focus` / `Attach`) |
| `Ctrl+O` / Right-click | Open interactive overlay Peek | Open interactive overlay Peek |
| Click host pill | Cycle target host on unlocked create / footer pill | — |
| `Alt+N` / Click footer | Create typed name or new random session (`open: true`) | — |
| `Alt+H` / Click `👻 N` | Toggle hidden daemon sessions | — |
| `Ctrl+U` / `Ctrl+W` / `Ctrl+A` / `Ctrl+E` | Readline input editing | Readline input editing |
| `Esc` / `Ctrl+C` | Clear query if non-empty; otherwise close float | Clear filter if non-empty; otherwise close float |
