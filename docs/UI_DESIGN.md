# Kitty Herdr — UI Design Spec

Single source of visual truth across all three TUI surfaces: **Hub** (`src/hub/`), **Top Bar** (`src/bar/`), and **Floating Toast** (`src/toast/`). Every shared token and atom lives in `src/theme.rs` (Catppuccin Mocha Glass Minimal).

## 1. One Color = One Meaning

| Token | Hex | Semantic Role |
|---|---|---|
| `CYAN` | `#94e2d5` | Focused selection (`▎` bar, focused card tint & active Hub pane box border) |
| `SURFACE0` | `#313244` | Unfocused selection background & inactive Top Bar tab index cap |
| `YELLOW` | `#f9e2af` | `blocked` status (pulsing glyph + alert surface tint) & `ICON_CMD` (`kind` icon) |
| `RED` | `#f38ba8` | `error` status (pulsing glyph + alert surface tint), offline host tint & delete hover |
| `BLUE` | `#89b4fa` | `working` status (pulsing spinner, subtle breathing tint on unselected Hub rows/tiles & Top Bar tab, Peek `▎` rail) |
| `GREEN` | `#a6e3a1` | `done` status (calm static check), open/attached `●` dot & local host icon |
| `MAUVE` | `#cba6f7` | Active idle Top Bar tab, remote host pill & remote session cap |
| `PEACH` | `#fab387` | Shortcut digits `1..9`, folder path chip & Claude program icon |
| `TILE_BG` | `#181825` | Default card/tile surface over Kitty transparent outer glass (`Color::Reset`) |
| `OV1` / `OV0` | `#7f849c` / `#6c7086` | Detached `○` dot, `idle` state, muted metadata & unfocused `▎` |

## 2. State Parity Matrix

| State | Glyph | Color | Pulse (30 FPS period) | Hub Surface Pulse (`surface_bg` / `status_card_bg`) | Top Bar Inactive Tab | Floating Toast |
|---|---|---|---|---|---|---|
| `idle` | `·` | `OV0` | None (static) | Static `TILE_BG` | `SURFACE0` cap, `TILE_BG` body | Bell (`BLUE`) fallback |
| `working` | `⠋..⠏` | `BLUE` | Yes (`36` frames = 1.2s) | Subtle blue breathe on unselected rows/tiles; Peek `▎` rail breathes on `TILE_BG` | `OV1` cap, soft pulsing blue body | Bell (`BLUE`) fallback |
| `done` | `ICON_CHECK` (`\u{f00c}`) | `GREEN` | None (static) | Static `TILE_BG` | `OV1` cap, `TILE_BG` body, green `✓` | Green border + `✓` |
| `blocked` | `ICON_WARN` (`\u{f071}`) | `YELLOW` | Yes (`42` frames = 1.4s) | Breathing `YELLOW` tint on rows/tiles/Peek + pulsing `▎` rail | Pulsing yellow cap & body + `⚠` | Yellow border + `⚠` |
| `error` | `ICON_ERR` (`\u{ea87}`) | `RED` | Yes (`30` frames = 1.0s) | Breathing `RED` tint on rows/tiles/Peek + pulsing `▎` rail | Pulsing red cap & body + `⊗` | Red border + `⊗` |

## 3. Animation Cadence & Zero-Idle-CPU

- **Top Bar**: 30 FPS (`33 ms` tick, `frame += 1` mod `1260`).
- **Hub**: 10 FPS (`100 ms` tick, `frame += 3` mod `1260`) — identical wall-clock pulse & spinner speed to Top Bar at 3× lower redraw cost.
- **Floating Toast**: Event-driven, 0 FPS (transient notification).
- **Phase alignment**: `LCM(30, 36, 42) = 1260`, so all three pulses wrap with zero visual jump.
- **Idle sleep**: Both Hub (`has_animated_entries`) and Top Bar (`is_animated`) gate ticks on `T::is_pulsing_state` (`working` | `blocked` | `error`) + `connecting` machines, dropping to **0 FPS** when everything is `idle` or `done`.

