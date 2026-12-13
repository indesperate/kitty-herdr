# Kitty Herdr — UI Design Spec

Single source of visual truth across all three TUI surfaces: **Hub** (`src/hub/`), **Top Bar** (`src/bar/`), and **Floating Toast** (`src/toast/`). Every shared token, Glyph Protocol `fmt=vg` vector glyph, and atom lives in `src/theme.rs` (Catppuccin Mocha Glass Minimal).

## 1. One Color = One Meaning

| Token | Hex | Semantic Role |
|---|---|---|
| `CYAN` | `#94e2d5` | Focused selection (`VG_GUTTER_BAR`, focused card tint & active Hub pane glass box border) |
| `SURFACE0` | `#313244` | Unfocused selection background & inactive Top Bar tab index cap |
| `YELLOW` | `#f9e2af` | `blocked` status (sonar beacon + alert surface tint) & `ICON_CMD` (`kind` icon) |
| `RED` | `#f38ba8` | `error` status (sonar beacon + alert surface tint), offline host tint & delete hover |
| `BLUE` | `#89b4fa` | `working` status (orbital comet spinner, radial progress donut, subtle breathing tint on unselected Hub rows/tiles & Top Bar tab, Peek gutter rail & shimmer capsule bar) |
| `GREEN` | `#a6e3a1` | `done` status (calm static check), open/attached `●` dot & local host icon |
| `MAUVE` | `#cba6f7` | Active idle Top Bar tab, remote host pill, remote session cap & unboxed Inbox shortcut digits `1..9` |
| `PEACH` | `#fab387` | Boxed Session/Pane shortcut digits `1..9`, folder path chip & Claude program icon |
| `TILE_BG` / `INBOX_BG` | `#181825` / `#141420` | Default elevated Session/Pane card surface (`TILE_BG`) & recessed 3-row Inbox feed card surface (`INBOX_BG`) over Kitty transparent outer glass (`Color::Reset`) |
| `OV1` / `OV0` | `#7f849c` / `#6c7086` | Detached `○` dot, `idle` state, muted metadata, split-layout map on idle tabs & unfocused `VG_GUTTER_BAR` |

## 2. State Parity Matrix

| State | Glyph | Color | Pulse (30 FPS period) | Hub Surface Pulse (`surface_bg` / `status_card_bg`) | Top Bar Inactive Tab | Floating Toast |
|---|---|---|---|---|---|---|
| `idle` | `·` | `OV0` | None (static) | Static `TILE_BG` (`INBOX_BG` in Inbox) | `SURFACE0` cap, `TILE_BG` body | Bell (`BLUE`) fallback |
| `working` | Orbital comet (`U+100010..=U+10001F`) + radial donut (`U+100028..=U+100038`) when progress present | `BLUE` | Yes (`36` frames = 1.2s) | Subtle blue breathe on unselected rows/tiles; Peek `VG_GUTTER_BAR` breathes on `TILE_BG`; Peek capsule progress bar shimmers | `OV1` cap, soft pulsing blue body, orbital spinner + 1-cell donut | Bell (`BLUE`) fallback |
| `done` | `ICON_CHECK` (`\u{f00c}`) | `GREEN` | None (static) | Static `TILE_BG` (`INBOX_BG` in Inbox) | `OV1` cap, `TILE_BG` body, green `✓` | Green glass border + `✓` + hairline countdown bar |
| `blocked` | Sonar radar beacon (`U+100020..=U+100027`) | `YELLOW` | Yes (`42` frames = 1.4s) | Breathing `YELLOW` tint on rows/tiles/Peek + pulsing `VG_GUTTER_BAR` | Pulsing yellow cap & body + sonar beacon | Yellow glass border + sonar beacon + hairline countdown bar |
| `error` | Sonar radar beacon (`U+100020..=U+100027`) | `RED` | Yes (`30` frames = 1.0s) | Breathing `RED` tint on rows/tiles/Peek + pulsing `VG_GUTTER_BAR` | Pulsing red cap & body + sonar beacon | Red glass border + sonar beacon + hairline countdown bar |

## 3. Animation Cadence & Zero-Idle-CPU

