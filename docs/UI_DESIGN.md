# Kitty Herdr — UI Design Spec

Single source of visual truth across all five TUI surfaces: **Hub** (`src/hub/`), **Top Bar** (`src/bar/`), **Floating Toast** (`src/toast/`), **Floating Transfer Card** (`src/transfer/`), and **Floating Remote File Prompt** (`src/remote_file/`, see [`docs/TRANSFER.md`](TRANSFER.md)). Shared color tokens and layout primitives live in `src/theme.rs` (Catppuccin Mocha Glass Minimal), structural/animated `fmt=vg` vector glyph payloads live in `src/vg_atlas.rs`, and embedded Lucide UI icons plus full-color official brand program icons live in `src/icons.rs`.

## 1. One Color = One Meaning

| Token | Hex | Semantic Role |
|---|---|---|
| `CYAN` | `#94e2d5` | Focused selection (`VG_GUTTER_BAR`, focused Hub card tint, Top Bar focused tab top accent rail `VG_TAB_*_CYAN` + refined `14%` glass tint, & active Hub pane glass box border) & local host icon |
| `SURFACE0` | `#313244` | Unfocused selection background & local session pill cap |
| `YELLOW` | `#f9e2af` | `blocked` status (sonar beacon + alert surface tint) & `ICON_CMD` (`kind` icon) |
| `RED` | `#f38ba8` | `error` status (sonar beacon + alert surface tint), offline host tint & delete/cancel hover |
| `BLUE` | `#89b4fa` | `working` / active transfer status (3-dot pulsing wave running indicator, radial progress donut, subtle breathing tint on unselected Hub rows/tiles & Top Bar tab, Peek gutter rail & shimmer capsule bar) |
| `GREEN` | `#a6e3a1` | `done` / transfer complete status (calm static check) & attached chain-link (`VG_ATTACHED`) |
| `MAUVE` | `#cba6f7` | Remote host pill, remote session cap, `hc` transfer route tag & unboxed shortcut digits `1..9` on unselected Hub cards and inactive Top Bar tabs |
| `PEACH` | `#fab387` | Folder path chip, empty-session `a` hint & warm Inspector program chip accents (Claude, Zsh, Git, Cargo, Pi) |
| `TILE_BG` | `#181825` | Unified default card/tile surface across Sessions, Session Switcher, Activity, Panes, Peek, and inactive Top Bar tabs over Kitty transparent outer glass (`Color::Reset`) |
| `OV1` / `OV0` | `#7f849c` / `#6c7086` | Detached split-link (`VG_DETACHED`), `idle` state, muted metadata, split-layout map on idle tabs & unfocused `VG_GUTTER_BAR` |

## 2. State Parity Matrix

| State | Glyph | Color | Pulse (30 FPS period) | Hub Surface Pulse (`surface_bg` / `status_card_bg`) | Top Bar Inactive Tab | Floating Toast |
|---|---|---|---|---|---|---|
| `idle` | `·` | `OV0` | None (static) | Static `TILE_BG` | Unified `TILE_BG` + unboxed `MAUVE` digit | Bell (`BLUE`) fallback |
| `working` | 3-dot pulsing wave (`U+100010..=U+10001F`, `KITTY_HERDR_SPINNER=orbital` for orbital comet), replaced in-place by radial donut (`U+100028..=U+100038`) when progress present | `BLUE` | Yes (`36` frames = 1.2s) | Subtle blue breathe on unselected rows/tiles; Peek `VG_GUTTER_BAR` breathes on `TILE_BG`; Peek capsule progress bar shimmers | Soft pulsing blue surface + single-slot 3-dot wave (or 2-cell donut when progress present) | Bell (`BLUE`) fallback |
| `done` | `ICON_CHECK` (`U+100068`, Lucide `fmt=vg`) | `GREEN` | None (static) | Static `TILE_BG` | Zero-width green top accent bar (`VG_TAB_*_GREEN`) + bold `GREEN` digit on `TILE_BG` (0px slide) | Green glass border + `✓` + hairline countdown bar |
| `blocked` | Sonar radar beacon (`U+100020..=U+100027`) | `YELLOW` | Yes (`42` frames = 1.4s) | Breathing `YELLOW` tint on rows/tiles/Peek + pulsing `VG_GUTTER_BAR` | Breathing `YELLOW` surface + sonar beacon | Yellow glass border + sonar beacon + hairline countdown bar |
| `error` | Sonar radar beacon (`U+100020..=U+100027`) | `RED` | Yes (`30` frames = 1.0s) | Breathing `RED` tint on rows/tiles/Peek + pulsing `VG_GUTTER_BAR` | Breathing `RED` surface + sonar beacon | Red glass border + sonar beacon + hairline countdown bar |

