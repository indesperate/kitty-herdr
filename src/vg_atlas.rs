// Kitty Glyph Protocol (25a1, fmt=vg) UI glyph atlas in reserved PUA-B:
// - U+100000..=U+10005D (94 slots): base glass chrome, animations, donuts, base split maps, slim-capsule mid 0/8..=8/8, rails & attach/detach.
// - U+10005E..=U+100072 (21 slots): Lucide fg-tinted UI chrome icons (src/icons.rs).
// - U+100073..=U+10009B (41 slots) & U+1000E8..=U+1000ED (6 slots): full-color Rex 5:4 capsule program icons (src/icons.rs).
// - U+10009C..=U+1000A7 (12 slots): Top Bar pill-rail sentinels/1-row fallbacks + 2-row attached tab caps & bottom hairline rule.
// - U+1000A8..=U+1000AA (3 slots): Hidden/Daemon session Ghost icon, Search magnifying glass & Unseen attention Eye.
// - U+1000AB..=U+1000BC (18 slots): Slim Inset Capsule Progress Bar rounded endcaps (0/8..=8/8 L & R).
// - U+1000BD..=U+1000E7 (43 slots): Focus-aware split-layout variants & 3h/3v/4l/4r/4t/4b/4h/4v maps.
// - U+1000EE (1 slot): Chrome Seamless 1px vertical hairline tab divider (`VG_TAB_DIV`).
// - U+1000EF..=U+1000F0 (2 slots): Frost Terminal fallback (`ICON_PROG_TERM`) & `sleep` (`ICON_PROG_SLEEP`) Rex 5:4 capsules.
// - U+1000F1..=U+1000FF (15 slots): reserved for future static UI glyphs.
// - U+100100..=U+1003FB (764 slots: 64×2c solo + 64×4c 2-pane + 76×5c 3-pane): dynamic Top Bar Rex 5:4 capsule icon stacks (src/bar/stack.rs).
//
// Sizing contract (verified against kitty/fonts.c):
// - Seamless structural chrome uses `vb=0,0,100,400;fit=stretch` so adjacent cells join with
//   zero subpixel gaps and always stay 1 cell wide (0.25 aspect ratio <= cell aspect ratio).
// - Circular & icon-like glyphs (spinner, sonar, donut, split-map, attach/detach, ghost,
//   search, eye, Lucide & brand icons) use `vb=0,0,100,145;fit=contain` (0.690 aspect ratio ->
//   `desired_cells = 2` for every monospace font with aspect 1.46..2.89), carried with a trailing
//   ASCII space (matching Nerd Font 2-cell icons) so they render at full font cap-height instead of
//   half-size dots.

use crate::protocol::SplitKind;

// 1. Glass-rim + drop-shadow rounded card caps & pill endcaps (U+100000..=U+100007).
pub const VG_CAP_TL: char = '\u{100000}';
pub const VG_CAP_TR: char = '\u{100001}';
pub const VG_CAP_BL: char = '\u{100002}';
pub const VG_CAP_BR: char = '\u{100003}';
pub const VG_CAP_TOP: char = '\u{100004}';
pub const VG_CAP_BOT: char = '\u{100005}';
pub const VG_BTN_L: char = '\u{100006}';
pub const VG_BTN_R: char = '\u{100007}';

// 2. Precision glass frame, glowing rounded gutter bar & curved tree end (U+100008..=U+10000F).
pub const VG_FRAME_TL: char = '\u{100008}';
pub const VG_FRAME_TR: char = '\u{100009}';
pub const VG_FRAME_BL: char = '\u{10000A}';
pub const VG_FRAME_BR: char = '\u{10000B}';
pub const VG_FRAME_H: char = '\u{10000C}';
pub const VG_FRAME_V: char = '\u{10000D}';
pub const VG_GUTTER_BAR: char = '\u{10000E}';
pub const VG_TREE_END: char = '\u{10000F}';

// 3. 16-frame Running Indicator — 3-dot pulsing wave default, orbital comet via KITTY_HERDR_SPINNER=orbital (U+100010..=U+10001F).
pub const VG_SPINNER_BASE: u32 = 0x100010;
pub const VG_SPINNER_COUNT: usize = 16;

// 4. 8-frame Sonar Radar Beacon for blocked/error alerts (U+100020..=U+100027).
pub const VG_SONAR_BASE: u32 = 0x100020;
pub const VG_SONAR_COUNT: usize = 8;

// 5. 17-step Radial Progress Donut 0%..100% (U+100028..=U+100038).
pub const VG_DONUT_BASE: u32 = 0x100028;
pub const VG_DONUT_STEPS: usize = 16; // 0..=16 inclusive = 17 glyphs

// 6. Curved sub-agent tree mid-branch `├` (U+100039).
pub const VG_TREE_TEE: char = '\u{100039}';

// 7. Sub-cell Capsule Progress Bar + Shimmer (U+10003A..=U+100047, 14 slots).
pub const VG_PROG_L_EMPTY: char = '\u{10003A}';
pub const VG_PROG_L_FULL: char = '\u{10003B}';
pub const VG_PROG_R_EMPTY: char = '\u{10003C}';
pub const VG_PROG_R_FULL: char = '\u{10003D}';
pub const VG_PROG_MID_BASE: u32 = 0x10003E; // 9 glyphs: 0/8..=8/8 (U+10003E..=U+100046)
pub const VG_PROG_SHIMMER: char = '\u{100047}';

// 8. Top Bar 1:1 Tab Split-Layout Maps: base slot-0 + uniform `multi` (U+100048..=U+10004F);
//    additional focus slots & 3h/3v/4l/4r/4t/4b/4h/4v maps continue at U+1000BD..=U+1000E7.
pub const VG_SPLIT_2H: char = '\u{100048}';
pub const VG_SPLIT_2V: char = '\u{100049}';
pub const VG_SPLIT_3L: char = '\u{10004A}';
pub const VG_SPLIT_3R: char = '\u{10004B}';
pub const VG_SPLIT_3T: char = '\u{10004C}';
pub const VG_SPLIT_3B: char = '\u{10004D}';
pub const VG_SPLIT_4G: char = '\u{10004E}';
pub const VG_SPLIT_MULTI: char = '\u{10004F}';

// 9. Slim Inset Capsule Progress Bar for Floating Toast (27 slots: 0/8..=8/8 middle segments in
//    U+100050..=U+100058 + 0/8..=8/8 rounded left/right endcaps in U+1000AB..=U+1000BC, 1-cell stretch).
pub const VG_SLIM_PROG_MID_BASE: u32 = 0x100050; // 9 glyphs: 0/8..=8/8 (U+100050..=U+100058)

// 10. Seamless multi-row glowing vertical rail segments for Peek & tall tiles (U+100059..=U+10005B).
pub const VG_RAIL_TOP: char = '\u{100059}';
pub const VG_RAIL_MID: char = '\u{10005A}';
pub const VG_RAIL_BOT: char = '\u{10005B}';

