use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::borrow::Cow;
use unicode_width::UnicodeWidthChar;

pub const ANIM_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);
// Common multiple of the three pulse periods (30, 36, 42).
pub const ANIM_CYCLE: usize = 1260;

// Catppuccin Mocha Glass Minimal palette.
pub const BASE: Color = Color::Rgb(0x11, 0x11, 0x1b);
pub const TEXT: Color = Color::Rgb(0xcd, 0xd6, 0xf4);
pub const SUB1: Color = Color::Rgb(0xba, 0xc2, 0xde);
pub const SUB0: Color = Color::Rgb(0xa6, 0xad, 0xc8);
pub const OV1: Color = Color::Rgb(0x7f, 0x84, 0x9c);
pub const OV0: Color = Color::Rgb(0x6c, 0x70, 0x86);
pub const SURFACE2: Color = Color::Rgb(0x58, 0x5b, 0x70);
pub const SURFACE1: Color = Color::Rgb(0x45, 0x47, 0x5a);
pub const SURFACE0: Color = Color::Rgb(0x31, 0x32, 0x44);
pub const TILE_BG: Color = Color::Rgb(0x18, 0x18, 0x25);
pub const BORDER: Color = Color::Rgb(0x58, 0x5b, 0x70);
pub const DIVIDER: Color = Color::Rgb(0x45, 0x47, 0x5a);
pub const RED: Color = Color::Rgb(0xf3, 0x8b, 0xa8);
pub const GREEN: Color = Color::Rgb(0xa6, 0xe3, 0xa1);
pub const YELLOW: Color = Color::Rgb(0xf9, 0xe2, 0xaf);
pub const BLUE: Color = Color::Rgb(0x89, 0xb4, 0xfa);
pub const CYAN: Color = Color::Rgb(0x94, 0xe2, 0xd5);
pub const PEACH: Color = Color::Rgb(0xfa, 0xb3, 0x87);
pub const MAUVE: Color = Color::Rgb(0xcb, 0xa6, 0xf7);

pub use crate::icons::{
    ICON_BELL, ICON_CHECK, ICON_CLOSE, ICON_CMD, ICON_EDIT, ICON_ERR, ICON_FOLDER, ICON_HUB,
    ICON_INBOX, ICON_LOCAL, ICON_OFFLINE, ICON_PLUS, ICON_REMOTE, ICON_SESSIONS, ICON_SPLIT_D,
    ICON_SPLIT_R, ICON_TAB, ICON_TERM, ICON_TRASH, ICON_WARN, ICON_ZOOM, first_command_token,
    is_shell_program, is_title_dir_path, is_wrapper_cmd_for, program_icon, program_icon_match,
    program_icon_match_title,
};

// Kitty Glyph Protocol (25a1, fmt=vg) UI glyph atlas in reserved PUA-B:
// - U+100000..=U+10005D (94 slots): base glass chrome, animations, donuts, split maps, rails & attach/detach.
// - U+10005E..=U+100072 (21 slots): Lucide fg-tinted UI chrome icons (src/icons.rs).
// - U+100073..=U+10009B (41 slots): full-color official brand program icons (src/icons.rs).
// - U+10009C..=U+10009F (4 slots): seamless 2-row Top Bar rounded glass pill endcaps.
// - U+1000A0..=U+1003FF (864 slots): free for future custom icon sets.
//
// Sizing contract (verified against kitty/fonts.c):
// - Seamless structural chrome uses `vb=0,0,100,400;fit=stretch` so adjacent cells join with
//   zero subpixel gaps and always stay 1 cell wide (0.25 aspect ratio <= cell aspect ratio).
// - Circular & icon-like glyphs (spinner, sonar, donut, split-map, attach/detach, Lucide & brand icons)
//   use `vb=0,0,100,145;fit=contain` (0.690 aspect ratio -> `desired_cells = 2` for every monospace
//   font with aspect 1.46..2.89), carried with a trailing ASCII space (matching Nerd Font 2-cell
//   icons) so they render at full font cap-height instead of half-size dots.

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

// 3. 16-frame Orbital Comet Spinner (U+100010..=U+10001F).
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

// 8. Top Bar 1:1 Tab Split-Layout Maps (U+100048..=U+10004F, 8 topologies).
pub const VG_SPLIT_2H: char = '\u{100048}';
pub const VG_SPLIT_2V: char = '\u{100049}';
pub const VG_SPLIT_3L: char = '\u{10004A}';
pub const VG_SPLIT_3R: char = '\u{10004B}';
pub const VG_SPLIT_3T: char = '\u{10004C}';
pub const VG_SPLIT_3B: char = '\u{10004D}';
pub const VG_SPLIT_4G: char = '\u{10004E}';
pub const VG_SPLIT_MULTI: char = '\u{10004F}';

// 9. Hairline Floating Toast bottom-border countdown segments 0/8..=8/8 (U+100050..=U+100058).
pub const VG_TOAST_BAR_BASE: u32 = 0x100050; // 9 glyphs (U+100050..=U+100058)

// 10. Seamless multi-row glowing vertical rail segments for Peek & tall tiles (U+100059..=U+10005B).
pub const VG_RAIL_TOP: char = '\u{100059}';
pub const VG_RAIL_MID: char = '\u{10005A}';
pub const VG_RAIL_BOT: char = '\u{10005B}';

// 11. Attached / Detached chain-link icons (U+10005C..=U+10005D, 2-cell cap-height icons).
pub const VG_ATTACHED: char = '\u{10005C}';
pub const VG_DETACHED: char = '\u{10005D}';
pub const ICON_ATTACHED: &str = "\u{10005C} ";
pub const ICON_DETACHED: &str = "\u{10005D} ";

// 13. Top Bar pill endcap rails (1-row fallback) + attached 2-row tab top caps & bottom hairline rule (U+10009C..=U+1000A7, 1-cell stretch).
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

// 14. Hidden / Daemon session Ghost icon (U+1000A8) & Quick Search magnifying glass (U+1000A9).
pub const VG_GHOST: char = '\u{1000A8}';
pub const ICON_GHOST: &str = "\u{1000A8} ";
pub const VG_SEARCH: char = '\u{1000A9}';
pub const ICON_SEARCH: &str = "\u{1000A9} ";

#[cfg(test)]
pub const VG_LAST_REGISTERED_CP: u32 = VG_SEARCH as u32;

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

