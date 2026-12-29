# Compact Session Switcher & Activity Floats

`kitty-herdr` provides three dedicated floating surfaces hosted inside a single pre-warmed Kitty `float-os-window` (`0 ms` input latency, zero extra background TUI processes):

| Shortcut | CLI View | Float Spec | Purpose |
|---|---|---|---|
| `Alt+K` | `--view search` | `size=66x26 anchor=center` | Compact **Session Switcher** — fuzzy jump, inline `host:name` session creation, hidden toggle, and `Ctrl+O` interactive Peek |
| `Alt+.` | `--view activity` | `size=66x26 anchor=center` | Compact **Activity** — status-grouped alerts (`Error → Blocked → Working → Done`, unseen `Done` only) across all machines with live fuzzy filter and `Ctrl+O` Peek |
| `Ctrl+.` | `--view sessions` (default) | `size=80%x65% anchor=center` | Full 3-pane **Sessions Hub** — Host Bar tabs, full-height Sessions cards, proportional 2D split-layout Panes tiles, and live scrollable Peek |

All three surfaces share live view-switching (pressing another surface's shortcut resizes and swaps the float in place; pressing the active surface's shortcut closes it), silent `Ctrl+N`/`Ctrl+P` navigation, and zero live preview polling while in compact floats (`HubAction::Inspect { window_id: None }`).

## 1. Compact Session Switcher (`Alt+K`)

Single-column glass frame (`66×26`) using the same 3-row rounded glass-rim cards (`draw_rounded_card`) as the Sessions Hub, with no side Peek split and no destructive delete actions:

- **Top border**: Rex 5:4 Session capsule (`ICON_REX_SESSION_LOCAL` / `ICON_REX_SESSION_REMOTE`) + `sessions` on the left; clickable `👻 N` hidden-daemon indicator (when hidden sessions exist) and `↑`/`↓` scroll hints (when overflowing) on the right.
- **Input card**: 3-row rounded `SURFACE0` filter card (`filter or create (host:name)…`, inset 1 cell horizontally) with glowing cyan gutter rail and clickable `×` clear button.
- **Machine-grouped Hub cards**: Groups results by machine (`local`, then connected remote hosts), rendering each item as a 3-row rounded glass-rim card with Rex 5:4 attached/detached/ghost (`ICON_ATTACHED`, `ICON_DETACHED`, `ICON_GHOST`, `ICON_GHOST_OPEN`) capsules, a rounded `current` pill on the active session, color + status icon only (Sonar Radar Beacons + breathing surface tints on `error`/`blocked`, 3-dot wave / radial progress donut on `working`, monochrome `ICON_CHECK` on `done`), and full-color `ICON_PROG_*` capsules on deep-pane match cards. Any connected machine with `0` visible sessions still appears under its host header with a selectable `+ new session` card (`Enter` or click creates and opens a new session on that machine).
- **Inline + Host Pill Create-by-Typing**:
  - Typing a non-existent session name (`gpu-run`) appends an inline green `+ create "gpu-run"` card with a clickable target-host pill defaulting to the current OS window's machine (`Tab` / `Shift+Tab` or clicking the pill cycles eligible connected machines that do not already have that session name; auto-selected when 0 existing matches, and wrapping cleanly across match groups when existing matches are also present).
  - Typing explicit `host:name` (e.g. `remote:gpu-run` or `local:scratch`) locks the target-host pill to that machine.
  - Pressing `Enter` on a create card (or `Alt+N` / clicking the footer `+ new random session` row) emits `HubAction::Create { session, open: true }`, closing the float and immediately creating + opening the new session.
- **Hidden (`👻`) Daemon Sessions**:
  - On empty query, detached hidden sessions stay tucked unless `show_hidden` is toggled on (`Alt+H` or clicking `👻 N`).
  - On non-empty query, positive tokens match hidden sessions immediately so you can jump to or `Ctrl+O` peek background services without toggling `Alt+H` first.
- **Bottom action bar**: Elevated keycap buttons (`#2c2e40` surface + `#1b1c2a` recessed keycaps) — `[⌃]+[o] peek` (or `[tab] host` when an unlocked create card is focused), `[⌥]+[n] new`, and right-aligned `[⌥]+[h] hidden` (no `↵ jump`, `esc`, `Ctrl+N`/`Ctrl+P`, or delete hints).

## 2. Compact Activity Float (`Alt+.`)

Identical `66×26` single-column glass frame using Hub's 3-row rounded glass-rim cards, with no side Peek split and no delete actions:

- **Top border**: Adaptive Rex 5:4 Activity capsule (`ICON_REX_ACTIVITY_{QUIET,WORKING,BLOCKED,ERROR,DONE}`) + `activity` on the left; compact global status counts (or `✓ quiet` in green) on the right.
- **Input card**: 3-row rounded `SURFACE0` filter card (`filter activity…`) matching app, title, message, session, host, state, or short CWD.
- **Status-grouped sections (All Machines)**: Groups primary OSC 7501 items strictly as `Error` (`ICON_ERR`) → `Blocked` (`ICON_WARN`) → `Working` (3-dot wave) → `Done` (`ICON_REX_ACTIVITY_DONE`, **unseen only**, matching Top Bar `snapshot_counts` 1-to-1 and clearing once visited).
- **Hub rounded activity cards**: Left-aligned cyan focus rail + full-color `ICON_PROG_*` Rex capsule (wearing the **Rex Signature Blue corner cutout dot** when unseen) + concise message/title + `· session` (omitting redundant app name when a recognizable capsule + message exist; host remains filterable and is shown in `Ctrl+O` Peek); right-aligned status/progress glyph (+ `%`) + elapsed time.
- **Empty state**: Centered unboxed `✓ All quiet` text on the transparent glass backdrop (or `No activity matching "…"` when filtered).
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

- **1-row smooth scrolling & zero trailing dead space**: Overflowing lists fill every row of the list viewport (`18` rows in `Alt+K`, `20` rows in `Alt+.`), slicing 3-row rounded cards cleanly at the top and bottom edges (`card_cap_top` / body / `card_cap_bot`) instead of jumping by whole 3-row cards or leaving 1–3 blank rows above the footer divider or bottom glass border. Mouse/trackpad wheel steps advance 1 cell row at a time (matching Kitty's 1-event-per-cell-height trackpad scroll scaling).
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