// 11. Attached / Detached chain-link icons (U+10005C..=U+10005D, 2-cell cap-height icons).
pub const VG_ATTACHED: char = '\u{10005C}';
pub const VG_DETACHED: char = '\u{10005D}';
pub const ICON_ATTACHED: &str = "\u{10005C} ";
pub const ICON_DETACHED: &str = "\u{10005D} ";

// 13. Top Bar pill-rail sentinels / 1-row fallbacks + attached 2-row tab top caps & bottom hairline rule (U+10009C..=U+1000A7, 1-cell stretch).
// `VG_BTN_L_RAIL` and `VG_BTN_L_DONE` serve both as 1-row pill left caps (with CYAN/GREEN rails)
// and as logical sentinels rewritten by `theme::render_attached_tab_bar` into 2-row `VG_TAB_*_CYAN`/`GREEN` caps.
pub const VG_BTN_L_RAIL: char = '\u{10009C}';
pub const VG_TAB_TL: char = '\u{10009D}';
pub const VG_TAB_TOP: char = '\u{10009E}';
pub const VG_TAB_TR: char = '\u{10009F}';
pub const VG_TAB_TL_CYAN: char = '\u{1000A0}';
pub const VG_TAB_TOP_CYAN: char = '\u{1000A1}';
pub const VG_TAB_TR_CYAN: char = '\u{1000A2}';
pub const VG_TAB_RULE: char = '\u{1000A3}';
pub const VG_TAB_TL_GREEN: char = '\u{1000A4}';
pub const VG_TAB_TOP_GREEN: char = '\u{1000A5}';
pub const VG_TAB_TR_GREEN: char = '\u{1000A6}';
pub const VG_BTN_L_DONE: char = '\u{1000A7}';

// 14. Hidden / Daemon session Ghost icon (U+1000A8), Search magnifying glass (U+1000A9),
//     and Rex Signature Blue glossy Unseen dot (U+1000AA).
pub const VG_GHOST: char = '\u{1000A8}';
pub const ICON_GHOST: &str = "\u{1000A8} ";
pub const VG_SEARCH: char = '\u{1000A9}';
pub const ICON_SEARCH: &str = "\u{1000A9} ";
pub const VG_UNSEEN_DOT: char = '\u{1000AA}';
pub const ICON_UNSEEN: &str = "\u{1000AA} ";

// 15. Slim Inset Capsule Progress Bar rounded endcaps (18 slots: 0/8..=8/8 left in
//     U+1000AB..=U+1000B3 and 0/8..=8/8 right in U+1000B4..=U+1000BC, 1-cell stretch).
pub const VG_SLIM_PROG_L_BASE: u32 = 0x1000AB; // 9 glyphs: 0/8..=8/8 (U+1000AB..=U+1000B3)
pub const VG_SLIM_PROG_R_BASE: u32 = 0x1000B4; // 9 glyphs: 0/8..=8/8 (U+1000B4..=U+1000BC)
#[cfg(test)]
pub const VG_SLIM_PROG_L_EMPTY: char = '\u{1000AB}';
#[cfg(test)]
pub const VG_SLIM_PROG_L_FULL: char = '\u{1000B3}';
#[cfg(test)]
pub const VG_SLIM_PROG_R_EMPTY: char = '\u{1000B4}';
#[cfg(test)]
pub const VG_SLIM_PROG_R_FULL: char = '\u{1000BC}';

// 16. Focus-aware split-layout variants & extended topologies (U+1000BD..=U+1000E7, 43 slots).
pub const VG_SPLIT_EXTRA_FIRST_CP: u32 = 0x1000BD;

const SPLIT_BASE_SLOTS: [(char, SplitKind, Option<usize>); 8] = [
    (VG_SPLIT_2H, SplitKind::H2, Some(0)),
    (VG_SPLIT_2V, SplitKind::V2, Some(0)),
    (VG_SPLIT_3L, SplitKind::L3, Some(0)),
    (VG_SPLIT_3R, SplitKind::R3, Some(0)),
    (VG_SPLIT_3T, SplitKind::T3, Some(0)),
    (VG_SPLIT_3B, SplitKind::B3, Some(0)),
    (VG_SPLIT_4G, SplitKind::G4, Some(0)),
    (VG_SPLIT_MULTI, SplitKind::Multi, None),
];

const SPLIT_EXTRA_SLOTS: [(SplitKind, usize); 43] = [
    (SplitKind::H2, 1),
    (SplitKind::V2, 1),
    (SplitKind::L3, 1),
    (SplitKind::L3, 2),
    (SplitKind::R3, 1),
    (SplitKind::R3, 2),
    (SplitKind::T3, 1),
    (SplitKind::T3, 2),
    (SplitKind::B3, 1),
    (SplitKind::B3, 2),
    (SplitKind::G4, 1),
    (SplitKind::G4, 2),
    (SplitKind::G4, 3),
    (SplitKind::H3, 0),
    (SplitKind::H3, 1),
    (SplitKind::H3, 2),
    (SplitKind::V3, 0),
    (SplitKind::V3, 1),
    (SplitKind::V3, 2),
    (SplitKind::L4, 0),
    (SplitKind::L4, 1),
    (SplitKind::L4, 2),
    (SplitKind::L4, 3),
    (SplitKind::R4, 0),
    (SplitKind::R4, 1),
    (SplitKind::R4, 2),
    (SplitKind::R4, 3),
    (SplitKind::T4, 0),
    (SplitKind::T4, 1),
    (SplitKind::T4, 2),
    (SplitKind::T4, 3),
    (SplitKind::B4, 0),
    (SplitKind::B4, 1),
    (SplitKind::B4, 2),
    (SplitKind::B4, 3),
    (SplitKind::H4, 0),
    (SplitKind::H4, 1),
    (SplitKind::H4, 2),
    (SplitKind::H4, 3),
    (SplitKind::V4, 0),
    (SplitKind::V4, 1),
    (SplitKind::V4, 2),
    (SplitKind::V4, 3),
];

pub const VG_SPLIT_EXTRA_LAST_CP: u32 =
    VG_SPLIT_EXTRA_FIRST_CP + SPLIT_EXTRA_SLOTS.len() as u32 - 1;

// 17. Chrome Seamless 1px vertical hairline tab divider (U+1000EE, 1-cell stretch).
pub const VG_TAB_DIV: char = '\u{1000EE}';

#[cfg(test)]
pub const VG_LAST_REGISTERED_CP: u32 = crate::icons::VG_PROG_EXT2_LAST_CP;

/// Whether `c` is any Top Bar split-layout map glyph (`U+100048..=U+10004F` or `U+1000BD..=U+1000E7`).
pub fn is_split_map_char(c: char) -> bool {
    matches!(
        c as u32,
        0x100048..=0x10004F | VG_SPLIT_EXTRA_FIRST_CP..=VG_SPLIT_EXTRA_LAST_CP
    )
}