## 3. Animation Cadence & Zero-Idle-CPU

- **Top Bar**: 30 FPS (`33 ms` tick, `frame += 1` mod `1260`).
- **Hub**: 30 FPS (`33 ms` tick, `frame += 1` mod `1260`) — silky-smooth 3-dot running wave, sonar radar rings, and Peek progress shimmer while open; drops straight to **0 FPS** when hidden or idle.
- **Floating Toast**: Transient 30 FPS (`33 ms` tick) only while a toast is visible so the bottom-border hairline countdown drains smoothly in sync with Boss's auto-hide timer (`duration_ms`, default `6000 ms` for `blocked`/`error`, `3500 ms` for `done`) and urgent sonar rings pulse; drops immediately to **0 FPS** (`poll_events(None)`) when hidden or expired.
- **Floating Transfer Card (`kitty-herdr transfer`)**: Transient per-pane `--type=float-window` anchored under the cursor/click (auto-flipping above near the bottom edge, see [`docs/TRANSFER.md`](TRANSFER.md)). Animates at 30 FPS only while active (`uploading`/`downloading`/`finalizing` 3-dot running wave + shimmer capsule bar); on completion (`done`/`cancelled`/`error`) it switches cleanly to a static color state (solid 100% `GREEN` bar on `done`, `RED` on `cancelled`/`error`, dropping immediately to **0 FPS** with no countdown animation) until Boss auto-closes the float (`1.2 s` `done`, `1.0 s` `cancelled`, `4.0 s` `error`), leaving **0** background processes and **0% CPU** when idle.
- **Floating Remote File Prompt (`kitty-herdr remote-file`)**: Transient focusable 4-row per-pane `--type=float-window` anchored at the clicked `file://` cell (`Open` / `Save` for files, `Save` only for folders, plus in-place Tab-completing local save-path prompt). Animates at 30 FPS only during the `< 20 ms` remote `stat` probe, then drops straight to **0 FPS** while waiting for input and closes completely once an action is chosen or focus leaves.
- **Phase alignment**: `LCM(30, 36, 42) = 1260`, so all three pulses wrap cleanly with zero phase jump.
- **Idle sleep**: Both Hub (`has_animated_entries`) and Top Bar (`is_animated`) gate ticks on `T::is_pulsing_state` (`working` | `blocked` | `error`) + `connecting` machines, dropping to **0 FPS** when everything is `idle` or `done`.

## 4. Layout & Surface Invariants

1. **Glass layering, full-height Sessions Hub, compact Session/Activity floats, scrollable Panes & focusable Peek**:
   - **Full Sessions Hub (`ctrl+.`, `80%×65%`)**: Left column (`20%`, max `28`) renders full-height **Sessions** (`ICON_SESSIONS`) 3-row rounded glass-cap cards with `[👻 N]` hidden toggle in the top border and far-right `[. hidden]` button. Alongside sits **Panes** (`36%`, max `54`) — keeping full 3-row proportional split-layout tiles without shrinking to 1-line when full, scrolling vertically across tab-aligned stops — and **Peek** (`44%`), focusable via `l` / click and vertically scrollable (`j`/`k`, `PageUp`/`PageDown`, `g`/`G`, mouse wheel) over a bounded ~200-line `HistoryBuf` + live screen tail. Each column uses `T::draw_glass_frame` (`U+100008..=U+10000D`, `Color::Reset` canvas, 1-col gap at `cols >= 64`, subtle `↑`/`↓`/`↑↓` top-right border hint when overflowing). Mouse wheel across Hub is strictly pure viewport scroll (never mutating focus, selection, or host). Pointer hover on Panes tiles updates Peek stickily (muted `OV1` rail + `SURFACE0` while keeping the exclusive `CYAN` rail on the selected tile). Only the actively focused box's border glows `CYAN`. All Hub cards share `TILE_BG` and the 3-cell col-0 rail + unboxed `MAUVE` shortcut-digit grammar (`T::card_gutter`, item-bound `1..9`).
   - **Compact Session Switcher (`alt+k`, `66×22`) & Compact Activity (`alt+.`, `66×22`)**: Single-column glass frames sharing identical vertical/horizontal geometry with a 1-row `SURFACE0` filter bar, dense 1-row rows (machine-grouped in Session with inline `+ create` + target-host pill + footer; status-grouped `Error → Blocked → Working → Done` with Lucide headers and full-color `ICON_PROG_*` icons in Activity), last-input-wins mouse + keyboard focus, zero side Peek split (pausing live preview polling), and interactive Kitty overlay Peek via `Ctrl+O` / right-click (see [`docs/SEARCH.md`](SEARCH.md)).