- **Top Bar**: 30 FPS (`33 ms` tick, `frame += 1` mod `1260`).
- **Hub**: 30 FPS (`33 ms` tick, `frame += 1` mod `1260`) — silky-smooth orbital spinner, sonar radar rings, and Peek progress shimmer while open; drops straight to **0 FPS** when hidden or idle.
- **Floating Toast**: Transient 30 FPS (`33 ms` tick) only while a toast is visible so the bottom-border hairline countdown drains smoothly in sync with Boss's auto-hide timer (`duration_ms`, default `6000 ms` for `blocked`/`error`, `3500 ms` for `done`) and urgent sonar rings pulse; drops immediately to **0 FPS** (`poll_events(None)`) when hidden or expired.
- **Phase alignment**: `LCM(30, 36, 42) = 1260`, so all three pulses wrap cleanly with zero phase jump.
- **Idle sleep**: Both Hub (`has_animated_entries`) and Top Bar (`is_animated`) gate ticks on `T::is_pulsing_state` (`working` | `blocked` | `error`) + `connecting` machines, dropping to **0 FPS** when everything is `idle` or `done`.

## 4. Layout & Surface Invariants

1. **Glass layering & independent Hub boxes**: Left column (`20%`, max `28`) stacks two independent rounded glass boxes — **Sessions** (`ICON_SESSIONS`) on top and **Inbox** (`ICON_PROGRAMS`) below — alongside **Panes** (`36%`, max `54`) and **Peek** (`44%`), each drawn with `T::draw_glass_frame` (`U+100008..=U+10000D`, `Color::Reset` canvas, 1-col gap at `cols >= 64`). Only the actively focused box's border glows `CYAN`. Sessions use elevated 3-row `TILE_BG` cards with boxed `PEACH` digits; Inbox uses 3-row recessed `INBOX_BG` cards with unboxed `MAUVE` digits and a pulsing col-0 status rail (`T::inbox_gutter`). The Host Bar (row 0, multi-host) and Action Bar (bottom row) float cleanly above and below with no outer double-box wrapper.
2. **92-slot Kitty Glyph Protocol (`25a1`, `fmt=vg`) Atlas (`U+100000..=U+10005B`)**:
   - Registered once per session in `TuiHost::enter` (`reply=0`) and cleared on exit (`GLYPH_PROTOCOL_CLEAR`); animations only swap codepoints and SGR `fg` with zero runtime re-registration.
   - `U+100000..=U+100005`: Multi-row rounded card caps with top glass rim highlight and soft bottom drop shadow (`T::card_cap_top` / `T::card_cap_bot`).
   - `U+100006..=U+100007`: 1-row rounded-rect pill/button/tab endcaps with curved top sheen and flat internal seam (`T::pill_left` / `T::pill_right`).
   - `U+100008..=U+10000D`: Precision uniform-weight glass frame corners & edges (`T::draw_glass_frame`).
   - `U+10000E`, `U+100059..=U+10005B`: Rounded glowing selection gutter (`VG_GUTTER_BAR` for 1-row) and seamless multi-row glowing vertical rail (`VG_RAIL_TOP` / `VG_RAIL_MID` / `VG_RAIL_BOT` via `T::rail_char` for Peek & tall tiles).
   - `U+10000F`, `U+100039`: Curved sub-agent tree branch connectors (`VG_TREE_END`, `VG_TREE_TEE`).
   - `U+100010..=U+10001F`: 16-frame Orbital Comet Spinner (`T::spinner_glyph`).
   - `U+100020..=U+100027`: 8-frame Sonar Radar Beacon (`T::sonar_glyph`).
   - `U+100028..=U+100038`: 17-step Radial Progress Donut (`T::donut_glyph`) used on Top Bar tabs, Hub Programs rows, Hub Pane tiles, and Peek sub-agents.
   - `U+10003A..=U+100047`: Sub-cell 1/8-increment capsule progress bar + specular shimmer (`T::progress_bar_spans`) used in Peek.
   - `U+100048..=U+10004F`: Top Bar 1:1 Tab Split-Layout Maps (`2h`, `2v`, `3l`, `3r`, `3t`, `3b`, `4g`, `multi` via `T::split_map_glyph`) shown **only** on non-zoomed Top Bar tabs with `> 1` pane (never on Hub Session rows, which can contain multiple tabs with distinct split trees).
   - `U+100050..=U+100058`: Hairline Floating Toast bottom-border countdown segments (`0/8..=8/8` via `T::draw_glass_frame_with_countdown`).
   - `U+10005C..=U+1003FF` (932 slots): Reserved for future custom vector icon sets; existing Nerd Font program/UI icons remain intact.