/// Resolve the focus-aware `fmt=vg` split-layout glyph for `(kind, focus_slot)`.
pub fn split_map_vg_char(kind: SplitKind, focus: Option<usize>) -> char {
    if kind == SplitKind::Multi {
        return VG_SPLIT_MULTI;
    }
    let slot = focus.unwrap_or(0);
    let cp = match (kind, slot) {
        (SplitKind::H2, 0) => VG_SPLIT_2H as u32,
        (SplitKind::H2, _) => VG_SPLIT_EXTRA_FIRST_CP,
        (SplitKind::V2, 0) => VG_SPLIT_2V as u32,
        (SplitKind::V2, _) => VG_SPLIT_EXTRA_FIRST_CP + 1,
        (SplitKind::L3, 0) => VG_SPLIT_3L as u32,
        (SplitKind::L3, s) => VG_SPLIT_EXTRA_FIRST_CP + 2 + (s - 1).min(1) as u32,
        (SplitKind::R3, 0) => VG_SPLIT_3R as u32,
        (SplitKind::R3, s) => VG_SPLIT_EXTRA_FIRST_CP + 4 + (s - 1).min(1) as u32,
        (SplitKind::T3, 0) => VG_SPLIT_3T as u32,
        (SplitKind::T3, s) => VG_SPLIT_EXTRA_FIRST_CP + 6 + (s - 1).min(1) as u32,
        (SplitKind::B3, 0) => VG_SPLIT_3B as u32,
        (SplitKind::B3, s) => VG_SPLIT_EXTRA_FIRST_CP + 8 + (s - 1).min(1) as u32,
        (SplitKind::G4, 0) => VG_SPLIT_4G as u32,
        (SplitKind::G4, s) => VG_SPLIT_EXTRA_FIRST_CP + 10 + (s - 1).min(2) as u32,
        (SplitKind::H3, s) => VG_SPLIT_EXTRA_FIRST_CP + 13 + s.min(2) as u32,
        (SplitKind::V3, s) => VG_SPLIT_EXTRA_FIRST_CP + 16 + s.min(2) as u32,
        (SplitKind::L4, s) => VG_SPLIT_EXTRA_FIRST_CP + 19 + s.min(3) as u32,
        (SplitKind::R4, s) => VG_SPLIT_EXTRA_FIRST_CP + 23 + s.min(3) as u32,
        (SplitKind::T4, s) => VG_SPLIT_EXTRA_FIRST_CP + 27 + s.min(3) as u32,
        (SplitKind::B4, s) => VG_SPLIT_EXTRA_FIRST_CP + 31 + s.min(3) as u32,
        (SplitKind::H4, s) => VG_SPLIT_EXTRA_FIRST_CP + 35 + s.min(3) as u32,
        (SplitKind::V4, s) => VG_SPLIT_EXTRA_FIRST_CP + 39 + s.min(3) as u32,
        (SplitKind::Multi, _) => VG_SPLIT_MULTI as u32,
    };
    char::from_u32(cp).unwrap_or(VG_SPLIT_MULTI)
}

pub const GLYPH_PROTOCOL_CLEAR: &str = "\x1b_25a1;c;reply=0\x1b\\";

fn push_vg(out: &mut String, cp: u32, vb: &str, fit: &str, layers: &str) {
    use std::fmt::Write as _;
    let _ = write!(
        out,
        "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb={vb};fit={fit};{layers}\x1b\\"
    );
}

fn svg_arc_cw(cx: f64, cy: f64, r: f64, start_deg: f64, sweep_deg: f64) -> String {
    let a0 = start_deg.to_radians();
    let a1 = (start_deg + sweep_deg).to_radians();
    let x0 = cx + r * a0.sin();
    let y0 = cy - r * a0.cos();
    let x1 = cx + r * a1.sin();
    let y1 = cy - r * a1.cos();
    let large = usize::from(sweep_deg > 180.0);
    format!("M{x0:.1} {y0:.1} A{r:.1} {r:.1} 0 {large} 1 {x1:.1} {y1:.1}")
}

fn svg_circle(cx: f64, cy: f64, r: f64) -> String {
    let top = cy - r;
    let bot = cy + r;
    format!(
        "M{cx:.1} {top:.1} A{r:.1} {r:.1} 0 1 1 {cx:.1} {bot:.1} A{r:.1} {r:.1} 0 1 1 {cx:.1} {top:.1}"
    )
}

pub(crate) fn svg_rrect(x: f64, y: f64, w: f64, h: f64, rad: f64) -> String {
    let r = rad.min(w * 0.5).min(h * 0.5);
    let x1 = x + w;
    let y1 = y + h;
    format!(
        "M{:.1} {:.1} H{:.1} A{r:.1} {r:.1} 0 0 1 {:.1} {:.1} V{:.1} A{r:.1} {r:.1} 0 0 1 {:.1} {:.1} H{:.1} A{r:.1} {r:.1} 0 0 1 {:.1} {:.1} V{:.1} A{r:.1} {r:.1} 0 0 1 {:.1} {:.1} Z",
        x + r,
        y,
        x1 - r,
        x1,
        y + r,
        y1 - r,
        x1 - r,
        y1,
        x + r,
        x,
        y1 - r,
        y + r,
        x + r,
        y
    )
}

fn rot_m45(x: f64, y: f64) -> (f64, f64) {
    let dx = x - 50.0;
    let dy = y - 72.5;
    let k = std::f64::consts::FRAC_1_SQRT_2;
    (50.0 + (dx + dy) * k, 72.5 + (dy - dx) * k)
}

fn svg_link_u(x_open: f64, x_arc: f64, r: f64, sweep: u8) -> String {
    let (x0, y0) = rot_m45(x_open, 72.5 - r);
    let (x1, y1) = rot_m45(x_arc, 72.5 - r);
    let (x2, y2) = rot_m45(x_arc, 72.5 + r);
    let (x3, y3) = rot_m45(x_open, 72.5 + r);
    format!(
        "M{x0:.1} {y0:.1} L{x1:.1} {y1:.1} A{r:.1} {r:.1} 0 0 {sweep} {x2:.1} {y2:.1} L{x3:.1} {y3:.1}"
    )
}

fn svg_rot_line(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    let (ax, ay) = rot_m45(x0, y0);
    let (bx, by) = rot_m45(x1, y1);
    format!("M{ax:.1} {ay:.1} L{bx:.1} {by:.1}")
}

/// Build APC registration sequences for the full 238-slot `fmt=vg` glyph atlas
/// (`U+100000..=U+1000ED`) using default `0.50` font cell aspect ratio.
#[cfg(test)]
pub fn vg_ui_glyph_registrations() -> String {
    vg_ui_glyph_registrations_for_aspect(0.50)
}