fn svg_rrect(x: f64, y: f64, w: f64, h: f64, rad: f64) -> String {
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

/// Build APC registration sequences for the full 168-slot `fmt=vg` glyph atlas
/// (`U+100000..=U+1000A7`: 94 base chrome/animation/attach glyphs + 21 Lucide UI + 41 full-color
/// program brand icons + 12 Top Bar pill-rail & attached 2-row tab cap/rule glyphs), registered
/// once per terminal session with `reply=0`.
pub fn vg_ui_glyph_registrations() -> String {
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

    // 3. 16-frame Orbital Comet Spinner (U+100010..=U+10001F, 2-cell cap-height icon).
    let track = svg_circle(50.0, 72.5, 40.0);
    for i in 0..VG_SPINNER_COUNT {
        let head_end = (i as f64) * (360.0 / VG_SPINNER_COUNT as f64);
        let tail = svg_arc_cw(50.0, 72.5, 40.0, head_end - 140.0, 90.0);
        let head = svg_arc_cw(50.0, 72.5, 40.0, head_end - 68.0, 68.0);
        let layers =
            format!("stroke=10.5,fg@0.22:{track}|stroke=11.5,fg@0.50:{tail}|stroke=13,fg:{head}");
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

    // 8. Top Bar 1:1 Tab Split-Layout Maps (U+100048..=U+10004F, 2-cell cap-height icon).
    // Box x: 2..98 (w=96), y: 24.5..120.5 (h=96), gap=8, corner radius=9.
    type SplitRect = (&'static str, f64, f64, f64, f64);
    let split_specs: [(char, &[SplitRect]); 8] = [
        (
            VG_SPLIT_2H,
            &[
                ("fg", 2.0, 24.5, 44.0, 96.0),
                ("fg@0.42", 54.0, 24.5, 44.0, 96.0),
            ],
        ),
        (
            VG_SPLIT_2V,
            &[
                ("fg", 2.0, 24.5, 96.0, 44.0),
                ("fg@0.42", 2.0, 76.5, 96.0, 44.0),
            ],
        ),
        (
            VG_SPLIT_3L,
            &[
                ("fg", 2.0, 24.5, 44.0, 96.0),
                ("fg@0.42", 54.0, 24.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 76.5, 44.0, 44.0),
            ],
        ),
        (
            VG_SPLIT_3R,
            &[
                ("fg@0.42", 2.0, 24.5, 44.0, 44.0),
                ("fg@0.42", 2.0, 76.5, 44.0, 44.0),
                ("fg", 54.0, 24.5, 44.0, 96.0),
            ],
        ),
        (
            VG_SPLIT_3T,
            &[
                ("fg", 2.0, 24.5, 96.0, 44.0),
                ("fg@0.42", 2.0, 76.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 76.5, 44.0, 44.0),
            ],
        ),
        (
            VG_SPLIT_3B,
            &[
                ("fg@0.42", 2.0, 24.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 24.5, 44.0, 44.0),
                ("fg", 2.0, 76.5, 96.0, 44.0),
            ],
        ),
        (
            VG_SPLIT_4G,
            &[
                ("fg", 2.0, 24.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 24.5, 44.0, 44.0),
                ("fg@0.42", 2.0, 76.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 76.5, 44.0, 44.0),
            ],
        ),
        (
            VG_SPLIT_MULTI,
            &[
                ("fg", 2.0, 24.5, 28.0, 44.0),
                ("fg@0.42", 36.0, 24.5, 28.0, 44.0),
                ("fg@0.42", 70.0, 24.5, 28.0, 44.0),
                ("fg@0.42", 2.0, 76.5, 44.0, 44.0),
                ("fg@0.42", 54.0, 76.5, 44.0, 44.0),
            ],
        ),
    ];
    for (ch, rects) in split_specs {
        let layers: Vec<String> = rects
            .iter()
            .map(|&(col, x, y, w, h)| format!("fill=nonzero,{col}:{}", svg_rrect(x, y, w, h, 9.0)))
            .collect();
        push_vg(&mut out, ch as u32, ICON_VB, "contain", &layers.join("|"));
    }

    // 9. Hairline Floating Toast bottom-border countdown segments (U+100050..=U+100058).
    // Aligns seamlessly with VG_FRAME_BL/BR at y=186..214, with active countdown slightly bolder (y=172..228).
    for e in 0..=8u32 {
        let layers = if e == 0 {
            "fill=nonzero,fg@0.26:M0 186 H100 V214 H0 Z".to_owned()
        } else if e == 8 {
            "fill=nonzero,fg:M0 172 H100 V228 H0 Z".to_owned()
        } else {
            let x = (e as f64) * 12.5;
            format!(
                "fill=nonzero,fg@0.26:M0 186 H100 V214 H0 Z|fill=nonzero,fg:M0 172 H{x:.1} V228 H0 Z"
            )
        };
        push_vg(
            &mut out,
            VG_TOAST_BAR_BASE + e,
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

    // 12. 21 Lucide fg-tinted UI chrome icons + 41 full-color official program brand icons
    //     (U+10005E..=U+10009B, defined in src/icons.rs).
    crate::icons::append_vg_icon_registrations(&mut out);

    // 13. Top Bar pill-rails (1-row fallback) + attached 2-row browser-style tab top caps & bottom hairline rule (U+10009C..=U+1000A7).
    // 1-row fallback rail spans y=72..328 (64% height) cleanly inside VG_BTN_L's rounded corner curve.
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
    // 1-row fallback left endcap with calm GREEN vertical rail for inactive `done` tabs.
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

    // 15. Cross-machine Quick Search magnifying glass icon (U+1000A9, Lucide 24x24 mapped to vb=0,0,100,145).
    push_vg(
        &mut out,
        VG_SEARCH as u32,
        ICON_VB,
        "contain",
        "stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M3 11a8 8 0 1 0 16 0a8 8 0 1 0-16 0|stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M21 21l-4.3-4.3",
    );

    out
}

#[derive(Debug, Clone, Copy)]
pub struct ActionBtn {
    pub key: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    pub color: Color,
    pub primary: bool,
}

pub fn blend(fg: Color, alpha: f64) -> Color {
    let (Color::Rgb(fr, fg_c, fb), Color::Rgb(br, bg_c, bb)) = (fg, BASE) else {
        return fg;
    };
    let inv = 1.0 - alpha;
    Color::Rgb(
        (fr as f64 * alpha + br as f64 * inv)
            .round()
            .clamp(0.0, 255.0) as u8,
        (fg_c as f64 * alpha + bg_c as f64 * inv)
            .round()
            .clamp(0.0, 255.0) as u8,
        (fb as f64 * alpha + bb as f64 * inv)
            .round()
            .clamp(0.0, 255.0) as u8,
    )
}

pub fn mk_style(
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    ul_color: Option<Color>,
) -> Style {
    let mut s = Style::default();
    if let Some(c) = fg {
        s = s.fg(c);
    }
    if let Some(c) = bg {
        s = s.bg(c);
    }
    if bold {
        s = s.add_modifier(Modifier::BOLD);
    }
    if let Some(c) = ul_color {
        s = s.add_modifier(Modifier::UNDERLINED).underline_color(c);
    }
    s
}

pub fn span_fg(text: impl Into<String>, fg: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(fg))
}

pub fn span_styled(
    text: impl Into<String>,
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
) -> Span<'static> {
    Span::styled(text.into(), mk_style(fg, bg, bold, None))
}

pub fn span_full(
    text: impl Into<String>,
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    ul_color: Option<Color>,
) -> Span<'static> {
    Span::styled(text.into(), mk_style(fg, bg, bold, ul_color))
}

pub fn is_glyph_protocol_cp(c: char) -> bool {
    matches!(c as u32, 0x100000..=0x1003FF)
}

/// Whether a Glyph Protocol codepoint is a 2-cell cap-height icon (`vb=0,0,100,145;fit=contain`,
/// carrying a trailing ASCII space just like Nerd Font PUA icons).
pub fn is_vg_wide_icon(c: char) -> bool {
    matches!(
        c as u32,
        VG_SPINNER_BASE..=0x100038 | 0x100048..=0x10004F | 0x10005C..=0x10005D | 0x1000A8..=0x1000A9
    ) || crate::icons::is_vg_icon_cp(c)
}

/// 2-cell cap-height vector icon + color for attached (`open`) vs. detached state.
pub fn attach_icon(is_open: bool) -> (&'static str, Color) {
    if is_open {
        (ICON_ATTACHED, GREEN)
    } else {
        (ICON_DETACHED, OV1)
    }
}

/// 2-cell cap-height vector icon + color combining attachment (`GREEN` vs muted) and hidden Ghost role.
pub fn session_icon(is_open: bool, is_hidden: bool) -> (&'static str, Color) {
    match (is_hidden, is_open) {
        (true, true) => (ICON_GHOST, GREEN),
        (true, false) => (ICON_GHOST, SURFACE2),
        (false, _) => attach_icon(is_open),
    }
}

pub fn is_pua(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xE0AF | 0xE0D8..=0xF8FF | 0xF0000..=0xFFFFD | 0x100400..=0x10FFFD
    )
}

pub fn char_width(c: char) -> usize {
    if is_pua(c) || is_glyph_protocol_cp(c) {
        1
    } else {
        c.width().unwrap_or(0)
    }
}

pub fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

pub fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|s| display_width(s.content.as_ref()))
        .sum()
}

fn needs_pua_spacing(text: &str) -> bool {
    let mut it = text.chars().peekable();
    while let Some(ch) = it.next() {
        if is_pua(ch) && it.peek() != Some(&' ') {
            return true;
        }
    }
    false
}

fn ensure_pua_cow(text: &str) -> Cow<'_, str> {
    if !needs_pua_spacing(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 4);
    let mut it = text.chars().peekable();
    while let Some(ch) = it.next() {
        out.push(ch);
        if is_pua(ch) && it.peek() != Some(&' ') {
            out.push(' ');
        }
    }
    Cow::Owned(out)
}

/// Ensure every PUA Nerd Font codepoint is followed by an ASCII space so Kitty
/// allocates 2 cells and never clips the glyph.
pub fn ensure_pua_spacing(text: &str) -> String {
    ensure_pua_cow(text).into_owned()
}

fn safe_rstrip(text: &str) -> &str {
    let mut end = text.len();
    while end > 0 && text.as_bytes()[end - 1] == b' ' {
        let before = &text[..end - 1];
        if before
            .chars()
            .next_back()
            .is_some_and(|c| is_pua(c) || is_vg_wide_icon(c))
        {
            break;
        }
        end -= 1;
    }
    &text[..end]
}

pub fn truncate(text: &str, max_cols: usize) -> String {
    if max_cols == 0 || text.is_empty() {
        return String::new();
    }
    let safe = ensure_pua_cow(text);
    if display_width(&safe) <= max_cols {
        return safe.into_owned();
    }
    if max_cols == 1 {
        return "…".to_owned();
    }
    let limit = max_cols - 1;
    let mut used = 0usize;
    let mut cut_byte = 0usize;
    for (byte_idx, ch) in safe.char_indices() {
        let w = char_width(ch);
        if used + w > limit {
            break;
        }
        used += w;
        cut_byte = byte_idx + ch.len_utf8();
    }
    // Never leave a trailing 2-cell PUA or wide fmt=vg icon without its space.
    while cut_byte > 0 {
        let prefix = &safe[..cut_byte];
        if let Some(last) = prefix.chars().next_back()
            && (is_pua(last) || is_vg_wide_icon(last))
        {
            cut_byte -= last.len_utf8();
            continue;
        }
        break;
    }
    let trimmed = safe_rstrip(&safe[..cut_byte]);
    format!("{trimmed}…")
}