## 4. Layout & Surface Invariants

1. **Glass layering & 3 independent Hub boxes**: Sessions/Programs (`20%`, max `28`), Panes (`36%`, max `54`), and Peek (`44%`) each live inside their own rounded glass box (`T::draw_glass_frame`, `Color::Reset` canvas, 1-col gap at `cols >= 64`) with the active column highlighted in `CYAN`. The Host Bar (row 0, multi-host) and Action Bar (bottom row) float cleanly above and below with no outer double-box wrapper.
2. **Rounded cards & rounded-rect pills**:
   - Multi-row cards (Sessions, Programs, Pane Tiles, Peek) use `T::card_cap_top` / `T::card_cap_bot` (`U+100000..=U+100005`).
   - All 1-row buttons, chips, Host pills, Top Bar tabs/pills, and Toast badges use `T::pill_left` / `T::pill_right` (`U+100006` / `U+100007`, rounded-rect outer caps with flat internal seam, 0 extra columns). All 8 Kitty Glyph Protocol (`25a1`, `fmt=vg`) glyphs are registered automatically in `TuiHost::enter` and cleared on exit.
3. **Transparent status backgrounds**: Status icons, labels, and `kind` tags always paint directly on their parent card's `bg` — never inside nested tinted boxes. Filled pills are reserved for interactive buttons, metadata chips (`● t1`, folder path), and Toast `+N` overflow count.
4. **At most one `▎` per row or tile**: Selected items render a single `▎` via `T::box_gutter`. Unselected items display shortcut digit `1..9`; only unselected `blocked`/`error` Pane tiles add a subtle pulsing col-0 edge rail.
5. **Hub Host Bar**: Shown floating on row 0 when `machines.len() > 1` with invariant-width two-tone rounded host pills on the left and right-aligned global status counts. `[` and `]` keys cycle machines without visual bracket chrome.
6. **Kitty PUA & live ANSI cell fidelity**:
   - Every Nerd Font icon constant in `src/theme.rs` carries a trailing space (2 Kitty cells) and uses `T::icon_gap` / `T::icon_text` before text; 1-cell Braille spinners add no extra gap.
   - `T::is_pua` covers 2-cell Nerd Font PUA ranges **excluding** 1-cell Powerline connectors (`0xE0B0..=0xE0D7`), the Glyph Protocol block (`0x100000..=0x1003FF`), and non-PUA blocks (emoji, fullwidth CJK).
   - Live ANSI Peek (`src/hub/ansi.rs`) replays `win.as_text(as_ansi=True)` cell-for-cell without injecting synthetic spaces.

## 5. Required Shared Primitives (`src/theme.rs`)

Prefer reusing these helpers instead of hand-formatting spans:
- `T::is_pulsing_state(state)` — single gate for animation loops (Hub + Bar).
- `T::pulse_state(state, frame)` / `T::pulse_color(state, frame)` — unified breathing phase & fg color.
- `T::state_color(state)` / `T::state_glyph(state, frame)` — canonical color + glyph per state.
- `T::status_accent(state)` / `T::status_card_bg(state)` / `T::surface_bg(...)` — alert-only surface tinting.
- `T::draw_glass_frame(...)` — shared rounded glass box (`╭─ ... ─╮ / │ ... │ / ╰───╯`).
- `T::card_cap_top(width, bg)` / `T::card_cap_bot(width, bg)` — Kitty Glyph Protocol SVG rounded card caps.
- `T::pill_left(bg)` / `T::pill_right(bg)` — Kitty Glyph Protocol SVG rounded-rect pill endcaps.
- `T::box_gutter(...)` — unified single-`▎` selection / `PEACH` shortcut-digit gutter.
- `T::icon_gap(icon)` / `T::icon_text(icon, label)` — Kitty-safe PUA spacing.
- `T::state_spans(...)` / `T::kind_spans(kind, bg)` — transparent inline status & `kind` atoms.