2. **170-slot Kitty Glyph Protocol (`25a1`, `fmt=vg`) Atlas (`U+100000..=U+1000A9`)**:
   - Registered once per session in `TuiHost::enter` (`reply=0`) and cleared on exit (`GLYPH_PROTOCOL_CLEAR`); animations only swap codepoints and SGR `fg` with zero runtime re-registration.
   - `U+100000..=U+100005`: Multi-row rounded card caps with top glass rim highlight and soft bottom drop shadow (`T::card_cap_top` / `T::card_cap_bot`).
   - `U+100006..=U+100007`: 1-row rounded-rect pill/button/tab endcaps with curved top sheen and flat internal seam (`T::pill_left` / `T::pill_right`).
   - `U+100008..=U+10000D`: Precision uniform-weight glass frame corners & edges (`T::draw_glass_frame`).
   - `U+10000E`, `U+100059..=U+10005B`: Rounded glowing selection gutter (`VG_GUTTER_BAR` for 1-row) and seamless multi-row glowing vertical rail (`VG_RAIL_TOP` / `VG_RAIL_MID` / `VG_RAIL_BOT` via `T::rail_char` for Peek & tall tiles).
   - `U+10000F`, `U+100039`: Curved sub-agent tree branch connectors (`VG_TREE_END`, `VG_TREE_TEE`).
   - `U+100010..=U+10001F`: 16-frame 3-dot pulsing wave running indicator (`T::spinner_glyph`; set `KITTY_HERDR_SPINNER=orbital` to switch back to the orbital comet ring at runtime without recompiling).
   - `U+100020..=U+100027`: 8-frame Sonar Radar Beacon (`T::sonar_glyph`).
   - `U+100028..=U+100038`: 17-step Radial Progress Donut (`T::donut_glyph`) replacing the 3-dot wave in-place via `T::state_glyph_with_progress` on Top Bar tabs, Activity rows, Session Switcher rows, Hub Session cards, Hub Pane tiles, and Peek sub-agents when `working` reports a percentage (never rendered alongside a second spinner).
   - `U+10003A..=U+100047`: Sub-cell 1/8-increment capsule progress bar + specular shimmer (`T::progress_bar_spans`) used in Peek.
   - `U+100048..=U+10004F`: Top Bar 1:1 Tab Split-Layout Maps (`2h`, `2v`, `3l`, `3r`, `3t`, `3b`, `4g`, `multi` via `T::split_map_glyph`) shown **only** on non-zoomed Top Bar tabs with `> 1` pane (never on Hub Session rows, which can contain multiple tabs with distinct split trees).
   - `U+100050..=U+100058`: Hairline Floating Toast bottom-border countdown segments (`0/8..=8/8` via `T::draw_glass_frame_with_countdown`).
   - `U+10005C..=U+10005D`: 2-cell cap-height Attached (chain-link `VG_ATTACHED`) and Detached (split-link `VG_DETACHED`) icons (`T::session_icon`) used on Hub Session rows, Session Switcher rows, and the Peek `t1` header chip (leaving `●` exclusively for unseen attention dots).
   - `U+10005E..=U+100072` (21 slots, `src/icons.rs`): Embedded Lucide UI chrome icons (`ICON_SESSIONS`..`ICON_ZOOM`) using `fg` stroke/fill (`colored=false`, dynamically tinted by SGR `fg`).
   - `U+100073..=U+10009B` (41 slots covering 43 programs, `src/icons.rs`): Embedded full-color official brand program icons (`ICON_PROG_*`) using fixed `#RRGGBB`/`#RRGGBBAA` layers (`colored=true`, `fg_mix=false`), displayed in Activity rows, Session Switcher deep-pane rows, Hub Pane tiles, Hub Inspector, Floating Toast, and Top Bar tabs for all foreground programs (resolved from OSC 7501, `herdr-core` daemon `pane_meta`, or path-safe tab title fallback).
   - `U+10009C..=U+1000A7` (12 slots, `src/theme.rs` / `src/vg_atlas.rs`): 1-row fallback pill rails (`VG_BTN_L_RAIL` focused `CYAN`, `VG_BTN_L_DONE` inactive `GREEN`) plus 2-row attached browser-style Top Bar & Hub Host Bar tab top caps (`VG_TAB_TL`/`TOP`/`TR`, focused glowing `CYAN` top accent caps `VG_TAB_TL_CYAN`/`TOP_CYAN`/`TR_CYAN`, and inactive `done` calm `GREEN` top accent caps `VG_TAB_TL_GREEN`/`TOP_GREEN`/`TR_GREEN` occupying the bottom 40% of Row 0 with 60% open air above under `size=2`, `padding-v=0`, pure `1.0×` text on Row 1, zero `OSC 66`) and bottom 1px hairline rule (`VG_TAB_RULE`).
   - `U+1000A8` (1 slot, `src/theme.rs` / `src/vg_atlas.rs`): 2-cell cap-height Hidden / Daemon Ghost icon (`VG_GHOST` / `ICON_GHOST`, `T::session_icon`) rendered `GREEN` on open hidden sessions, `SURFACE2` (`SUB1` selected) on tucked hidden sessions, and in the top glass frame border (`[👻 N]`) & hidden toggle button.
   - `U+1000A9` (1 slot, `src/theme.rs` / `src/vg_atlas.rs`): 2-cell cap-height Search magnifying glass icon (`VG_SEARCH` / `ICON_SEARCH`) rendered in the compact Session Switcher and Activity filter bars.
   - `U+1000AA..=U+1003FF` (854 slots): Reserved for future custom vector glyphs.
