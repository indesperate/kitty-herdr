# Cross-Machine Quick Search

Quick Search (`kitty-herdr hub --view search`, `Mode::Search`) lets you jump to any session or deep split pane across **all connected machines** in a few keystrokes, backed by live terminal `Peek` and zero daemon round-trips while typing.

## 1. Entry & Exit

Quick Search runs inside the existing pre-warmed `Hub` float over its in-memory `StatusSnapshot` (`0 ms` input latency, no extra background TUI process).

| Trigger | Context | Entry State | `Esc` / `Ctrl+C` Behavior |
|---|---|---|---|
| `ctrl+a>w` | Any terminal window | Opens Hub directly in 2-pane Search (`return_to_hub = false`) | Hides Hub straight back to the previous terminal |
| `/` (or `[/ search]` button) | Inside 3-pane Hub (`Sessions`, `Inbox`, `Panes`, or `Peek`) | Transitions Hub into 2-pane Search (`return_to_hub = true`) | Returns to 3-pane Hub (`Sessions` / `Inbox`) |
| `ctrl+a>w` | Hub already open in `Sessions` or `Inbox` | Switches Hub live into 2-pane Search | Hides Hub straight back to the terminal |
| `ctrl+a>w` | Hub already open in `Search` | Toggle-closes Hub | — |
| `ctrl+a>s` / `ctrl+.` | Hub open in `Search` | Switches Hub live to 3-pane `Sessions` or `Inbox` | — |

Clicking a host tab in the top Host Bar while in Search also switches Hub to 3-pane mode filtered to that machine.

## 2. 2-Pane Layout & Static `Peek`

In 3-pane Hub mode, the horizontal columns are:

```text
[ Left (Sessions / Inbox) ] [ gap ] [ Panes ] [ gap ] [ Peek ]
```

In Search mode, `Left ∪ gap ∪ Panes` merge into a single `search_box` (`Rect::new(0, box_y0, panes_box.right(), box_h)`), while **`peek_box` stays at its exact unchanged coordinates**:

```text
[ Search (input card + 3-row rounded result cards)  ] [ gap ] [ Peek (unchanged) ]
```

- **Zero visual jump**: `Peek` moves by `0` cells when toggling `/` inside Hub, painted atomically inside a single synchronized terminal frame (`DEC ?2026h` / `?2026l`).
- **Standard 3-row rounded Hub cards**: Results use the same 3-row rounded glass-cap cards (`T::card_cap_top` / `T::card_cap_bot`, `TILE_BG`, col-0 `CYAN` selection rail, and item-bound `MAUVE` digits `1..9`) as `Sessions` and `Inbox`, with matched fuzzy characters highlighted in bold `CYAN`.
- **Bounded result set**: Results are ranked across all online sessions/panes and capped at the top `32` matches (`MAX_SEARCH_RESULTS = 32`), scrolling cleanly inside `search_box` with `↑`/`↓` border indicators. Offline remote machines' detached sessions are excluded so dead hosts do not clutter jump targets.

## 3. Multi-Token Field-Scoped Fuzzy Matching