/// Render a list of styled spans into `buf` at `(x, y)` clipped to `width`,
/// padding any remaining cells with `fill_bg`.
pub fn render_spans(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    spans: Vec<Span<'static>>,
    fill_bg: Option<Color>,
) {
    if width == 0 || y >= buf.area.bottom() || x >= buf.area.right() {
        return;
    }
    let max_w = (width as usize).min((buf.area.right() - x) as usize);
    let mut clipped: Vec<Span<'static>> = Vec::with_capacity(spans.len() + 1);
    let mut used = 0usize;

    for sp in spans {
        if used >= max_w {
            break;
        }
        let s = sp.content.as_ref();
        if s.is_empty() {
            continue;
        }
        let w = display_width(s);
        if used + w <= max_w {
            used += w;
            clipped.push(sp);
            continue;
        }
        let rem = max_w - used;
        let mut take_w = 0usize;
        let mut cut = 0usize;
        for (idx, ch) in s.char_indices() {
            let cw = char_width(ch);
            if take_w + cw > rem {
                break;
            }
            take_w += cw;
            cut = idx + ch.len_utf8();
        }
        while cut > 0 {
            if let Some(last) = s[..cut].chars().next_back()
                && (is_pua(last) || is_vg_wide_icon(last))
            {
                cut -= last.len_utf8();
                continue;
            }
            break;
        }
        if cut > 0 {
            let piece = s[..cut].to_owned();
            used += display_width(&piece);
            clipped.push(Span::styled(piece, sp.style));
        }
        break;
    }

    if used < max_w {
        let pad = " ".repeat(max_w - used);
        clipped.push(Span::styled(pad, mk_style(None, fill_bg, false, None)));
    }
    buf.set_line(x, y, &Line::from(clipped), max_w as u16);
}

/// Expand logical pills into two attached rows with accent caps and a bottom
/// rule. Short docks and compact Hub host bars use the original single row.
pub fn render_attached_tab_bar(buf: &mut Buffer, area: Rect, line_segs: Vec<Span<'static>>) {
    let Rect {
        x,
        y,
        width,
        height,
    } = area;
    if height < 2 {
        if height == 1 {
            render_spans(buf, x, y, width, line_segs, None);
        }
        return;
    }
    #[derive(Clone, Copy)]
    enum TabCapAccent {
        None,
        Cyan,
        Green,
    }

    if width == 0 || y.saturating_add(1) >= buf.area.bottom() || x >= buf.area.right() {
        return;
    }
    let cols = (width as usize).min((buf.area.right() - x) as usize);
    let mut row0_segs: Vec<Span<'static>> = Vec::with_capacity(line_segs.len() + 2);
    let mut row1_segs: Vec<Span<'static>> = Vec::with_capacity(line_segs.len() + 2);
    let mut col = 0usize;
    let mut accent = TabCapAccent::None;

    for span in line_segs {
        if col >= cols {
            break;
        }
        let text = span.content.as_ref();
        let mut chars = text.chars();
        let single_char = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        if let Some(next_accent) = match single_char {
            Some(VG_BTN_L) => Some(TabCapAccent::None),
            Some(VG_BTN_L_RAIL) => Some(TabCapAccent::Cyan),
            Some(VG_BTN_L_DONE) => Some(TabCapAccent::Green),
            _ => None,
        } {
            accent = next_accent;
            let cap_bg = span.style.fg.unwrap_or(TILE_BG);
            let cap_ch = match accent {
                TabCapAccent::None => VG_TAB_TL,
                TabCapAccent::Cyan => VG_TAB_TL_CYAN,
                TabCapAccent::Green => VG_TAB_TL_GREEN,
            };
            row0_segs.push(span_fg(cap_ch.to_string(), cap_bg));
            row1_segs.push(span_styled(" ", None, Some(cap_bg), false));
            col += 1;
            continue;
        }
        if single_char == Some(VG_BTN_R) {
            let cap_bg = span.style.fg.unwrap_or(TILE_BG);
            let cap_ch = match accent {
                TabCapAccent::None => VG_TAB_TR,
                TabCapAccent::Cyan => VG_TAB_TR_CYAN,
                TabCapAccent::Green => VG_TAB_TR_GREEN,
            };
            accent = TabCapAccent::None;
            row0_segs.push(span_fg(cap_ch.to_string(), cap_bg));
            row1_segs.push(span_styled(" ", None, Some(cap_bg), false));
            col += 1;
            continue;
        }

        let w = display_width(text).min(cols.saturating_sub(col));
        if w == 0 {
            continue;
        }
        if let Some(bg) = span.style.bg {
            let cap_ch = match accent {
                TabCapAccent::None => VG_TAB_TOP,
                TabCapAccent::Cyan => VG_TAB_TOP_CYAN,
                TabCapAccent::Green => VG_TAB_TOP_GREEN,
            };
            row0_segs.push(span_fg(cap_ch.to_string().repeat(w), bg));
            row1_segs.push(span);
        } else {
            row0_segs.push(Span::raw(" ".repeat(w)));
            if text.chars().all(|c| c == ' ') {
                row1_segs.push(span_fg(VG_TAB_RULE.to_string().repeat(w), SURFACE0));
            } else {
                row1_segs.push(span);
            }
        }
        col += w;
    }

    if col < cols {
        let rem = cols - col;
        row1_segs.push(span_fg(VG_TAB_RULE.to_string().repeat(rem), SURFACE0));
    }

    render_spans(buf, x, y, width, row0_segs, None);
    render_spans(buf, x, y + 1, width, row1_segs, None);
}

/// Clear a rectangular region to Kitty's native `Color::Reset` background so floating
/// overlays erase dimmed cells beneath them while preserving Kitty's translucent canvas.
pub fn clear_rect(buf: &mut Buffer, rect: Rect) {
    let clipped = rect.intersection(buf.area);
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            buf[(x, y)].reset();
        }
    }
}

fn build_frame_rule(
    left_corner: char,
    right_corner: char,
    inner: usize,
    border_col: Color,
    left_spans: Vec<Span<'static>>,
    right_spans: Vec<Span<'static>>,
) -> Vec<Span<'static>> {
    let lw = spans_width(&left_spans);
    let rw = spans_width(&right_spans);
    let has_left = lw > 0 && inner >= lw + 3;
    let left_need = if has_left { 2 + lw + 1 } else { 0 };
    let has_right = rw > 0 && inner >= left_need + rw + 3;

    let mut rule = vec![span_fg(left_corner.to_string(), border_col)];
    if has_left {
        rule.push(span_fg(format!("{VG_FRAME_H} "), border_col));
        rule.extend(left_spans);
        rule.push(Span::raw(" "));
    }
    let right_need = if has_right { 1 + rw + 2 } else { 0 };
    let used = spans_width(&rule).saturating_sub(1);
    let fill = inner.saturating_sub(used + right_need);
    if fill > 0 {
        rule.push(span_fg(VG_FRAME_H.to_string().repeat(fill), border_col));
    }
    if has_right {
        rule.push(Span::raw(" "));
        rule.extend(right_spans);
        rule.push(span_fg(format!(" {VG_FRAME_H}"), border_col));
    }
    rule.push(span_fg(right_corner.to_string(), border_col));
    rule
}

/// Build the bottom border row of a precision glass frame with an optional sub-cell hairline
/// countdown bar (`remaining_frac` in `0.0..=1.0`, rendered via `VG_TOAST_BAR_BASE..+8`).
pub fn frame_bottom_countdown_row(
    inner: usize,
    border_col: Color,
    remaining_frac: Option<f64>,
) -> Vec<Span<'static>> {
    let mut s = String::with_capacity((inner + 2) * 4);
    s.push(VG_FRAME_BL);
    match remaining_frac {
        None => {
            for _ in 0..inner {
                s.push(VG_FRAME_H);
            }
        }
        Some(frac) => {
            let total_eighths = (inner * 8) as f64;
            let filled = (frac.clamp(0.0, 1.0) * total_eighths).round() as usize;
            for i in 0..inner {
                let cell_start = i * 8;
                let e = filled.saturating_sub(cell_start).min(8) as u32;
                s.push(char::from_u32(VG_TOAST_BAR_BASE + e).unwrap_or(VG_FRAME_H));
            }
        }
    }
    s.push(VG_FRAME_BR);
    vec![span_fg(s, border_col)]
}

/// Draw the shared Catppuccin Glass Minimal precision SVG rounded frame on Kitty's native
/// `Color::Reset` translucent canvas, optionally replacing the bottom border with a sub-cell
/// hairline countdown bar (`countdown_frac` in `0.0..=1.0`).
pub fn draw_glass_frame_with_countdown(
    buf: &mut Buffer,
    rect: Rect,
    border_col: Color,
    header_left: Vec<Span<'static>>,
    header_right: Vec<Span<'static>>,
    inner_bg: Option<Color>,
    countdown_frac: Option<f64>,
) {
    if rect.width < 3 || rect.height < 3 {
        return;
    }
    clear_rect(buf, rect);
    let inner = rect.width.saturating_sub(2) as usize;

    let top = build_frame_rule(
        VG_FRAME_TL,
        VG_FRAME_TR,
        inner,
        border_col,
        header_left,
        header_right,
    );
    render_spans(buf, rect.x, rect.y, rect.width, top, None);

    let vbar = VG_FRAME_V.to_string();
    for y in rect.y + 1..rect.bottom().saturating_sub(1) {
        render_spans(
            buf,
            rect.x,
            y,
            1,
            vec![span_fg(vbar.clone(), border_col)],
            None,
        );
        if let Some(bg) = inner_bg {
            render_spans(buf, rect.x + 1, y, rect.width - 2, Vec::new(), Some(bg));
        }
        render_spans(
            buf,
            rect.right() - 1,
            y,
            1,
            vec![span_fg(vbar.clone(), border_col)],
            None,
        );
    }

    let bot_y = rect.bottom() - 1;
    let bot = frame_bottom_countdown_row(inner, border_col, countdown_frac);
    render_spans(buf, rect.x, bot_y, rect.width, bot, None);
}