/// Build APC registration sequences for the full 238-slot `fmt=vg` glyph atlas
/// (`U+100000..=U+1000ED`: base chrome/animation/attach glyphs, 21 Lucide UI and 47 full-color
/// Rex 5:4 capsules sized to `cell_aspect`, 12 Top Bar pill-rail & attached 2-row tab cap/rule
/// glyphs, Ghost/Search/Eye, 27-glyph slim inset capsule progress bar, and 43 focus-aware
/// split-layout map variants), registered once per terminal session with `reply=0`.
pub fn vg_ui_glyph_registrations_for_aspect(cell_aspect: f64) -> String {
    let mut out = String::with_capacity(96 * 1024);

    // 1. Glass-rim + soft bottom shadow card caps & curved-sheen pill endcaps (U+100000..=U+100007).
    const STRETCH_VB: &str = "0,0,100,400";
    const ICON_VB: &str = "0,0,100,145";

    push_vg(
        &mut out,
        VG_CAP_TL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 400 L0 360 C0 271.6 36.7 200 82 200 L100 200 L100 400 Z|clip=1,nonzero:M0 400 L0 360 C0 271.6 36.7 200 82 200 L100 200 L100 400 Z|stroke=32/butt/round,#cdd6f424:M0 360 C0 271.6 36.7 200 82 200 L100 200",
    );
    push_vg(
        &mut out,
        VG_CAP_TR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 200 L18 200 C63.3 200 100 271.6 100 360 L100 400 L0 400 Z|clip=1,nonzero:M0 200 L18 200 C63.3 200 100 271.6 100 360 L100 400 L0 400 Z|stroke=32/butt/round,#cdd6f424:M0 200 L18 200 C63.3 200 100 271.6 100 360",
    );
    push_vg(
        &mut out,
        VG_CAP_BL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):M0 90 L100 90 L100 290 L82 290 C36.7 290 0 218.4 0 130 Z|fill=nonzero,fg:M0 0 L100 0 L100 200 L82 200 C36.7 200 0 128.4 0 40 Z",
    );
    push_vg(
        &mut out,
        VG_CAP_BR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):M0 90 L100 90 L100 130 C100 218.4 63.3 290 18 290 L0 290 Z|fill=nonzero,fg:M0 0 L100 0 L100 40 C100 128.4 63.3 200 18 200 L0 200 Z",
    );
    push_vg(
        &mut out,
        VG_CAP_TOP as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 200 H100 V400 H0 Z|fill=nonzero,#cdd6f424:M0 200 H100 V216 H0 Z",
    );
    push_vg(
        &mut out,
        VG_CAP_BOT as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):M0 200 H100 V290 H0 Z|fill=nonzero,fg:M0 0 H100 V200 H0 Z",
    );
    push_vg(
        &mut out,
        VG_BTN_L as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|clip=1,nonzero:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|fill=nonzero,lin(14 0 100 0 / 0 #cdd6f426 / 1 #cdd6f400):M14 0 H100 V40 H14 Z",
    );
    push_vg(
        &mut out,
        VG_BTN_R as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 0 L24 0 C58.2 0 86 50.1 86 112 L86 288 C86 349.9 58.2 400 24 400 L0 400 Z|clip=1,nonzero:M0 0 L24 0 C58.2 0 86 50.1 86 112 L86 288 C86 349.9 58.2 400 24 400 L0 400 Z|fill=nonzero,lin(0 0 86 0 / 0 #cdd6f400 / 1 #cdd6f426):M0 0 H86 V40 H0 Z",
    );

    // 2. Precision glass frame (uniform visual weight: 14 X-units vertical / 28 Y-units horizontal),
    //    rounded glowing gutter bar, and curved sub-agent tree branches.
    push_vg(
        &mut out,
        VG_FRAME_TL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M100 186 L76 186 C57.8 186 43 220 43 262 L43 400 L57 400 L57 262 C57 235.5 65.5 214 76 214 L100 214 Z",
    );
    push_vg(
        &mut out,
        VG_FRAME_TR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 186 L24 186 C42.2 186 57 220 57 262 L57 400 L43 400 L43 262 C43 235.5 34.5 214 24 214 L0 214 Z",
    );
    push_vg(
        &mut out,
        VG_FRAME_BL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M43 0 L43 138 C43 180 57.8 214 76 214 L100 214 L100 186 L76 186 C65.5 186 57 164.5 57 138 L57 0 Z",
    );
    push_vg(
        &mut out,
        VG_FRAME_BR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M57 0 L57 138 C57 180 42.2 214 24 214 L0 214 L0 186 L24 186 C34.5 186 43 164.5 43 138 L43 0 Z",
    );
    push_vg(
        &mut out,
        VG_FRAME_H as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 186 H100 V214 H0 Z",
    );
    push_vg(
        &mut out,
        VG_FRAME_V as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M43 0 H57 V400 H43 Z",
    );
    push_vg(
        &mut out,
        VG_GUTTER_BAR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(38 0 100 0 / 0 fg@0.28 / 1 fg@0):M38 0 H100 V400 H38 Z|fill=nonzero,fg:M18 32 C18 14 28 0 40 0 C52 0 62 14 62 32 L62 368 C62 386 52 400 40 400 C28 400 18 386 18 368 Z",
    );
    push_vg(
        &mut out,
        VG_TREE_END as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M43 0 L43 138 C43 180 57.8 214 76 214 L100 214 L100 186 L76 186 C65.5 186 57 164.5 57 138 L57 0 Z",
    );

    // 3. 16-frame Running Indicator (U+100010..=U+10001F, 2-cell cap-height icon).
    // Default: 3-dot pulsing wave (`dots`); set `KITTY_HERDR_SPINNER=orbital` for orbital comet ring.
    let use_orbital = std::env::var("KITTY_HERDR_SPINNER")
        .ok()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("orbital"));
    for i in 0..VG_SPINNER_COUNT {
        let layers = spinner_vg_layers(i, use_orbital);
        push_vg(
            &mut out,
            VG_SPINNER_BASE + i as u32,
            ICON_VB,
            "contain",
            &layers,
        );
    }

    // 4. 8-frame Sonar Radar Beacon (U+100020..=U+100027, 2-cell cap-height icon).
    let core = format!("{} Z", svg_circle(50.0, 72.5, 17.0));
    let halo = format!("{} Z", svg_circle(50.0, 72.5, 27.0));
    for i in 0..VG_SONAR_COUNT {
        let t = i as f64 / VG_SONAR_COUNT as f64;
        let rr = 22.0 + 23.0 * t;
        let alpha = (1.0 - t) * 0.85;
        let ring = svg_circle(50.0, 72.5, rr);
        let layers = format!(
            "stroke=8.5,fg@{alpha:.2}:{ring}|fill=nonzero,fg@0.28:{halo}|fill=nonzero,fg:{core}"
        );
        push_vg(
            &mut out,
            VG_SONAR_BASE + i as u32,
            ICON_VB,
            "contain",
            &layers,
        );
    }

    // 5. 17-step Radial Progress Donut (U+100028..=U+100038, 2-cell cap-height icon).
    let track = svg_circle(50.0, 72.5, 40.0);
    for step in 0..=VG_DONUT_STEPS {
        let layers = if step == 0 {
            format!("stroke=11,fg@0.24:{track}")
        } else if step == VG_DONUT_STEPS {
            format!("stroke=11,fg@0.24:{track}|stroke=12.5,fg:{track}")
        } else {
            let sweep = (step as f64 / VG_DONUT_STEPS as f64) * 360.0;
            let arc = svg_arc_cw(50.0, 72.5, 40.0, 0.0, sweep);
            format!("stroke=11,fg@0.24:{track}|stroke=12.5,fg:{arc}")
        };
        push_vg(
            &mut out,
            VG_DONUT_BASE + step as u32,
            ICON_VB,
            "contain",
            &layers,
        );
    }

    // 6. Curved sub-agent tree mid-branch (U+100039).
    push_vg(
        &mut out,
        VG_TREE_TEE as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M43 0 H57 V400 H43 Z|fill=nonzero,fg:M50 186 H100 V214 H50 Z",
    );

    // 7. Sub-cell Capsule Progress Bar + Shimmer (U+10003A..=U+100047).
    const PROG_L_PATH: &str =
        "M100 120 L62 120 C35.5 120 14 155.8 14 200 C14 244.2 35.5 280 62 280 L100 280 Z";
    const PROG_R_PATH: &str =
        "M0 120 L38 120 C64.5 120 86 155.8 86 200 C86 244.2 64.5 280 38 280 L0 280 Z";
    push_vg(
        &mut out,
        VG_PROG_L_EMPTY as u32,
        STRETCH_VB,
        "stretch",
        &format!("fill=nonzero,fg@0.20:{PROG_L_PATH}"),
    );
    push_vg(
        &mut out,
        VG_PROG_L_FULL as u32,
        STRETCH_VB,
        "stretch",
        &format!("fill=nonzero,fg:{PROG_L_PATH}"),
    );
    push_vg(
        &mut out,
        VG_PROG_R_EMPTY as u32,
        STRETCH_VB,
        "stretch",
        &format!("fill=nonzero,fg@0.20:{PROG_R_PATH}"),
    );
    push_vg(
        &mut out,
        VG_PROG_R_FULL as u32,
        STRETCH_VB,
        "stretch",
        &format!("fill=nonzero,fg:{PROG_R_PATH}"),
    );
    for e in 0..=8u32 {
        let layers = if e == 0 {
            "fill=nonzero,fg@0.20:M0 120 H100 V280 H0 Z".to_owned()
        } else if e == 8 {
            "fill=nonzero,fg:M0 120 H100 V280 H0 Z".to_owned()
        } else {
            let x = (e as f64) * 12.5;
            format!(
                "fill=nonzero,fg@0.20:M0 120 H100 V280 H0 Z|fill=nonzero,fg:M0 120 H{x:.1} V280 H0 Z"
            )
        };
        push_vg(
            &mut out,
            VG_PROG_MID_BASE + e,
            STRETCH_VB,
            "stretch",
            &layers,
        );
    }
    push_vg(
        &mut out,
        VG_PROG_SHIMMER as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 120 H100 V280 H0 Z|fill=nonzero,lin(0 0 100 0 / 0 #ffffff00 / 0.5 #ffffff70 / 1 #ffffff00):M0 120 H100 V280 H0 Z",
    );

    // 8. Top Bar 1:1 Tab Split-Layout Maps — base slots (U+100048..=U+10004F, 2-cell cap-height icon).
    for (ch, kind, focus) in SPLIT_BASE_SLOTS {
        push_vg(
            &mut out,
            ch as u32,
            ICON_VB,
            "contain",
            &split_map_vg_layers(kind, focus),
        );
    }

    // 9. Slim Inset Capsule Progress Bar middle segments 0/8..=8/8 (U+100050..=U+100058, 1-cell stretch).
    // Positioned at y=200..264 (16% of cell height) for sleek toast footer separation below body text.
    for e in 0..=8u32 {
        let layers = if e == 0 {
            "fill=nonzero,fg@0.18:M0 200 H100 V264 H0 Z".to_owned()
        } else if e == 8 {
            "fill=nonzero,fg:M0 200 H100 V264 H0 Z".to_owned()
        } else {
            let x = (e as f64) * 12.5;
            format!(
                "fill=nonzero,fg@0.18:M0 200 H100 V264 H0 Z|fill=nonzero,fg:M0 200 H{x:.1} V264 H0 Z"
            )
        };
        push_vg(
            &mut out,
            VG_SLIM_PROG_MID_BASE + e,
            STRETCH_VB,
            "stretch",
            &layers,
        );
    }

    // 10. Seamless multi-row glowing vertical rail segments (U+100059..=U+10005B).
    push_vg(
        &mut out,
        VG_RAIL_TOP as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(38 0 100 0 / 0 fg@0.28 / 1 fg@0):M38 16 H100 V400 H38 Z|fill=nonzero,fg:M18 32 C18 14 28 0 40 0 C52 0 62 14 62 32 L62 400 L18 400 Z",
    );
    push_vg(
        &mut out,
        VG_RAIL_MID as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(38 0 100 0 / 0 fg@0.28 / 1 fg@0):M38 0 H100 V400 H38 Z|fill=nonzero,fg:M18 0 H62 V400 H18 Z",
    );
    push_vg(
        &mut out,
        VG_RAIL_BOT as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,lin(38 0 100 0 / 0 fg@0.28 / 1 fg@0):M38 0 H100 V384 H38 Z|fill=nonzero,fg:M18 0 L62 0 L62 368 C62 386 52 400 40 400 C28 400 18 386 18 368 Z",
    );

    // 11. Attached (chain link) / Detached (split link) 2-cell cap-height icons (U+10005C..=U+10005D).
    let att_layers = format!(
        "stroke=10.5/round/round,fg:{}|stroke=10.5/round/round,fg:{}|stroke=11/round/round,fg:{}",
        svg_link_u(40.0, 26.0, 18.5, 0),
        svg_link_u(60.0, 74.0, 18.5, 1),
        svg_rot_line(34.0, 72.5, 66.0, 72.5),
    );
    push_vg(
        &mut out,
        VG_ATTACHED as u32,
        ICON_VB,
        "contain",
        &att_layers,
    );

    let det_layers = format!(
        "stroke=10/round/round,fg@0.82:{}|stroke=10/round/round,fg@0.82:{}|stroke=7.5/round/round,fg@0.45:{}|stroke=7.5/round/round,fg@0.45:{}",
        svg_link_u(36.0, 23.0, 18.5, 0),
        svg_link_u(64.0, 77.0, 18.5, 1),
        svg_rot_line(46.0, 36.0, 54.0, 48.0),
        svg_rot_line(46.0, 97.0, 54.0, 109.0),
    );
    push_vg(
        &mut out,
        VG_DETACHED as u32,
        ICON_VB,
        "contain",
        &det_layers,
    );

    // 12. 21 Lucide fg-tinted UI chrome icons + 41 full-color Rex 5:4 program capsules
    //     (U+10005E..=U+10009B, defined in src/icons.rs).
    crate::icons::append_vg_icon_registrations(&mut out, cell_aspect);

    // 13. Top Bar pill-rail sentinels / 1-row fallbacks + attached 2-row browser-style tab top caps
    //     & bottom hairline rule (U+10009C..=U+1000A7).
    // 1-row rail spans y=72..328 (64% height) cleanly inside VG_BTN_L's rounded corner curve;
    // in 2-row attached tab mode, `render_attached_tab_bar` matches this sentinel to draw `VG_TAB_*_CYAN`.
    push_vg(
        &mut out,
        VG_BTN_L_RAIL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|clip=3,nonzero:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|fill=nonzero,lin(14 0 100 0 / 0 #cdd6f426 / 1 #cdd6f400):M14 0 H100 V40 H14 Z|fill=nonzero,lin(48 0 100 0 / 0 #94e2d547 / 1 #94e2d500):M48 84 H100 V316 H48 Z|fill=nonzero,#94e2d5:M28 104 C28 86 38 72 50 72 C62 72 72 86 72 104 L72 296 C72 314 62 328 50 328 C38 328 28 314 28 296 Z",
    );
    // Attached 2-row tab top caps occupy bottom 40% of Row 0 (y=240..400, circular rx=76/ry=144)
    // leaving 60% open breathing air above tabs with padding-v=0 and full 1.0x text on Row 1.
    push_vg(
        &mut out,
        VG_TAB_TL as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=1,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|stroke=32/butt/round,#cdd6f424:M0 384 C0 304.5 34.0 240 76 240 L100 240",
    );
    push_vg(
        &mut out,
        VG_TAB_TOP as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 H100 V400 H0 Z|fill=nonzero,#cdd6f424:M0 240 H100 V256 H0 Z",
    );
    push_vg(
        &mut out,
        VG_TAB_TR as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=1,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|stroke=32/butt/round,#cdd6f424:M0 240 L24 240 C66.0 240 100 304.5 100 384",
    );
    // Focused/dragged tab top caps carry a clipped (clip=2) ~2px glowing CYAN top accent bar + soft downward wash.
    push_vg(
        &mut out,
        VG_TAB_TL_CYAN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=2,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z",
    );
    push_vg(
        &mut out,
        VG_TAB_TOP_CYAN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 H100 V400 H0 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z",
    );
    push_vg(
        &mut out,
        VG_TAB_TR_CYAN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=2,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z",
    );
    // 1px bottom hairline divider for open Top Bar gaps on Row 1 (y=382..400).
    push_vg(
        &mut out,
        VG_TAB_RULE as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 382 H100 V400 H0 Z",
    );
    // Inactive `done` tab top caps carry a clipped (clip=2) ~2px calm GREEN top accent bar + soft downward wash (zero-width, 0px slide).
    push_vg(
        &mut out,
        VG_TAB_TL_GREEN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=2,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z",
    );
    push_vg(
        &mut out,
        VG_TAB_TOP_GREEN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 H100 V400 H0 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z",
    );
    push_vg(
        &mut out,
        VG_TAB_TR_GREEN as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=2,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z",
    );
    // 1-row left endcap with calm GREEN vertical rail for inactive `done` tabs (and 2-row sentinel for `VG_TAB_*_GREEN`).
    push_vg(
        &mut out,
        VG_BTN_L_DONE as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|clip=3,nonzero:M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z|fill=nonzero,lin(14 0 100 0 / 0 #cdd6f426 / 1 #cdd6f400):M14 0 H100 V40 H14 Z|fill=nonzero,lin(48 0 100 0 / 0 #a6e3a142 / 1 #a6e3a100):M48 84 H100 V316 H48 Z|fill=nonzero,#a6e3a1:M28 104 C28 86 38 72 50 72 C62 72 72 86 72 104 L72 296 C72 314 62 328 50 328 C38 328 28 314 28 296 Z",
    );

    // 14. Hidden / Daemon session Ghost icon (U+1000A8, Lucide 24x24 mapped to vb=0,0,100,145).
    push_vg(
        &mut out,
        VG_GHOST as u32,
        ICON_VB,
        "contain",
        "stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M9 10h.01|stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M15 10h.01|stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M12 2a8 8 0 0 0-8 8v12l3-3 2.5 2.5L12 19l2.5 2.5L17 19l3 3V10a8 8 0 0 0-8-8z",
    );

    // 15. Search magnifying glass icon (U+1000A9, Lucide 24x24 mapped to vb=0,0,100,145).
    push_vg(
        &mut out,
        VG_SEARCH as u32,
        ICON_VB,
        "contain",
        "stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M3 11a8 8 0 1 0 16 0a8 8 0 1 0-16 0|stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M21 21l-4.3-4.3",
    );

    // 16. Rex Signature Blue glossy Unseen dot (U+1000AA, centered in vb=0,0,100,145):
    //     matches the corner cutout dot on Rex capsules (`#74c0ff → #2578e6` + soft blue aura + sheen).
    push_vg(
        &mut out,
        VG_UNSEEN_DOT as u32,
        ICON_VB,
        "contain",
        "fill=nonzero,#5aa9ff38:M16 72.5 A34 34 0 1 0 84 72.5 A34 34 0 1 0 16 72.5 Z|fill=nonzero,lin(50 49.5 50 95.5 / 0 #74c0ff / 1 #2578e6):M27 72.5 A23 23 0 1 0 73 72.5 A23 23 0 1 0 27 72.5 Z|fill=nonzero,lin(50 49.5 50 72.5 / 0 #ffffff80 / 1 #ffffff00):M27 72.5 A23 23 0 1 0 73 72.5 A23 23 0 1 0 27 72.5 Z",
    );

    // 17. Slim Inset Capsule Progress Bar rounded endcaps (U+1000AB..=U+1000BC, 18 slots, 1-cell stretch).
    // Semicircular caps flush to x=0 / x=100 (r_x=16, r_y=32 at y=200..264) step cleanly in 1/8-cell
    // increments (0/8..=8/8) so the countdown bar drains with zero snap or stall at either end.
    const SLIM_L_PATH: &str =
        "M100 200 L16 200 C7.2 200 0 214.3 0 232 C0 249.7 7.2 264 16 264 L100 264 Z";
    const SLIM_R_PATH: &str =
        "M0 200 L84 200 C92.8 200 100 214.3 100 232 C100 249.7 92.8 264 84 264 L0 264 Z";
    for e in 0u32..=8 {
        let layers = match e {
            0 => format!("fill=nonzero,fg@0.18:{SLIM_L_PATH}"),
            1 => format!(
                "fill=nonzero,fg@0.18:{SLIM_L_PATH}|fill=nonzero,fg:M12.5 200.8 C5.2 204.1 0 217.0 0 232 C0 247.0 5.2 259.9 12.5 263.2 Z"
            ),
            8 => format!("fill=nonzero,fg:{SLIM_L_PATH}"),
            _ => {
                let x = (e as f64) * 12.5;
                format!(
                    "fill=nonzero,fg@0.18:{SLIM_L_PATH}|fill=nonzero,fg:M{x:.1} 200 L16 200 C7.2 200 0 214.3 0 232 C0 249.7 7.2 264 16 264 L{x:.1} 264 Z"
                )
            }
        };
        push_vg(
            &mut out,
            VG_SLIM_PROG_L_BASE + e,
            STRETCH_VB,
            "stretch",
            &layers,
        );
    }
    for e in 0u32..=8 {
        let layers = match e {
            0 => format!("fill=nonzero,fg@0.18:{SLIM_R_PATH}"),
            7 => format!(
                "fill=nonzero,fg@0.18:{SLIM_R_PATH}|fill=nonzero,fg:M0 200 L84 200 C85.2 200 86.4 200.3 87.5 200.8 L87.5 263.2 C86.4 263.7 85.2 264 84 264 L0 264 Z"
            ),
            8 => format!("fill=nonzero,fg:{SLIM_R_PATH}"),
            _ => {
                let x = (e as f64) * 12.5;
                format!(
                    "fill=nonzero,fg@0.18:{SLIM_R_PATH}|fill=nonzero,fg:M0 200 H{x:.1} V264 H0 Z"
                )
            }
        };
        push_vg(
            &mut out,
            VG_SLIM_PROG_R_BASE + e,
            STRETCH_VB,
            "stretch",
            &layers,
        );
    }

    // 18. Focus-aware split-layout variants & extended topologies (U+1000BD..=U+1000E7, 2-cell cap-height icon).
    for (idx, &(kind, focus)) in SPLIT_EXTRA_SLOTS.iter().enumerate() {
        push_vg(
            &mut out,
            VG_SPLIT_EXTRA_FIRST_CP + idx as u32,
            ICON_VB,
            "contain",
            &split_map_vg_layers(kind, Some(focus)),
        );
    }

    // 19. 6 extended full-color Rex 5:4 capsule program icons (U+1000E8..=U+1000ED, defined in src/icons.rs).
    crate::icons::append_vg_ext_icon_registrations(&mut out, cell_aspect);

    // 20. Chrome Seamless 1px vertical hairline tab divider (U+1000EE, left-aligned in shoulder cell
    //     so it sits dead-center between adjacent idle tabs' `×` and next tab digit).
    push_vg(
        &mut out,
        VG_TAB_DIV as u32,
        STRETCH_VB,
        "stretch",
        "fill=nonzero,fg:M4 88 C4 83.6 7.1 80 11 80 C14.9 80 18 83.6 18 88 V312 C18 316.4 14.9 320 11 320 C7.1 320 4 316.4 4 312 Z",
    );

    // 21. 2 additional full-color Rex 5:4 program capsules (U+1000EF..=U+1000F0: Frost Terminal & sleep).
    crate::icons::append_vg_ext2_icon_registrations(&mut out, cell_aspect);

    out
}

/// Box `x: 2..98 (w=96)`, `y: 24.5..120.5 (h=96)` with `gap >= 6` for crisp legibility at 2-cell cap-height.
fn split_kind_geometry(kind: SplitKind) -> (f64, &'static [(f64, f64, f64, f64)]) {
    const H2: &[(f64, f64, f64, f64)] = &[(2.0, 24.5, 44.0, 96.0), (54.0, 24.5, 44.0, 96.0)];
    const V2: &[(f64, f64, f64, f64)] = &[(2.0, 24.5, 96.0, 44.0), (2.0, 76.5, 96.0, 44.0)];
    const L3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 96.0),
        (54.0, 24.5, 44.0, 44.0),
        (54.0, 76.5, 44.0, 44.0),
    ];
    const R3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 44.0),
        (2.0, 76.5, 44.0, 44.0),
        (54.0, 24.5, 44.0, 96.0),
    ];
    const T3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 96.0, 44.0),
        (2.0, 76.5, 44.0, 44.0),
        (54.0, 76.5, 44.0, 44.0),
    ];
    const B3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 44.0),
        (54.0, 24.5, 44.0, 44.0),
        (2.0, 76.5, 96.0, 44.0),
    ];
    const H3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 28.0, 96.0),
        (36.0, 24.5, 28.0, 96.0),
        (70.0, 24.5, 28.0, 96.0),
    ];
    const V3: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 96.0, 28.0),
        (2.0, 58.5, 96.0, 28.0),
        (2.0, 92.5, 96.0, 28.0),
    ];
    const G4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 44.0),
        (54.0, 24.5, 44.0, 44.0),
        (2.0, 76.5, 44.0, 44.0),
        (54.0, 76.5, 44.0, 44.0),
    ];
    const L4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 96.0),
        (54.0, 24.5, 44.0, 28.0),
        (54.0, 58.5, 44.0, 28.0),
        (54.0, 92.5, 44.0, 28.0),
    ];
    const R4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 44.0, 28.0),
        (2.0, 58.5, 44.0, 28.0),
        (2.0, 92.5, 44.0, 28.0),
        (54.0, 24.5, 44.0, 96.0),
    ];
    const T4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 96.0, 44.0),
        (2.0, 76.5, 28.0, 44.0),
        (36.0, 76.5, 28.0, 44.0),
        (70.0, 76.5, 28.0, 44.0),
    ];
    const B4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 28.0, 44.0),
        (36.0, 24.5, 28.0, 44.0),
        (70.0, 24.5, 28.0, 44.0),
        (2.0, 76.5, 96.0, 44.0),
    ];
    const H4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 19.5, 96.0),
        (27.5, 24.5, 19.5, 96.0),
        (53.0, 24.5, 19.5, 96.0),
        (78.5, 24.5, 19.5, 96.0),
    ];
    const V4: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 96.0, 19.5),
        (2.0, 50.0, 96.0, 19.5),
        (2.0, 75.5, 96.0, 19.5),
        (2.0, 101.0, 96.0, 19.5),
    ];
    const MULTI: &[(f64, f64, f64, f64)] = &[
        (2.0, 24.5, 28.0, 44.0),
        (36.0, 24.5, 28.0, 44.0),
        (70.0, 24.5, 28.0, 44.0),
        (2.0, 76.5, 44.0, 44.0),
        (54.0, 76.5, 44.0, 44.0),
    ];

    match kind {
        SplitKind::H2 => (9.0, H2),
        SplitKind::V2 => (9.0, V2),
        SplitKind::L3 => (9.0, L3),
        SplitKind::R3 => (9.0, R3),
        SplitKind::T3 => (9.0, T3),
        SplitKind::B3 => (9.0, B3),
        SplitKind::H3 => (8.0, H3),
        SplitKind::V3 => (8.0, V3),
        SplitKind::G4 => (9.0, G4),
        SplitKind::L4 => (8.0, L4),
        SplitKind::R4 => (8.0, R4),
        SplitKind::T4 => (8.0, T4),
        SplitKind::B4 => (8.0, B4),
        SplitKind::H4 => (5.5, H4),
        SplitKind::V4 => (5.5, V4),
        SplitKind::Multi => (8.0, MULTI),
    }
}