3. **Unified Program Icon & Text Contract (`1A · 2A · 3A · 4A`)**:
   - **Top Bar Text (`1A`)**: Manual tab rename (`pinned_title`) → live OSC 7501 `osc_title` → 0 ms shell-to-program fast-path command token from live title → non-shell `app`/foreground command (`btop`, `gitui`, `nvim src/main.rs`, `claude`) → idle shell short `cwd` (local `on_cwd_change` cache for 0 ms `cd`, remote `herdr-core` `pane_meta`) → fallback Kitty title → `app` → `"tab N"`.
   - **Top Bar Icons (`2A`)**: Always shown on every tab — matched full-color brand icon (`U+100073..=U+10009B`) or monochrome `ICON_TERM` fallback. Directory-like titles (`~/go`, `/home/u/git`, `./node`) never false-match program icons.
   - **Hub Panes Tiles (`3A`)**: OSC 7501 panes show `app · title` (deduplicating repeated prefixes and wrapper commands like `oscrun cargo` or `node .../claude`); running non-shell foreground commands show live argv (`btop`, `gitui`, `nvim src/icons.rs`); idle shells show `shell · short_cwd` (falling back to `short_cwd` when tight).
   - **Hub Inspector Header (`4A`)**: Displays `[attach_or_ghost hc_id]`, `[program_icon app_or_cmd]` tinted glass chip (for both OSC 7501 and non-OSC panes, suppressing directory-path titles), and right-aligned `[folder short_cwd]` with narrow-width graceful degradation.