/// Draw the shared Catppuccin Glass Minimal precision rounded frame
/// on Kitty's native `Color::Reset` translucent canvas (shared by Hub panes, modals, and Toast).
pub fn draw_glass_frame(
    buf: &mut Buffer,
    rect: Rect,
    border_col: Color,
    header_left: Vec<Span<'static>>,
    header_right: Vec<Span<'static>>,
    inner_bg: Option<Color>,
) {
    draw_glass_frame_with_countdown(
        buf,
        rect,
        border_col,
        header_left,
        header_right,
        inner_bg,
        None,
    );
}

fn build_cap_span(width: usize, bg: Color, tl: char, mid: char, tr: char) -> Span<'static> {
    let mut s = String::with_capacity(width * 4);
    if width >= 2 {
        s.push(tl);
        for _ in 0..(width - 2) {
            s.push(mid);
        }
        s.push(tr);
    } else if width == 1 {
        s.push(mid);
    }
    span_fg(s, bg)
}

/// Top rounded half-block cap for filled cards (Kitty Glyph Protocol `fmt=vg`).
pub fn card_cap_top(width: usize, bg: Color) -> Span<'static> {
    build_cap_span(width, bg, VG_CAP_TL, VG_CAP_TOP, VG_CAP_TR)
}

/// Bottom rounded half-block cap for filled cards (Kitty Glyph Protocol `fmt=vg`).
pub fn card_cap_bot(width: usize, bg: Color) -> Span<'static> {
    build_cap_span(width, bg, VG_CAP_BL, VG_CAP_BOT, VG_CAP_BR)
}

/// Left outer rounded-rect endcap for a 1-row button, chip, pill, or tab.
pub fn pill_left(bg: Color) -> Span<'static> {
    span_fg(VG_BTN_L.to_string(), bg)
}

/// Left outer rounded-rect endcap with flush glowing `CYAN` selection rail (matches Hub's `VG_GUTTER_BAR`).
pub fn pill_left_rail(bg: Color) -> Span<'static> {
    span_fg(VG_BTN_L_RAIL.to_string(), bg)
}

/// Left outer rounded-rect endcap with calm `GREEN` accent (expanded to `VG_TAB_*_GREEN` top bar in 2-row mode).
pub fn pill_left_done(bg: Color) -> Span<'static> {
    span_fg(VG_BTN_L_DONE.to_string(), bg)
}

/// Right outer rounded-rect endcap for a 1-row button, chip, pill, or tab.
pub fn pill_right(bg: Color) -> Span<'static> {
    span_fg(VG_BTN_R.to_string(), bg)
}

pub fn mix_rgb(a: Color, b: Color, t: f64) -> Color {
    let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
        return if t >= 0.5 { b } else { a };
    };
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color::Rgb(
        (ar as f64 * inv + br as f64 * t).round().clamp(0.0, 255.0) as u8,
        (ag as f64 * inv + bg as f64 * t).round().clamp(0.0, 255.0) as u8,
        (ab as f64 * inv + bb as f64 * t).round().clamp(0.0, 255.0) as u8,
    )
}

/// Smooth 0.0..=1.0 cosine breathing wave for 30 FPS continuous animations.
pub fn pulse_wave(frame: usize, period: usize) -> f64 {
    let p = period.max(2) as f64;
    let phase = (frame % period.max(2)) as f64 / p;
    0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()
}

/// 16-frame Orbital Comet Spinner glyph stepped every 2 frames (~66 ms/step at 30 FPS).
pub fn spinner_char(frame: usize) -> char {
    let idx = (frame / 2) % VG_SPINNER_COUNT;
    char::from_u32(VG_SPINNER_BASE + idx as u32).unwrap_or('·')
}

pub fn spinner_glyph(frame: usize) -> String {
    format!("{} ", spinner_char(frame))
}

/// 8-frame Sonar Radar Beacon glyph for urgent states (`error` 1.0s, `blocked` 1.4s at 30 FPS).
pub fn sonar_char(state: &str, frame: usize) -> char {
    let period = match state {
        "error" => 30usize,
        "blocked" => 42usize,
        _ => 36usize,
    };
    let idx = ((frame % period) * VG_SONAR_COUNT) / period;
    char::from_u32(VG_SONAR_BASE + idx.min(VG_SONAR_COUNT - 1) as u32).unwrap_or('●')
}

pub fn sonar_glyph(state: &str, frame: usize) -> String {
    format!("{} ", sonar_char(state, frame))
}

/// 17-step Radial Progress Donut glyph (`0..=100` mapped to `U+100028..=U+100038`).
pub fn donut_char(progress: i64) -> char {
    let pct = progress.clamp(0, 100) as f64;
    let step = ((pct / 100.0) * VG_DONUT_STEPS as f64).round() as usize;
    char::from_u32(VG_DONUT_BASE + step.min(VG_DONUT_STEPS) as u32).unwrap_or('○')
}

/// 2-cell Radial Progress Donut with trailing ASCII space for Kitty `desired_cells = 2` rendering.
pub fn donut_glyph(progress: i64) -> String {
    format!("{} ", donut_char(progress))
}

/// Top Bar 1:1 Tab Split-Layout Map glyph for split tabs (`None` for single-pane tabs).
pub fn split_map_char(kind: &str) -> Option<char> {
    match kind {
        "2h" => Some(VG_SPLIT_2H),
        "2v" => Some(VG_SPLIT_2V),
        "3l" => Some(VG_SPLIT_3L),
        "3r" => Some(VG_SPLIT_3R),
        "3t" => Some(VG_SPLIT_3T),
        "3b" => Some(VG_SPLIT_3B),
        "4g" => Some(VG_SPLIT_4G),
        "multi" => Some(VG_SPLIT_MULTI),
        _ => None,
    }
}

/// 2-cell Top Bar Tab Split-Layout Map with trailing ASCII space for Kitty `desired_cells = 2` rendering.
pub fn split_map_glyph(kind: &str) -> Option<String> {
    split_map_char(kind).map(|c| format!("{c} "))
}

/// Seamless vertical glowing rail glyph for a `total`-row stack at 0-based `idx`.
/// Uses rounded `VG_GUTTER_BAR` for 1-row cards, and `VG_RAIL_TOP` / `VG_RAIL_MID` / `VG_RAIL_BOT`
/// for multi-row cards (Peek & tall tiles) so adjacent rows join with zero horizontal notches.
pub fn rail_char(idx: usize, total: usize) -> char {
    if total <= 1 {
        VG_GUTTER_BAR
    } else if idx == 0 {
        VG_RAIL_TOP
    } else if idx + 1 >= total {
        VG_RAIL_BOT
    } else {
        VG_RAIL_MID
    }
}

/// Sub-cell rounded capsule progress bar (`VG_PROG_*`) with optional animated specular shimmer.
pub fn progress_bar_spans(
    progress: i64,
    width: usize,
    color: Color,
    bg: Color,
    frame: usize,
    shimmer: bool,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let pct = progress.clamp(0, 100) as f64 / 100.0;
    if width == 1 {
        return vec![span_styled(
            donut_char(progress).to_string(),
            Some(color),
            Some(bg),
            false,
        )];
    }
    let inner = width.saturating_sub(2);
    let total_eighths = (width * 8) as f64;
    let filled_eighths = (pct * total_eighths).round() as usize;

    // Count how many consecutive middle cells are completely full (8/8) for shimmer placement.
    let full_mid_cells = if filled_eighths > 8 {
        ((filled_eighths - 8) / 8).min(inner)
    } else {
        0
    };
    let shimmer_idx = if shimmer && full_mid_cells >= 2 {
        let cycle = full_mid_cells + 8;
        let pos = (frame / 2) % cycle;
        (pos < full_mid_cells).then_some(pos)
    } else {
        None
    };

    let mut s = String::with_capacity(width * 4);
    s.push(if filled_eighths > 0 {
        VG_PROG_L_FULL
    } else {
        VG_PROG_L_EMPTY
    });
    for i in 0..inner {
        let cell_start = (i + 1) * 8;
        let e = filled_eighths.saturating_sub(cell_start).min(8) as u32;
        if e == 8 && shimmer_idx == Some(i) {
            s.push(VG_PROG_SHIMMER);
        } else {
            s.push(char::from_u32(VG_PROG_MID_BASE + e).unwrap_or('━'));
        }
    }
    s.push(if filled_eighths >= width * 8 {
        VG_PROG_R_FULL
    } else {
        VG_PROG_R_EMPTY
    });
    vec![span_styled(s, Some(color), Some(bg), false)]
}