fn split_map_vg_layers(kind: SplitKind, focus: Option<usize>) -> String {
    let (radius, rects) = split_kind_geometry(kind);
    let layers: Vec<String> = rects
        .iter()
        .enumerate()
        .map(|(idx, &(x, y, w, h))| {
            let col = match focus {
                Some(slot) if idx == slot => "fg",
                Some(_) => "fg@0.42",
                None => "fg@0.72",
            };
            format!("fill=nonzero,{col}:{}", svg_rrect(x, y, w, h, radius))
        })
        .collect();
    layers.join("|")
}

fn spinner_vg_layers(idx: usize, use_orbital: bool) -> String {
    if use_orbital {
        let track = svg_circle(50.0, 72.5, 40.0);
        let head_end = (idx as f64) * (360.0 / VG_SPINNER_COUNT as f64);
        let tail = svg_arc_cw(50.0, 72.5, 40.0, head_end - 140.0, 90.0);
        let head = svg_arc_cw(50.0, 72.5, 40.0, head_end - 68.0, 68.0);
        format!("stroke=10.5,fg@0.22:{track}|stroke=11.5,fg@0.50:{tail}|stroke=13,fg:{head}")
    } else {
        let phase = (idx as f64) / (VG_SPINNER_COUNT as f64);
        let mut parts = Vec::with_capacity(3);
        for (d, cx) in [16.0_f64, 50.0, 84.0].into_iter().enumerate() {
            let angle = std::f64::consts::TAU * (phase - (d as f64) / 3.0);
            let wave = (0.5 + 0.5 * angle.cos()).powf(1.6);
            let alpha = 0.24 + 0.76 * wave;
            let r = 11.2 + 1.8 * wave;
            let dot = svg_circle(cx, 72.5, r);
            parts.push(format!("fill=nonzero,fg@{alpha:.2}:{dot} Z"));
        }
        parts.join("|")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_layers_support_dots_default_and_orbital_fallback() {
        for i in 0..VG_SPINNER_COUNT {
            let dots = spinner_vg_layers(i, false);
            let dot_layers: Vec<&str> = dots.split('|').collect();
            assert_eq!(dot_layers.len(), 3, "dots frame {i} must have 3 dots");
            assert!(
                dot_layers.iter().all(|l| l.starts_with("fill=nonzero,fg@")),
                "dots frame {i} must use filled fg@alpha layers: {dots}"
            );
            assert!(
                !dots.contains(';'),
                "dots frame {i} contains ';' in vg payload"
            );

            let orb = spinner_vg_layers(i, true);
            let orb_layers: Vec<&str> = orb.split('|').collect();
            assert_eq!(
                orb_layers.len(),
                3,
                "orbital frame {i} must have 3 stroke arcs"
            );
            assert!(
                orb_layers.iter().all(|l| l.starts_with("stroke=")),
                "orbital frame {i} must use stroke layers: {orb}"
            );
            assert!(
                !orb.contains(';'),
                "orbital frame {i} contains ';' in vg payload"
            );
        }
        // Adjacent frames must animate (differ in opacity/radius).
        assert_ne!(spinner_vg_layers(0, false), spinner_vg_layers(4, false));
        assert_ne!(spinner_vg_layers(0, true), spinner_vg_layers(4, true));
    }

    #[test]
    fn split_map_glyphs_cover_all_focus_slots_and_uniform_multi() {
        use std::collections::{HashMap, HashSet};

        let regs = vg_ui_glyph_registrations();
        let mut by_cp: HashMap<u32, &str> = HashMap::new();
        for msg in regs.split("\x1b\\").filter(|s| !s.is_empty()) {
            let body = msg.strip_prefix("\x1b_25a1;r;").unwrap();
            let parts: Vec<&str> = body.split(';').collect();
            let cp = u32::from_str_radix(parts[0].strip_prefix("cp=").unwrap(), 16).unwrap();
            by_cp.insert(cp, parts[5]);
        }

        let exact_kinds = [
            (SplitKind::H2, 2usize),
            (SplitKind::V2, 2),
            (SplitKind::L3, 3),
            (SplitKind::R3, 3),
            (SplitKind::T3, 3),
            (SplitKind::B3, 3),
            (SplitKind::H3, 3),
            (SplitKind::V3, 3),
            (SplitKind::G4, 4),
            (SplitKind::L4, 4),
            (SplitKind::R4, 4),
            (SplitKind::T4, 4),
            (SplitKind::B4, 4),
            (SplitKind::H4, 4),
            (SplitKind::V4, 4),
        ];

        let mut seen = HashSet::new();
        for (kind, slots) in exact_kinds {
            let (rad, rects) = split_kind_geometry(kind);
            assert_eq!(rects.len(), slots);
            for &(x, y, w, h) in rects {
                assert!(x >= 2.0 && x + w <= 98.0 + 1e-6, "{kind:?} x out of bounds");
                assert!(
                    y >= 24.5 && y + h <= 120.5 + 1e-6,
                    "{kind:?} y out of bounds"
                );
                assert!(rad <= w * 0.5 && rad <= h * 0.5, "{kind:?} radius too big");
            }
            for slot in 0..slots {
                let ch = split_map_vg_char(kind, Some(slot));
                assert!(is_split_map_char(ch), "{kind:?} slot {slot} not split char");
                assert!(seen.insert(ch), "duplicate split char for {kind:?} slot {slot}");
                let payload = by_cp[&(ch as u32)];
                let layers: Vec<&str> = payload.split('|').collect();
                assert_eq!(layers.len(), slots);
                for (i, layer) in layers.iter().enumerate() {
                    if i == slot {
                        assert!(
                            layer.starts_with("fill=nonzero,fg:"),
                            "{kind:?} slot {slot} layer {i} should be focused fg: {layer}"
                        );
                    } else {
                        assert!(
                            layer.starts_with("fill=nonzero,fg@0.42:"),
                            "{kind:?} slot {slot} layer {i} should be dim fg@0.42: {layer}"
                        );
                    }
                }
            }
        }

        // Multi uses uniform opacity across all 5 rects (never fakes a focused pane).
        let multi = split_map_vg_char(SplitKind::Multi, Some(2));
        assert_eq!(multi, VG_SPLIT_MULTI);
        assert!(seen.insert(multi));
        let multi_layers: Vec<&str> = by_cp[&(multi as u32)].split('|').collect();
        assert_eq!(multi_layers.len(), 5);
        assert!(
            multi_layers
                .iter()
                .all(|l| l.starts_with("fill=nonzero,fg@0.72:")),
            "multi should be uniform without fake focus: {multi_layers:?}"
        );
        assert_eq!(seen.len(), SPLIT_BASE_SLOTS.len() + SPLIT_EXTRA_SLOTS.len());
    }
}