3. **Transparent status backgrounds**: Status icons, labels, and `kind` tags always paint directly on their parent card's `bg` — never inside nested tinted boxes. Filled pills are reserved for interactive buttons, metadata chips (`● t1`, folder path), and Toast `+N` overflow count.
4. **At most one `VG_GUTTER_BAR` per row or tile**: Selected items render a single `VG_GUTTER_BAR` via `T::box_gutter` (Sessions/Panes) or `T::inbox_gutter` (Inbox). Unselected Sessions/Panes display boxed `PEACH` shortcut digits `1..9` (with unselected `blocked`/`error` Pane tiles adding a pulsing col-0 rail via `T::rail_char`); unselected Inbox cards display unboxed `MAUVE` digits with a pulsing col-0 `VG_GUTTER_BAR` rail on active (`blocked`/`error`/`working`) states.
5. **Hub Host Bar**: Shown floating on row 0 when `machines.len() > 1` with invariant-width two-tone rounded host pills on the left and right-aligned global status counts. `[` and `]` keys cycle machines without visual bracket chrome.
6. **Kitty PUA & live ANSI cell fidelity**:
   - Every Nerd Font icon constant and wide `fmt=vg` icon helper (`spinner_glyph`, `sonar_glyph`, `donut_glyph`, `split_map_glyph`) carries a trailing space (2 Kitty cells) and uses `T::icon_gap` / `T::icon_text` before text.
   - Seamless structural `fmt=vg` chrome uses `vb=0,0,100,400;fit=stretch`; circular/icon-like `fmt=vg` glyphs (`spinner`, `sonar`, `donut`, `split-map`) use `vb=0,0,100,145;fit=contain` (`desired_cells = 2` across all monospace font aspect ratios `1.46..2.89`) so they render at full font cap-height matching Nerd Font icons.
   - `T::is_pua` covers 2-cell Nerd Font PUA ranges **excluding** 1-cell Powerline connectors (`0xE0B0..=0xE0D7`), the Glyph Protocol block (`0x100000..=0x1003FF`), and non-PUA blocks (emoji, fullwidth CJK).
   - Live ANSI Peek (`src/hub/ansi.rs`) replays `win.as_text(as_ansi=True)` cell-for-cell without injecting synthetic spaces.

## 5. Required Shared Primitives (`src/theme.rs`)

Prefer reusing these helpers instead of hand-formatting spans:
- `T::is_pulsing_state(state)` — single gate for animation loops (Hub + Bar).
- `T::pulse_state(state, frame)` / `T::pulse_color(state, frame)` — unified breathing phase & fg color.
- `T::state_color(state)` / `T::state_glyph(state, frame)` — canonical color + orbital/sonar/check glyph per state.
- `T::spinner_glyph(frame)` / `T::sonar_glyph(state, frame)` / `T::donut_glyph(progress)` / `T::split_map_glyph(kind)` — 2-cell `fmt=vg` status & layout indicators.
- `T::rail_char(idx, total)` — seamless 1-row (`VG_GUTTER_BAR`) or multi-row (`VG_RAIL_TOP/MID/BOT`) glowing vertical rail.
- `T::progress_bar_spans(progress, width, color, bg, frame, shimmer)` — sub-cell capsule progress bar with specular shimmer.
- `T::status_accent(state)` / `T::status_card_bg(state, frame)` / `T::surface_bg(...)` / `T::surface_bg_with_base(...)` — alert-only surface tinting over `TILE_BG` or `INBOX_BG`.
- `T::draw_glass_frame(...)` / `T::draw_glass_frame_with_countdown(...)` — shared precision SVG rounded glass box (with optional hairline Toast countdown bottom border).
- `T::card_cap_top(width, bg)` / `T::card_cap_bot(width, bg)` — glass-rim + drop-shadow rounded card caps.
- `T::pill_left(bg)` / `T::pill_right(bg)` — curved-sheen rounded-rect pill endcaps.
- `T::box_gutter(...)` / `T::inbox_gutter(...)` — unified single-`VG_GUTTER_BAR` selection gutter with boxed `PEACH` (Sessions/Panes) or unboxed `MAUVE` + col-0 rail (Inbox) digits.
- `T::icon_gap(icon)` / `T::icon_text(icon, label)` — Kitty-safe 2-cell PUA & wide-`vg` spacing.
- `T::state_spans(...)` / `T::kind_spans(kind, bg)` — transparent inline status & `kind` atoms.