/// Whether a status state continuously animates (Bar 30 FPS / Hub 30 FPS).
pub fn is_program_status(state: &str) -> bool {
    state == "done" || is_pulsing_state(state)
}

pub fn is_pulsing_state(state: &str) -> bool {
    matches!(state, "working" | "blocked" | "error")
}

/// Smooth 0.0..=1.0 pulse phase for live states (`error` 1.0s, `working` 1.2s, `blocked` 1.4s at 30 FPS).
/// LCM(30, 36, 42) = 1260 so Hub and Bar wrap cleanly without phase jumps.
pub fn pulse_state(state: &str, frame: usize) -> Option<f64> {
    match state {
        "error" => Some(pulse_wave(frame, 30)),
        "working" => Some(pulse_wave(frame, 36)),
        "blocked" => Some(pulse_wave(frame, 42)),
        _ => None,
    }
}

pub fn state_color(state: &str) -> Color {
    match state {
        "blocked" => YELLOW,
        "error" => RED,
        "working" => BLUE,
        "done" => GREEN,
        "idle" => OV0,
        _ => OV1,
    }
}

/// Breathing foreground color for live states (`working`, `blocked`, `error`); static otherwise.
pub fn pulse_color(state: &str, frame: usize) -> Color {
    let base = state_color(state);
    match pulse_state(state, frame) {
        Some(w) => mix_rgb(blend(base, 0.52), base, w),
        None => base,
    }
}

pub fn state_glyph(state: &str, frame: usize) -> (String, Color) {
    let col = pulse_color(state, frame);
    match state {
        "working" => (spinner_glyph(frame), col),
        "blocked" => (sonar_glyph("blocked", frame), col),
        "error" => (sonar_glyph("error", frame), col),
        "done" => (ICON_CHECK.to_owned(), col),
        _ => ("· ".to_owned(), col),
    }
}

/// Return the alert tint color for states that warrant a tinted card background.
pub fn status_accent(state: &str) -> Option<Color> {
    matches!(state, "blocked" | "error").then(|| state_color(state))
}

/// Card background for status-driven surfaces (`blocked`/`error` pulsing tint; others neutral `TILE_BG`).
pub fn status_card_bg(state: &str, frame: usize) -> Color {
    status_accent(state).map_or(TILE_BG, |col| {
        let w = pulse_state(state, frame).unwrap_or(0.0);
        blend(col, 0.09 + 0.08 * w)
    })
}

/// Card/row background for Hub Sessions, Inbox, and Pane tiles (`TILE_BG` resting surface).
pub fn surface_bg(
    state: &str,
    frame: usize,
    is_sel: bool,
    col_focused: bool,
    is_hov: bool,
) -> Color {
    if let Some(col) = status_accent(state) {
        let w = pulse_state(state, frame).unwrap_or(0.0);
        let alpha = if is_sel {
            if col_focused {
                0.20 + 0.10 * w
            } else {
                0.12 + 0.09 * w
            }
        } else if is_hov {
            0.15 + 0.08 * w
        } else {
            0.07 + 0.07 * w
        };
        return blend(col, alpha);
    }
    if is_sel {
        return if col_focused {
            blend(CYAN, 0.24)
        } else {
            SURFACE0
        };
    }
    if is_hov {
        return blend(CYAN, 0.14);
    }
    if state == "working"
        && let Some(w) = pulse_state("working", frame)
    {
        return mix_rgb(TILE_BG, blend(BLUE, 0.14), w * 0.45);
    }
    TILE_BG
}

/// Exclusive flush col-0 cursor rail color and bold flag for Hub cards & tiles (Sessions, Inbox, Panes).
/// Only the selected card renders a col-0 rail (`CYAN` when focused, `OV1` when unfocused),
/// keeping cursor selection unambiguous next to pulsing warning/error cards.
pub fn card_rail_color(is_sel: bool, section_focused: bool) -> Option<(Color, bool)> {
    is_sel.then_some((if section_focused { CYAN } else { OV1 }, true))
}

/// Unified 3-cell col-0 selection rail + unboxed shortcut-digit gutter for all Hub cards & tiles:
/// - Col 0: exclusive selection rail (`CYAN` focused / `OV1` unfocused) on selected cards; blank on unselected cards.
/// - Col 1..2: permanently visible unboxed shortcut digit `1..9` (`CYAN`/`TEXT` when selected, `MAUVE` when unselected).
pub fn card_gutter(
    digit: Option<usize>,
    is_sel: bool,
    is_hov: bool,
    section_focused: bool,
    bg: Color,
    rail_ch: char,
) -> Vec<Span<'static>> {
    card_gutter_dim(digit, is_sel, is_hov, section_focused, bg, rail_ch, false)
}

pub fn card_gutter_dim(
    digit: Option<usize>,
    is_sel: bool,
    is_hov: bool,
    section_focused: bool,
    bg: Color,
    rail_ch: char,
    dim: bool,
) -> Vec<Span<'static>> {
    let mut out = Vec::with_capacity(2);
    if let Some((rc, bold)) = card_rail_color(is_sel, section_focused) {
        out.push(span_styled(rail_ch.to_string(), Some(rc), Some(bg), bold));
    } else {
        out.push(span_styled(" ", None, Some(bg), false));
    }
    match digit {
        Some(d) => {
            let fg = if is_sel {
                if section_focused { CYAN } else { TEXT }
            } else if dim {
                if is_hov { OV1 } else { SURFACE2 }
            } else if is_hov {
                MAUVE
            } else {
                blend(MAUVE, if section_focused { 0.72 } else { 0.44 })
            };
            out.push(span_styled(
                format!("{d} "),
                Some(fg),
                Some(bg),
                !dim || is_sel,
            ));
        }
        None => {
            out.push(span_styled("  ", None, Some(bg), false));
        }
    }
    out
}

/// Extra separating space after a 2-cell Nerd Font PUA or wide `fmt=vg` icon.
pub fn icon_gap(icon: &str) -> &'static str {
    if icon
        .chars()
        .next()
        .is_some_and(|c| is_pua(c) || is_vg_wide_icon(c))
    {
        " "
    } else {
        ""
    }
}

/// Format an icon followed by `icon_gap(icon)` and optional `label` with consistent Kitty spacing.
pub fn icon_text(icon: &str, label: &str) -> String {
    if label.is_empty() {
        icon.to_owned()
    } else {
        format!("{icon}{}{label}", icon_gap(icon))
    }
}

/// Render a status glyph (+ optional label) directly on its parent background.
pub fn state_spans(
    state: &str,
    frame: usize,
    label: &str,
    label_col: Color,
    bg: Option<Color>,
    label_bold: bool,
) -> Vec<Span<'static>> {
    let (glyph, gcol) = state_glyph(state, frame);
    let icon_bold = state != "working";
    if label.is_empty() {
        return vec![span_styled(glyph, Some(gcol), bg, icon_bold)];
    }
    let gap = icon_gap(&glyph);
    vec![
        span_styled(glyph, Some(gcol), bg, icon_bold),
        span_styled(format!("{gap}{label}"), Some(label_col), bg, label_bold),
    ]
}

/// The Hub and Bar share priority and spacing, but the Bar counts only unseen completions.
#[derive(Default, Clone, Copy)]
pub struct StatusCounts {
    pub errors: usize,
    pub blocked: usize,
    pub working: usize,
    pub done: usize,
}

impl StatusCounts {
    pub fn nonzero(self) -> impl Iterator<Item = (&'static str, usize)> {
        [
            ("error", self.errors),
            ("blocked", self.blocked),
            ("working", self.working),
            ("done", self.done),
        ]
        .into_iter()
        .filter(|&(_, n)| n > 0)
    }

    pub fn spans(self, frame: usize, bg: Option<Color>, hovered: bool) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        for (state, count) in self.nonzero() {
            if !spans.is_empty() {
                spans.push(span_styled("  ", None, bg, false));
            }
            let fg = if hovered { TEXT } else { SUB1 };
            spans.extend(state_spans(
                state,
                frame,
                &count.to_string(),
                fg,
                bg,
                hovered,
            ));
        }
        spans
    }
}

/// Render an inline `kind` tag (`ICON_CMD` + `kind`) directly on its parent background.
pub fn kind_spans(kind: &str, bg: Option<Color>) -> Vec<Span<'static>> {
    vec![
        span_styled(ICON_CMD, Some(YELLOW), bg, false),
        span_styled(
            format!("{}{kind}", icon_gap(ICON_CMD)),
            Some(SUB1),
            bg,
            false,
        ),
    ]
}

pub fn chip_spans(icon: &str, label: &str, color: Color) -> Vec<Span<'static>> {
    let cap_bg = blend(color, 0.22);
    let body_bg = blend(color, 0.12);
    let safe_label = ensure_pua_cow(label);
    let pad = if icon.ends_with(' ') { "" } else { " " };
    vec![
        pill_left(cap_bg),
        span_styled(format!("{icon}{pad}"), Some(color), Some(cap_bg), false),
        span_styled(format!(" {safe_label}"), Some(TEXT), Some(body_bg), false),
        pill_right(body_bg),
    ]
}