Quick Search uses [`nucleo-matcher`](https://crates.io/crates/nucleo-matcher) (`CaseMatching::Smart`, `Normalization::Smart`) with word-boundary, camelCase, and path-separator bonuses.

### Whitespace & `fzf` Extended Syntax

Queries split on whitespace into **independent `AND` tokens** evaluated in **any order**:

- `vp cl` and `cl vp` produce identical matches.
- Case is smart: lowercase tokens match case-insensitively (`oauth` matches `OAuth`); tokens containing uppercase letters match case-sensitively.
- `fzf` extended operators are supported per token:
  - `'exact` — exact substring match
  - `^prefix` — prefix match on a field
  - `suffix$` — suffix match on a field
  - `!term` — exclude items where any active field matches `term` (e.g. `vp !deploy`, `vps api !btop`)

### Single-Field Token Scoping

Each positive token must match **within a single searchable field** — characters from one token never scatter across unrelated metadata strings. When a token matches multiple fields on the same candidate, it takes the maximum weighted field score:

| Field | Example | Weight | Path Mode |
|---|---|---|---|
| `session` | `kitty-herdr`, `api` | `+24` | `Config::DEFAULT` (`kh` hits `k` + `h` boundary) |
| `host:session` | `vps:api`, `local:kitty-herdr` | `+20` | `Config::DEFAULT` (single-token `vapi` works) |
| `host` | `local`, `vps`, `gpu-box` | `+16` | `Config::DEFAULT` |
| `app` | `claude`, `nvim`, `btop`, `cargo` | `+14` | `Config::DEFAULT` |
| `title` | `Fix OAuth refresh`, `nvim src/hub/state.rs` | `+10` | `Config::DEFAULT` |
| `msg` | `Run migration?`, `126 passed` | `+8` | `Config::DEFAULT` |
| `short_cwd` | `~/code/kitty-herdr`, `/srv/api-gateway` | `+4` | `Config::DEFAULT.match_paths()` |

`short_cwd` always runs through Starship-style `~`-shortening (`T::short_cwd`) before matching, so `/home/<username>` never causes false matches across unrelated panes.

## 4. Smart Session vs Deep-Pane Deduplication

A 10-pane session never floods the list with 10 duplicate rows when you search for its host or session name:

1. **Empty query (`""`)**: Emits **1 `Session` row** per visible session across all connected machines (no deep-pane expansion).
2. **Session-identity match**: For a non-empty query, each session's identity fields (`session`, `host:session`, `host`) are tested first. If **every** positive token matches session identity (and no `!negation` token hits a pane inside that session), the session emits **1 collapsed `Session` row** (`local:kitty-herdr · …`).
   - Example: typing `vps`, `vps api`, `api vps`, `vapi`, or `kh` produces **1 `Session` row**, regardless of how many tabs or splits that session contains.
   - Pressing `Enter` emits `HubAction::Open { session }`, opening or focusing the session at its active tab.
3. **Deep-pane expansion**: Only when at least one token is **not** satisfied by session identity alone (or a `!negation` token filters out specific panes) does Quick Search evaluate individual panes against `{session, host:session, host, app, title, msg, short_cwd}` and emit **`Pane` row(s)** (`vps:api › claude · Fix OAuth refresh`) for each pane satisfying **all** tokens.
   - Example: typing `vps api btop`, `vp cl`, `oauth`, or `herdr state.rs` pinpoints the exact split pane.
   - Pressing `Enter` jumps directly to that pane (`HubAction::Focus { window_id }` if already open locally, or `HubAction::Attach { hc_id, session, cwd, title }` to restore the detached session and focus that specific `hc_id` pane).

## 5. Hidden (`👻`) Daemon Sessions

Hidden background/daemon sessions (`hidden: true`, `ICON_GHOST`) follow two rules in Search:

- **Empty query (`""`)**: Unattached hidden sessions stay tucked out of the default list unless the Hub `.` (`show_hidden`) filter is active. Open hidden sessions remain visible with a green `ICON_GHOST`.
- **Non-empty query**: Positive query tokens search **all** sessions, including tucked hidden sessions. Typing `redis` or a command running inside a hidden daemon (`compose`) immediately surfaces it with `ICON_GHOST` so you can jump to or `Ctrl+O` peek a background service without toggling `.` first.

## 6. Ranking & Default `Peek` Target

### Result Ranking

Candidates sort descending by composite score (ties broken deterministically by session name, then item key):

- **Fuzzy & field score**: Sum of per-token `nucleo-matcher` scores + field weights, plus a `+25` session-identity collapse bonus when the entire query matched `host` / `session`.
- **Attention urgency bonus**:
  - `blocked`: `+50`
  - `error`: `+45`
  - `done` (unseen `●`): `+35`
  - `working`: `+20`
  - `done` (seen): `+8`
- **Attachment & context**:
  - Open in an OS window: `+12` (`+10` on deep-pane rows)
  - Currently focused session on empty query: `-6` (nudges other switch targets slightly higher when you just opened `ctrl+a>w`)
  - Tucked hidden `👻` session: `-15` on empty query (when `.` is active), `-8` on non-empty query (visible sessions win ties)

### Default `Peek` Pane

- **`Pane` row**: `Peek` inspects that exact matched pane (live ANSI terminal tail for open windows; OSC 7501 status, progress, sub-agents, CWD, and `ctrl+o` peek prompt for detached panes).
- **`Session` row**: `Peek` automatically selects the highest-signal pane in the session using the same priority order as 3-pane Hub (`default_session_pane` / `resolve_inspected_pane`):
  1. `blocked`
  2. `error`
  3. Unseen `done` (`●`)
  4. `working`
  5. Seen `done`
  6. Active tab's `active_hc_id`
  7. First pane in tab layout order

## 7. Controls

| Input | Action |
|---|---|
| Printable characters / Paste | Edit search query and re-rank immediately |
| `↑` / `↓`, `Ctrl+K` / `Ctrl+J`, `Ctrl+P` / `Ctrl+N`, `Tab` / `Shift+Tab` | Move selection up / down |
| `PageUp` / `PageDown` | Page through search results (`Ctrl`/`Alt`/`Shift` + `PageUp`/`PageDown` scrolls `Peek`) |
| `Enter` | Jump to selected session or deep split pane |
| `Alt+1` .. `Alt+9` | Instant jump to result `1..9` |
| `Ctrl+O` (or right-click) | Open interactive `hc attach` overlay Peek over Hub |
| `Ctrl+U` / `Ctrl+W` / `Alt+Backspace` | Clear line / delete previous word |
| `Ctrl+A` / `Ctrl+E` / `←` / `→` | Move text cursor |
| `Esc` / `Ctrl+C` | Return to 3-pane Hub (if opened via `/`) or close Hub (if opened via `ctrl+a>w`) |
| Mouse click on card | First click selects & updates `Peek`; clicking the selected card jumps |
| Mouse click on `×` in input bar | Clear query |
| Mouse wheel | Pure viewport scroll over `Search` results or `Peek` |