4. **Transparent status backgrounds**: Status icons, labels, and `kind` tags always paint directly on their parent card's `bg` — never inside nested tinted boxes. Filled pills are reserved for interactive buttons, metadata chips (`t1`, program chip, folder path, target-host pill, `current` pill), and Toast `+N` overflow count.
5. **Exclusive selection accent**: Every Hub card (Sessions, Panes) renders a flush col-0 glowing `CYAN` rail (`T::card_gutter`, `OV1` on unfocused Hub sections; seamless `T::rail_char` on tall tiles), and **only** the focused/dragged Top Bar tab renders the glowing `CYAN` top accent bar (`VG_TAB_TL_CYAN`/`TOP_CYAN`/`TR_CYAN`) + refined `14%` `CYAN` glass tint paired with a bold `CYAN` shortcut digit — keeping cursor/tab focus unambiguous next to pulsing `blocked`/`error` alerts (which signal via surface tint + sonar beacon + badge with no rail) and inactive `done` tabs (which signal via a calm zero-width `GREEN` top accent bar `VG_TAB_*_GREEN` + bold `GREEN` digit on `TILE_BG` with 0px tab width change, cleared permanently across all visible panes on focus and blur). Unselected cards & inactive idle tabs show permanently visible unboxed `MAUVE` item-bound digits `1..9`.
6. **Hub Host Bar**: Shown at the top (`rows 0..2`, falling back to 1 row when `term_rows < 10`) in Full Hub when `machines.len() > 1` using the same 2-row attached browser-tab style (`T::render_attached_tab_bar`) as the Top Bar — invariant-width two-tone machine tabs on the left (with glowing `CYAN` top accent bar on the active machine) and subtle 1px `SURFACE0` bottom hairline divider spanning full width, omitting any duplicated global status summary (already shown in the Top Dock Bar). `[` and `]` keys cycle machines without visual bracket chrome.
7. **Kitty PUA & live ANSI cell fidelity**:
   - Every embedded `fmt=vg` UI/program icon (`src/icons.rs`) and wide `fmt=vg` status/attachment helper (`spinner_glyph`, `sonar_glyph`, `donut_glyph`, `split_map_glyph`, `session_icon`) carries a trailing ASCII space (2 Kitty cells) and uses `T::icon_gap` / `T::icon_text` before text; `T::safe_rstrip` and `T::truncate` preserve that trailing space so 2-cell icons never collide with adjacent text.
   - Seamless structural `fmt=vg` chrome uses `vb=0,0,100,400;fit=stretch`; circular/icon-like `fmt=vg` glyphs (`spinner`, `sonar`, `donut`, `split-map`, `attach`/`detach`, `ghost`, Lucide UI icons, and brand program icons) use `vb=0,0,100,145;fit=contain` (`desired_cells = 2` across all monospace font aspect ratios `1.46..2.89`) so they render crisp at full cap-height with zero Nerd Font dependency.
   - `T::is_pua` covers 2-cell Nerd Font PUA ranges **excluding** 1-cell Powerline connectors (`0xE0B0..=0xE0D7`), the Glyph Protocol block (`0x100000..=0x1003FF`), and non-PUA blocks (emoji, fullwidth CJK).
   - Live ANSI Peek (`src/hub/ansi.rs`) replays `win.as_text(as_ansi=True)` cell-for-cell without injecting synthetic spaces.

## 5. Required Shared Primitives (`src/theme.rs`)

Prefer reusing these helpers instead of hand-formatting spans:
- `T::is_pulsing_state(state)` — single gate for animation loops (Hub + Bar).
- `T::pulse_state(state, frame)` / `T::pulse_color(state, frame)` — unified breathing phase & fg color.
- `T::state_color(state)` / `T::state_glyph(state, frame)` / `T::state_glyph_with_progress(state, progress, frame)` — canonical color + 3-dot wave / radial donut / sonar / check glyph per state (unified single-slot progress replacement for `working`).
- `T::spinner_glyph(frame)` / `T::sonar_glyph(state, frame)` / `T::donut_glyph(progress)` / `T::split_map_glyph(kind)` / `T::session_icon(is_open, is_hidden)` — 2-cell `fmt=vg` status, attachment, hidden-ghost & layout indicators.
- `T::rail_char(idx, total)` — seamless 1-row (`VG_GUTTER_BAR`) or multi-row (`VG_RAIL_TOP/MID/BOT`) glowing vertical rail.
- `T::progress_bar_spans(progress, width, color, bg, frame, shimmer)` — sub-cell capsule progress bar with specular shimmer.
- `T::status_accent(state)` / `T::status_card_bg(state, frame)` / `T::surface_bg(...)` — alert-only surface tinting over `TILE_BG`.
- `T::draw_glass_frame(...)` / `T::draw_glass_frame_with_countdown(...)` — shared precision SVG rounded glass box (with optional hairline Toast countdown bottom border).
- `T::card_cap_top(width, bg)` / `T::card_cap_bot(width, bg)` — glass-rim + drop-shadow rounded card caps.
- `T::pill_left(bg)` / `T::pill_left_rail(bg)` / `T::pill_left_done(bg)` / `T::pill_right(bg)` — curved-sheen rounded-rect pill endcaps (expanded into 2-row attached tab top caps with glowing `CYAN` focus bar or calm `GREEN` done bar by `T::render_attached_tab_bar`).
- `T::render_attached_tab_bar(...)` — shared 2-row attached browser-tab strip renderer used by both Top Bar and Hub Host Bar (`machines`).
- `T::card_rail_color(...)` / `T::card_gutter(...)` — exclusive flush col-0 `CYAN`/`OV1` selection rail + unboxed shortcut-digit gutter across Sessions and Panes.
- `T::icon_gap(icon)` / `T::icon_text(icon, label)` — Kitty-safe 2-cell PUA & wide-`vg` spacing.
- `T::state_spans(...)` / `T::kind_spans(kind, bg)` — transparent inline status & `kind` atoms.