pub fn button_spans(btn: ActionBtn, hovered: bool, compact: bool) -> Vec<Span<'static>> {
    let (k_fg, k_bg, b_bg, ic_fg, bold) = if hovered {
        (BASE, btn.color, blend(btn.color, 0.42), TEXT, true)
    } else if btn.primary {
        (
            btn.color,
            blend(btn.color, 0.36),
            blend(btn.color, 0.22),
            btn.color,
            true,
        )
    } else {
        (
            btn.color,
            blend(btn.color, 0.25),
            blend(btn.color, 0.14),
            btn.color,
            false,
        )
    };
    if compact {
        return vec![
            pill_left(k_bg),
            span_styled(format!("{} ", btn.key), Some(k_fg), Some(k_bg), true),
            span_styled(format!(" {}", btn.label), Some(TEXT), Some(b_bg), bold),
            pill_right(b_bg),
        ];
    }
    vec![
        pill_left(k_bg),
        span_styled(format!("{} ", btn.key), Some(k_fg), Some(k_bg), true),
        span_styled(format!(" {}", btn.icon), Some(ic_fg), Some(b_bg), false),
        span_styled(
            format!("{}{}", icon_gap(btn.icon), btn.label),
            Some(TEXT),
            Some(b_bg),
            bold,
        ),
        pill_right(b_bg),
    ]
}

fn fish_shorten_segment(seg: &str, length: usize) -> String {
    if seg.is_empty() || seg == "~" || length == 0 {
        return seg.to_owned();
    }
    let dots = seg.chars().take_while(|&c| c == '.').count();
    let total_chars = seg.chars().count();
    if dots >= total_chars {
        return seg.to_owned();
    }
    seg.chars().take(dots + length).collect()
}

fn truncate_segment(seg: &str, max_len: usize) -> String {
    if seg.chars().count() <= max_len {
        return seg.to_owned();
    }
    let keep = max_len.saturating_sub(1).max(1);
    let prefix: String = seg.chars().take(keep).collect();
    format!("{prefix}…")
}

/// 5-tier Starship-style CWD shortening.
pub fn short_cwd(cwd: &str, max_len: usize, remote: bool) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let trimmed = cwd.trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };
    let home = std::env::var("HOME").unwrap_or_default();
    let home = home.trim_end_matches('/');

    let (in_home, parts, lead): (bool, Vec<&str>, &str) = if path == "~" || path.starts_with("~/") {
        let rel = path[1..].trim_start_matches('/');
        (
            true,
            rel.split('/').filter(|p| !p.is_empty()).collect(),
            "~/",
        )
    } else if !home.is_empty() && (path == home || path.starts_with(&format!("{home}/"))) {
        let rel = path[home.len()..].trim_start_matches('/');
        (
            true,
            rel.split('/').filter(|p| !p.is_empty()).collect(),
            "~/",
        )
    } else {
        let raw_parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        if remote
            && path.starts_with('/')
            && raw_parts.len() >= 2
            && matches!(raw_parts[0], "home" | "Users")
        {
            (true, raw_parts[2..].to_vec(), "~/")
        } else {
            (
                false,
                raw_parts,
                if path.starts_with('/') { "/" } else { "" },
            )
        }
    };

    if in_home && parts.is_empty() {
        return "~".to_owned();
    }
    if parts.is_empty() {
        return if path == "/" {
            "/".to_owned()
        } else {
            path.to_owned()
        };
    }

    let join = |parents: &[String], tail: &[&str], clipped: bool| -> String {
        let prefix = if clipped {
            if in_home { "~/…/" } else { "…/" }
        } else {
            lead
        };
        let mut segs: Vec<&str> = parents.iter().map(String::as_str).collect();
        segs.extend_from_slice(tail);
        format!("{prefix}{}", segs.join("/"))
    };

    let (raw_parents, raw_tail) = if parts.len() > 2 {
        (&parts[..parts.len() - 2], &parts[parts.len() - 2..])
    } else {
        (&[][..], &parts[..])
    };

    // 1. Fish-shorten hidden ancestors to 2 chars, keep last 2 full.
    let parents_2: Vec<String> = raw_parents
        .iter()
        .map(|p| fish_shorten_segment(p, 2))
        .collect();
    let mut result = join(&parents_2, raw_tail, false);
    if result.chars().count() <= max_len {
        return result;
    }

    // 2. Fold earlier tail segments into 2-char fish parents, keep leaf full.
    let leaf = raw_tail[raw_tail.len() - 1];
    let all_raw_parents = &parts[..parts.len() - 1];
    if raw_tail.len() > 1 {
        let parents_2_all: Vec<String> = all_raw_parents
            .iter()
            .map(|p| fish_shorten_segment(p, 2))
            .collect();
        result = join(&parents_2_all, &[leaf], false);
        if result.chars().count() <= max_len {
            return result;
        }
    }

    // 3. Tighten ancestor segments to 1-char fish style.
    let parents_1: Vec<String> = all_raw_parents
        .iter()
        .map(|p| fish_shorten_segment(p, 1))
        .collect();
    result = join(&parents_1, &[leaf], false);
    if result.chars().count() <= max_len {
        return result;
    }

    // 4. Drop leftmost parents with `…/` while it shortens the path.
    let mut trimmed_parents = parents_1;
    while !trimmed_parents.is_empty() {
        let cand = join(&trimmed_parents[1..], &[leaf], true);
        if cand.chars().count() >= result.chars().count() && trimmed_parents.len() == 1 {
            break;
        }
        trimmed_parents.remove(0);
        result = cand;
        if result.chars().count() <= max_len {
            return result;
        }
    }

    // 5. Truncate the leaf itself to fit within max_len.
    let leaf_len = leaf.chars().count();
    let res_len = result.chars().count();
    let prefix_chars = res_len.saturating_sub(leaf_len);
    let prefix: String = result.chars().take(prefix_chars).collect();
    let budget = max_len.saturating_sub(prefix_chars).max(2);
    format!("{prefix}{}", truncate_segment(leaf, budget))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pua_width_and_truncation() {
        assert_eq!(display_width(ICON_SESSIONS), 2);
        assert_eq!(display_width(ICON_INBOX), 2);
        assert_eq!(ensure_pua_spacing("\u{f0e8}abc"), "\u{f0e8} abc");
        assert_eq!(
            ensure_pua_spacing("\u{e0b0}\u{e0b0}\u{e0c6}\u{e0c7}"),
            "\u{e0b0}\u{e0b0}\u{e0c6}\u{e0c7}"
        );
        assert_eq!(char_width('\u{e0b0}'), 1);
        assert_eq!(char_width('🚀'), 2);
        assert_eq!(char_width('？'), 2);
        assert_eq!(ensure_pua_spacing("🚀？"), "🚀？");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("\u{f0e8} hello", 2), "…");
        assert_eq!(truncate("\u{f0e8} hello", 3), "\u{f0e8} …");
        assert_eq!(truncate("\u{f0e8} hello", 5), "\u{f0e8} he…");
        assert_eq!(truncate(&format!("{ICON_FOLDER}hello"), 2), "…");
        assert_eq!(
            truncate(&format!("{ICON_FOLDER}hello"), 3),
            format!("{ICON_FOLDER}…")
        );
        assert_eq!(chip_spans("●", "t6x", GREEN)[1].content.as_ref(), "● ");
        assert_eq!(
            chip_spans(ICON_FOLDER, "app", PEACH)[1].content.as_ref(),
            ICON_FOLDER
        );
    }

    #[test]
    fn blend_rgb_against_base() {
        assert_eq!(blend(PEACH, 0.08), Color::Rgb(0x24, 0x1e, 0x24));
        assert_eq!(blend(CYAN, 0.22), Color::Rgb(0x2e, 0x3f, 0x44));
        assert_eq!(status_accent("working"), None);
        assert_eq!(status_accent("done"), None);
        assert_eq!(status_accent("blocked"), Some(YELLOW));
        assert_eq!(status_accent("error"), Some(RED));
        assert_eq!(surface_bg("idle", 0, false, false, false), TILE_BG);
        assert_eq!(surface_bg("idle", 0, true, false, false), SURFACE0);
        assert_eq!(surface_bg("idle", 0, true, true, false), blend(CYAN, 0.24));
    }

    #[test]
    fn short_cwd_tiers() {
        assert_eq!(
            short_cwd("/home/alice/work/foo/bar", 32, true),
            "~/wo/foo/bar"
        );
        assert_eq!(short_cwd("/home/alice/work/foo/bar", 10, true), "~/w/f/bar");
        assert_eq!(short_cwd("/", 10, false), "/");
    }

    #[test]
    fn unified_pulse_and_atom_contracts() {
        for (st, half_period) in [("error", 15usize), ("working", 18), ("blocked", 21)] {
            assert!(is_pulsing_state(st));
            assert!(pulse_state(st, 0).is_some());
            assert_ne!(
                pulse_color(st, 0),
                pulse_color(st, half_period),
                "{st} should pulse between trough and peak"
            );
            assert_eq!(pulse_color(st, half_period), state_color(st));
            assert_ne!(
                surface_bg(st, 0, false, false, false),
                surface_bg(st, half_period, false, false, false),
                "unselected {st} surface_bg should pulse"
            );
        }
        for st in ["done", "idle"] {
            assert!(!is_pulsing_state(st));
            assert_eq!(pulse_state(st, 0), None);
            assert_eq!(pulse_color(st, 0), state_color(st));
            assert_eq!(surface_bg(st, 0, false, false, false), TILE_BG);
            assert_eq!(surface_bg(st, 18, false, false, false), TILE_BG);
        }

        // Selected working keeps selection CYAN/SURFACE0; blocked/error breathe on selected surfaces too.
        assert_eq!(
            surface_bg("working", 18, true, true, false),
            blend(CYAN, 0.24)
        );
        assert_eq!(surface_bg("working", 18, true, false, false), SURFACE0);
        assert_ne!(
            surface_bg("blocked", 0, true, true, false),
            surface_bg("blocked", 21, true, true, false)
        );
        assert_ne!(
            surface_bg("error", 0, true, true, false),
            surface_bg("error", 15, true, true, false)
        );

        // Peek status_card_bg: working/done stay neutral TILE_BG; blocked/error breathe.
        assert_eq!(status_card_bg("working", 18), TILE_BG);
        assert_eq!(status_card_bg("done", 18), TILE_BG);
        assert_eq!(status_card_bg("idle", 18), TILE_BG);
        assert_ne!(status_card_bg("blocked", 0), status_card_bg("blocked", 21));
        assert_ne!(status_card_bg("error", 0), status_card_bg("error", 15));

        // Shared status & kind atoms paint directly on their parent bg (never nested boxes).
        for sp in state_spans("blocked", 21, "BLOCKED", YELLOW, Some(TILE_BG), true) {
            assert_eq!(sp.style.bg, Some(TILE_BG));
        }
        for sp in kind_spans("permission", None) {
            assert_eq!(sp.style.bg, None);
        }
    }

    #[test]
    fn glyph_protocol_vg_ui_glyphs() {
        for cp in 0x100000u32..=VG_LAST_REGISTERED_CP {
            let ch = char::from_u32(cp).unwrap();
            assert!(is_glyph_protocol_cp(ch), "U+{cp:X} must be in GP block");
            assert!(
                !is_pua(ch),
                "U+{cp:X} must not trigger 2-cell Nerd Font PUA spacing"
            );
            assert_eq!(char_width(ch), 1, "U+{cp:X} must report 1-cell width");
            let s = ch.to_string();
            assert_eq!(ensure_pua_spacing(&s), s);
        }

        let top_span = card_cap_top(4, TILE_BG);
        assert_eq!(
            top_span.content.as_ref(),
            format!("{VG_CAP_TL}{VG_CAP_TOP}{VG_CAP_TOP}{VG_CAP_TR}")
        );
        let bot_span = card_cap_bot(4, TILE_BG);
        assert_eq!(
            bot_span.content.as_ref(),
            format!("{VG_CAP_BL}{VG_CAP_BOT}{VG_CAP_BOT}{VG_CAP_BR}")
        );

        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 1));
        render_spans(
            &mut buf,
            0,
            0,
            6,
            vec![Span::raw(" "), top_span, Span::raw(" ")],
            None,
        );
        assert_eq!(buf[(0, 0)].symbol(), " ");
        assert_eq!(buf[(1, 0)].symbol(), VG_CAP_TL.to_string());
        assert_eq!(buf[(2, 0)].symbol(), VG_CAP_TOP.to_string());
        assert_eq!(buf[(3, 0)].symbol(), VG_CAP_TOP.to_string());
        assert_eq!(buf[(4, 0)].symbol(), VG_CAP_TR.to_string());
        assert_eq!(buf[(5, 0)].symbol(), " ");
        for x in 1..=4 {
            assert_eq!(buf[(x, 0)].fg, TILE_BG);
            assert_eq!(buf[(x, 0)].bg, Color::Reset);
        }

        // Approach 1 SVG Rounded-Rect buttons & chips use VG_BTN_L / flat seam / VG_BTN_R endcap.
        let btn = button_spans(
            ActionBtn {
                key: "a",
                icon: ICON_PLUS,
                label: "new",
                color: GREEN,
                primary: true,
            },
            false,
            false,
        );
        assert_eq!(btn.first().unwrap().content.as_ref(), VG_BTN_L.to_string());
        assert_eq!(btn[1].content.as_ref(), "a ");
        assert_eq!(btn[1].style.bg, Some(blend(GREEN, 0.36)));
        assert_eq!(btn[2].style.bg, Some(blend(GREEN, 0.22)));
        assert_eq!(btn.last().unwrap().content.as_ref(), VG_BTN_R.to_string());
        assert_eq!(btn.last().unwrap().style.bg, None);

        let chip = chip_spans(ICON_FOLDER, "~/code", PEACH);
        assert_eq!(chip.first().unwrap().content.as_ref(), VG_BTN_L.to_string());
        assert_eq!(chip[1].content.as_ref(), ICON_FOLDER);
        assert_eq!(chip[2].content.as_ref(), " ~/code");
        assert_eq!(chip.last().unwrap().content.as_ref(), VG_BTN_R.to_string());

        // Verify all 168 registrations (U+100000..=U+1000A7) conform to fmt=vg framing.
        let regs = vg_ui_glyph_registrations();
        let messages: Vec<&str> = regs.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert_eq!(
            messages.len(),
            (VG_LAST_REGISTERED_CP - 0x100000 + 1) as usize
        );
        for (idx, msg) in messages.iter().enumerate() {
            let expected_cp = 0x100000u32 + idx as u32;
            let body = msg
                .strip_prefix("\x1b_25a1;r;")
                .expect("APC prefix must start with 25a1;r;");
            let parts: Vec<&str> = body.split(';').collect();
            assert_eq!(
                parts.len(),
                6,
                "U+{expected_cp:X} must have 5 header params + 1 payload (no stray ';' inside vg payload): {body}"
            );
            assert_eq!(parts[0], format!("cp={expected_cp:x}"));
            assert_eq!(parts[1], "fmt=vg");
            assert_eq!(parts[2], "reply=0");
            let expected_ch = char::from_u32(expected_cp).unwrap();
            let (want_vb, want_fit) = if is_vg_wide_icon(expected_ch) {
                ("vb=0,0,100,145", "fit=contain")
            } else {
                ("vb=0,0,100,400", "fit=stretch")
            };
            assert_eq!(parts[3], want_vb, "unexpected vb for U+{expected_cp:X}");
            assert_eq!(parts[4], want_fit, "unexpected fit for U+{expected_cp:X}");
            let payload = parts[5];
            assert!(!payload.is_empty());
            assert!(
                payload
                    .bytes()
                    .all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                "non-ASCII or ';' in payload for U+{expected_cp:X}: {payload}"
            );
            for layer in payload.split('|') {
                let (hdr, path) = layer
                    .split_once(':')
                    .expect("each vg layer must have header:path");
                assert!(
                    hdr.starts_with("fill=")
                        || hdr.starts_with("stroke=")
                        || hdr.starts_with("clip="),
                    "invalid layer header in U+{expected_cp:X}: {hdr}"
                );
                assert!(
                    path.starts_with('M') || path.starts_with('m'),
                    "vg path must start with moveto in U+{expected_cp:X}: {path}"
                );
            }
        }
    }

    #[test]
    fn vg_animation_and_widget_helpers() {
        // 16-frame orbital spinner cycles across VG_SPINNER_BASE..+16 every 2 frames.
        assert_eq!(spinner_char(0) as u32, VG_SPINNER_BASE);
        assert_eq!(spinner_char(1) as u32, VG_SPINNER_BASE);
        assert_eq!(spinner_char(2) as u32, VG_SPINNER_BASE + 1);
        assert_eq!(spinner_char(32) as u32, VG_SPINNER_BASE);

        // 8-frame sonar beacon covers VG_SONAR_BASE..+8 and wraps cleanly.
        assert_eq!(sonar_char("error", 0) as u32, VG_SONAR_BASE);
        assert_eq!(sonar_char("error", 29) as u32, VG_SONAR_BASE + 7);
        assert_eq!(sonar_char("error", 30) as u32, VG_SONAR_BASE);
        assert_eq!(sonar_char("blocked", 0) as u32, VG_SONAR_BASE);
        assert_eq!(sonar_char("blocked", 41) as u32, VG_SONAR_BASE + 7);
        assert_eq!(sonar_char("blocked", 42) as u32, VG_SONAR_BASE);

        // state_glyph routes working -> orbital, blocked/error -> sonar, done -> static check.
        assert_eq!(state_glyph("working", 0).0, format!("{} ", spinner_char(0)));
        assert_eq!(
            state_glyph("blocked", 10).0,
            format!("{} ", sonar_char("blocked", 10))
        );
        assert_eq!(
            state_glyph("error", 10).0,
            format!("{} ", sonar_char("error", 10))
        );
        assert_eq!(state_glyph("done", 10).0, ICON_CHECK);

        // Wide fmt=vg icons carry a trailing space and get 1 extra visual gap before text.
        assert_eq!(icon_gap(&spinner_glyph(0)), " ");
        assert_eq!(icon_gap(&sonar_glyph("blocked", 0)), " ");
        assert_eq!(icon_gap(&donut_glyph(50)), " ");
        assert_eq!(icon_gap(split_map_glyph("3l").unwrap().as_str()), " ");
        assert_eq!(icon_gap(&VG_GUTTER_BAR.to_string()), "");

        // 17-step radial donut clamps 0..=100 into U+100028..=U+100038.
        assert_eq!(donut_char(-10) as u32, VG_DONUT_BASE);
        assert_eq!(donut_char(0) as u32, VG_DONUT_BASE);
        assert_eq!(donut_char(50) as u32, VG_DONUT_BASE + 8);
        assert_eq!(donut_char(100) as u32, VG_DONUT_BASE + 16);
        assert_eq!(donut_char(140) as u32, VG_DONUT_BASE + 16);

        // Split-layout map lookup returns None for single-pane / unknown and glyph for splits.
        assert_eq!(split_map_char(""), None);
        assert_eq!(split_map_char("single"), None);
        assert_eq!(split_map_char("2h"), Some(VG_SPLIT_2H));
        assert_eq!(split_map_char("2v"), Some(VG_SPLIT_2V));
        assert_eq!(split_map_char("3l"), Some(VG_SPLIT_3L));
        assert_eq!(split_map_char("3r"), Some(VG_SPLIT_3R));
        assert_eq!(split_map_char("3t"), Some(VG_SPLIT_3T));
        assert_eq!(split_map_char("3b"), Some(VG_SPLIT_3B));
        assert_eq!(split_map_char("4g"), Some(VG_SPLIT_4G));
        assert_eq!(split_map_char("multi"), Some(VG_SPLIT_MULTI));

        // Seamless vertical rail picks VG_GUTTER_BAR for 1 row and TOP/MID/BOT for multi-row.
        assert_eq!(rail_char(0, 1), VG_GUTTER_BAR);
        assert_eq!(rail_char(0, 3), VG_RAIL_TOP);
        assert_eq!(rail_char(1, 3), VG_RAIL_MID);
        assert_eq!(rail_char(2, 3), VG_RAIL_BOT);

        // Sub-cell capsule progress bar: empty, half, full, and shimmer sweep.
        let p0 = progress_bar_spans(0, 6, BLUE, TILE_BG, 0, true);
        let s0: Vec<char> = p0[0].content.chars().collect();
        assert_eq!(s0.len(), 6);
        assert_eq!(s0[0], VG_PROG_L_EMPTY);
        assert_eq!(s0[5], VG_PROG_R_EMPTY);
        assert!(s0[1..5].iter().all(|&c| c as u32 == VG_PROG_MID_BASE));

        let p50 = progress_bar_spans(50, 6, BLUE, TILE_BG, 0, false);
        let s50: Vec<char> = p50[0].content.chars().collect();
        assert_eq!(s50[0], VG_PROG_L_FULL);
        assert_eq!(s50[1] as u32, VG_PROG_MID_BASE + 8);
        assert_eq!(s50[2] as u32, VG_PROG_MID_BASE + 8);
        assert_eq!(s50[3] as u32, VG_PROG_MID_BASE);
        assert_eq!(s50[5], VG_PROG_R_EMPTY);

        let p100 = progress_bar_spans(100, 6, GREEN, TILE_BG, 2, true);
        let s100: Vec<char> = p100[0].content.chars().collect();
        assert_eq!(s100[0], VG_PROG_L_FULL);
        assert_eq!(s100[5], VG_PROG_R_FULL);
        assert!(s100[1..5].contains(&VG_PROG_SHIMMER));

        // Hairline Toast countdown bottom border.
        let bot_full = frame_bottom_countdown_row(4, YELLOW, Some(1.0));
        let bf: Vec<char> = bot_full[0].content.chars().collect();
        assert_eq!(bf[0], VG_FRAME_BL);
        assert_eq!(bf[5], VG_FRAME_BR);
        assert!(bf[1..5].iter().all(|&c| c as u32 == VG_TOAST_BAR_BASE + 8));

        let bot_half = frame_bottom_countdown_row(4, YELLOW, Some(0.5));
        let bh: Vec<char> = bot_half[0].content.chars().collect();
        assert_eq!(bh[1] as u32, VG_TOAST_BAR_BASE + 8);
        assert_eq!(bh[2] as u32, VG_TOAST_BAR_BASE + 8);
        assert_eq!(bh[3] as u32, VG_TOAST_BAR_BASE);
        assert_eq!(bh[4] as u32, VG_TOAST_BAR_BASE);

        // Glass frame with countdown draws VG_FRAME_* and countdown bottom row.
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 3));
        draw_glass_frame_with_countdown(
            &mut buf,
            Rect::new(0, 0, 8, 3),
            YELLOW,
            vec![],
            vec![],
            None,
            Some(0.0),
        );
        assert_eq!(buf[(0, 0)].symbol(), VG_FRAME_TL.to_string());
        assert_eq!(buf[(7, 0)].symbol(), VG_FRAME_TR.to_string());
        assert_eq!(buf[(0, 1)].symbol(), VG_FRAME_V.to_string());
        assert_eq!(buf[(7, 1)].symbol(), VG_FRAME_V.to_string());
        assert_eq!(buf[(0, 2)].symbol(), VG_FRAME_BL.to_string());
        assert_eq!(
            buf[(1, 2)].symbol(),
            char::from_u32(VG_TOAST_BAR_BASE).unwrap().to_string()
        );
        assert_eq!(buf[(7, 2)].symbol(), VG_FRAME_BR.to_string());

        // Unified 3-cell exclusive col-0 selection rail + unboxed shortcut-digit card_gutter invariants.
        let sel_foc = card_gutter(Some(1), true, false, true, TILE_BG, VG_GUTTER_BAR);
        assert_eq!(spans_width(&sel_foc), 3);
        assert_eq!(sel_foc[0].content.as_ref(), VG_GUTTER_BAR.to_string());
        assert_eq!(sel_foc[0].style.fg, Some(CYAN));
        assert_eq!(sel_foc[1].content.as_ref(), "1 ");
        assert_eq!(sel_foc[1].style.fg, Some(CYAN));

        let sel_unfoc = card_gutter(Some(1), true, false, false, TILE_BG, VG_RAIL_MID);
        assert_eq!(spans_width(&sel_unfoc), 3);
        assert_eq!(sel_unfoc[0].content.as_ref(), VG_RAIL_MID.to_string());
        assert_eq!(sel_unfoc[0].style.fg, Some(OV1));
        assert_eq!(sel_unfoc[1].content.as_ref(), "1 ");
        assert_eq!(sel_unfoc[1].style.fg, Some(TEXT));

        let unsel_unfoc = card_gutter(Some(1), false, false, false, TILE_BG, VG_GUTTER_BAR);
        assert_eq!(spans_width(&unsel_unfoc), 3);
        assert_eq!(unsel_unfoc[0].content.as_ref(), " ");
        assert_eq!(unsel_unfoc[1].content.as_ref(), "1 ");
        assert_eq!(unsel_unfoc[1].style.bg, Some(TILE_BG));
        assert_eq!(unsel_unfoc[1].style.fg, Some(blend(MAUVE, 0.44)));

        let unsel_foc = card_gutter(Some(2), false, false, true, TILE_BG, VG_GUTTER_BAR);
        assert_eq!(spans_width(&unsel_foc), 3);
        assert_eq!(unsel_foc[0].content.as_ref(), " ");
        assert_eq!(unsel_foc[1].content.as_ref(), "2 ");
        assert_eq!(unsel_foc[1].style.bg, Some(TILE_BG));
        assert_eq!(unsel_foc[1].style.fg, Some(blend(MAUVE, 0.72)));

        // Attached/detached/hidden-ghost 2-cell cap-height icons.
        assert_eq!(attach_icon(true), (ICON_ATTACHED, GREEN));
        assert_eq!(attach_icon(false), (ICON_DETACHED, OV1));
        assert_eq!(session_icon(true, false), (ICON_ATTACHED, GREEN));
        assert_eq!(session_icon(false, false), (ICON_DETACHED, OV1));
        assert_eq!(session_icon(true, true), (ICON_GHOST, GREEN));
        assert_eq!(session_icon(false, true), (ICON_GHOST, SURFACE2));
        assert!(
            is_vg_wide_icon(VG_ATTACHED)
                && is_vg_wide_icon(VG_DETACHED)
                && is_vg_wide_icon(VG_GHOST)
                && is_vg_wide_icon(VG_SEARCH)
        );
        assert_eq!(icon_gap(ICON_ATTACHED), " ");
        assert_eq!(icon_gap(ICON_DETACHED), " ");
        assert_eq!(icon_gap(ICON_GHOST), " ");
        assert_eq!(icon_gap(ICON_SEARCH), " ");
    }
}
