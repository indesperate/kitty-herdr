// Kitty Glyph Protocol (25a1, fmt=vg) UI glyph atlas in reserved PUA-B:
// - U+100000..=U+10005D (94 slots): base glass chrome, animations, donuts, split maps, slim-capsule mid 0/8..=8/8, rails & attach/detach.
// - U+10005E..=U+100072 (21 slots): Lucide fg-tinted UI chrome icons (src/icons.rs).
// - U+100073..=U+10009B (41 slots): full-color official brand program icons (src/icons.rs).
// - U+10009C..=U+1000A7 (12 slots): Top Bar pill-rail sentinels/1-row fallbacks + 2-row attached tab caps & bottom hairline rule.
// - U+1000A8..=U+1000AA (3 slots): Hidden/Daemon session Ghost icon, Search magnifying glass & Unseen attention Eye.
// - U+1000AB..=U+1000BC (18 slots): Slim Inset Capsule Progress Bar 0/8..=8/8 rounded endcaps.
// - U+1000BD..=U+1000CC (16 slots): Orientation-specific glass frame borders/shoulders + inner/opaque-overflow card caps.
// - U+1000CD..=U+1003FF (819 slots): free for future custom icon sets.
//
// Sizing contract (verified against kitty/fonts.c):
// - Seamless structural chrome uses `vb=0,0,100,400;fit=stretch` so adjacent cells join with
//   zero subpixel gaps and always stay 1 cell wide (0.25 aspect ratio <= cell aspect ratio).
// - Circular & icon-like glyphs (spinner, sonar, donut, split-map, attach/detach, ghost,
//   search, eye, Lucide & brand icons) use `vb=0,0,100,145;fit=contain` (0.690 aspect ratio ->
//   `desired_cells = 2` for every monospace font with aspect 1.46..2.89), carried with a trailing
//   ASCII space (matching Nerd Font 2-cell icons) so they render at full font cap-height instead of
//   half-size dots.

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

// 8. Top Bar 1:1 Tab Split-Layout Maps (U+100048..=U+10004F, 8 topologies).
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
//     and Unseen attention Eye icon (U+1000AA).
pub const VG_GHOST: char = '\u{1000A8}';
pub const ICON_GHOST: &str = "\u{1000A8} ";
pub const VG_SEARCH: char = '\u{1000A9}';
pub const ICON_SEARCH: &str = "\u{1000A9} ";
pub const VG_EYE: char = '\u{1000AA}';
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

// 16. Orientation-specific glass frame borders + header legend shoulders (U+1000BD..=U+1000C0)
//     and inner-frame / opaque-overflow card caps (U+1000C1..=U+1000CC, 1-cell stretch).
pub const VG_FRAME_BOT: char = '\u{1000BD}';
pub const VG_FRAME_VR: char = '\u{1000BE}';
pub const VG_FRAME_HDR_L: char = '\u{1000BF}';
pub const VG_FRAME_HDR_R: char = '\u{1000C0}';
pub const VG_ICAP_TL: char = '\u{1000C1}';
pub const VG_ICAP_TR: char = '\u{1000C2}';
pub const VG_ICAP_TOP: char = '\u{1000C3}';
pub const VG_ICAP_BL: char = '\u{1000C4}';
pub const VG_ICAP_BR: char = '\u{1000C5}';
pub const VG_ICAP_BOT: char = '\u{1000C6}';
pub const VG_OCAP_TL: char = '\u{1000C7}';
pub const VG_OCAP_TR: char = '\u{1000C8}';
pub const VG_OCAP_TOP: char = '\u{1000C9}';
pub const VG_OCAP_BL: char = '\u{1000CA}';
pub const VG_OCAP_BR: char = '\u{1000CB}';
pub const VG_OCAP_BOT: char = '\u{1000CC}';

#[cfg(test)]
pub const VG_LAST_REGISTERED_CP: u32 = VG_OCAP_BOT as u32;

pub const GLYPH_PROTOCOL_CLEAR: &str = "\x1b_25a1;c;reply=0\x1b\\";

const STRETCH_VB: &str = "0,0,100,400";
const ICON_VB: &str = "0,0,100,145";

const CAP_TL_BODY: &str = "M0 400 L0 360 C0 271.6 36.7 200 82 200 L100 200 L100 400 Z";
const CAP_TL_RIM: &str = "M0 360 C0 271.6 36.7 200 82 200 L100 200";
const CAP_TL_EXT: &str = "M0 360 C0 271.6 36.7 200 82 200 L100 200 L100 0 L0 0 Z";

const CAP_TR_BODY: &str = "M0 200 L18 200 C63.3 200 100 271.6 100 360 L100 400 L0 400 Z";
const CAP_TR_RIM: &str = "M0 200 L18 200 C63.3 200 100 271.6 100 360";
const CAP_TR_EXT: &str = "M0 200 L18 200 C63.3 200 100 271.6 100 360 L100 0 L0 0 Z";

const CAP_BL_BODY: &str = "M0 0 L100 0 L100 200 L82 200 C36.7 200 0 128.4 0 40 Z";
const CAP_BL_SHAD: &str =
    "M100 200 L82 200 C36.7 200 0 128.4 0 40 L0 130 C0 218.4 36.7 290 82 290 L100 290 Z";
const CAP_BL_EXT: &str = "M100 200 L82 200 C36.7 200 0 128.4 0 40 L0 400 L100 400 Z";

const CAP_BR_BODY: &str = "M0 0 L100 0 L100 40 C100 128.4 63.3 200 18 200 L0 200 Z";
const CAP_BR_SHAD: &str =
    "M100 40 C100 128.4 63.3 200 18 200 L0 200 L0 290 L18 290 C63.3 290 100 218.4 100 130 Z";
const CAP_BR_EXT: &str = "M100 40 C100 128.4 63.3 200 18 200 L0 200 L0 400 L100 400 Z";

fn push_vg(out: &mut String, cp: u32, vb: &str, fit: &str, layers: &str) {
    use std::fmt::Write as _;
    let _ = write!(
        out,
        "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb={vb};fit={fit};{layers}\x1b\\"
    );
}

fn push_cap_set(out: &mut String, cps: [char; 6], ext_fill: Option<&str>, body_fill: &str) {
    let [tl, tr, top, bl, br, bot] = cps;
    let ext = |path: &str| match ext_fill {
        Some(col) => format!("fill=nonzero,{col}:{path}|"),
        None => String::new(),
    };
    push_vg(
        out,
        tl as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,{body_fill}:{CAP_TL_BODY}|clip=1,nonzero:{CAP_TL_BODY}|stroke=32/butt/round,#cdd6f424:{CAP_TL_RIM}",
            ext(CAP_TL_EXT)
        ),
    );
    push_vg(
        out,
        tr as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,{body_fill}:{CAP_TR_BODY}|clip=1,nonzero:{CAP_TR_BODY}|stroke=32/butt/round,#cdd6f424:{CAP_TR_RIM}",
            ext(CAP_TR_EXT)
        ),
    );
    push_vg(
        out,
        top as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,{body_fill}:M0 200 H100 V400 H0 Z|fill=nonzero,#cdd6f424:M0 200 H100 V216 H0 Z",
            ext("M0 0 H100 V200 H0 Z")
        ),
    );
    push_vg(
        out,
        bl as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):{CAP_BL_SHAD}|fill=nonzero,{body_fill}:{CAP_BL_BODY}",
            ext(CAP_BL_EXT)
        ),
    );
    push_vg(
        out,
        br as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):{CAP_BR_SHAD}|fill=nonzero,{body_fill}:{CAP_BR_BODY}",
            ext(CAP_BR_EXT)
        ),
    );
    push_vg(
        out,
        bot as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):M0 200 H100 V290 H0 Z|fill=nonzero,{body_fill}:M0 0 H100 V200 H0 Z",
            ext("M0 200 H100 V400 H0 Z")
        ),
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

/// Build APC registration sequences for the full 205-slot `fmt=vg` glyph atlas
/// (`U+100000..=U+1000CC`) at opaque (`1.0`) non-float defaults (used by the Dock Bar,
/// Native-Chrome Toast, and unit tests).
pub fn vg_ui_glyph_registrations() -> String {
    vg_ui_glyph_registrations_for_opacity(1.0, false)
}

/// Build APC registration sequences for the `fmt=vg` glyph atlas calibrated to `opacity`
/// (`0.0..=1.0`). When `float_frame_fill` is `true`, glass frame borders fill only their
/// interior half with `BASE` (`#11111b`) at `opacity` so outer pixels stay `0%` open air.
pub fn vg_ui_glyph_registrations_for_opacity(opacity: f64, float_frame_fill: bool) -> String {
    let clamped = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let aa = (clamped * 255.0).round() as u8;
    let alpha = aa as f64 / 255.0;
    let fg_fill = if aa == 255 {
        "fg".to_owned()
    } else {
        format!("fg@{alpha:.4}")
    };
    let base_hex = if aa == 255 {
        "#11111b".to_owned()
    } else {
        format!("#11111b{aa:02x}")
    };
    let frame_ext = |path: &str| {
        if float_frame_fill {
            format!("fill=nonzero,{base_hex}:{path}|")
        } else {
            String::new()
        }
    };

    let mut out = String::with_capacity(112 * 1024);

    // 1. Glass-rim + soft bottom shadow card caps & curved-sheen pill endcaps (U+100000..=U+100007).
    // Note: U+100000..=U+100005 Order is TL, TR, BL, BR, TOP, BOT.
    push_vg(
        &mut out,
        VG_CAP_TL as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{fg_fill}:{CAP_TL_BODY}|clip=1,nonzero:{CAP_TL_BODY}|stroke=32/butt/round,#cdd6f424:{CAP_TL_RIM}"
        ),
    );
    push_vg(
        &mut out,
        VG_CAP_TR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{fg_fill}:{CAP_TR_BODY}|clip=1,nonzero:{CAP_TR_BODY}|stroke=32/butt/round,#cdd6f424:{CAP_TR_RIM}"
        ),
    );
    push_vg(
        &mut out,
        VG_CAP_BL as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):{CAP_BL_SHAD}|fill=nonzero,{fg_fill}:{CAP_BL_BODY}"
        ),
    );
    push_vg(
        &mut out,
        VG_CAP_BR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):{CAP_BR_SHAD}|fill=nonzero,{fg_fill}:{CAP_BR_BODY}"
        ),
    );
    push_vg(
        &mut out,
        VG_CAP_TOP as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{fg_fill}:M0 200 H100 V400 H0 Z|fill=nonzero,#cdd6f424:M0 200 H100 V216 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_CAP_BOT as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,lin(0 190 0 295 / 0 #0000004c / 1 #00000000):M0 200 H100 V290 H0 Z|fill=nonzero,{fg_fill}:M0 0 H100 V200 H0 Z"
        ),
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
        &format!(
            "{}fill=nonzero,fg:M100 186 L76 186 C57.8 186 43 220 43 262 L43 400 L57 400 L57 262 C57 235.5 65.5 214 76 214 L100 214 Z",
            frame_ext("M57 400 L57 262 C57 235.5 65.5 214 76 214 L100 214 L100 400 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_TR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M0 186 L24 186 C42.2 186 57 220 57 262 L57 400 L43 400 L43 262 C43 235.5 34.5 214 24 214 L0 214 Z",
            frame_ext("M43 400 L43 262 C43 235.5 34.5 214 24 214 L0 214 L0 400 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_BL as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M43 0 L43 138 C43 180 57.8 214 76 214 L100 214 L100 186 L76 186 C65.5 186 57 164.5 57 138 L57 0 Z",
            frame_ext("M100 186 L76 186 C65.5 186 57 164.5 57 138 L57 0 L100 0 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_BR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M57 0 L57 138 C57 180 42.2 214 24 214 L0 214 L0 186 L24 186 C34.5 186 43 164.5 43 138 L43 0 Z",
            frame_ext("M0 186 L24 186 C34.5 186 43 164.5 43 138 L43 0 L0 0 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_H as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M0 186 H100 V214 H0 Z",
            frame_ext("M0 214 H100 V400 H0 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_V as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M43 0 H57 V400 H43 Z",
            frame_ext("M57 0 H100 V400 H57 Z")
        ),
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

    // 12. 21 Lucide fg-tinted UI chrome icons + 41 full-color official program brand icons
    //     (U+10005E..=U+10009B, defined in src/icons.rs).
    crate::icons::append_vg_icon_registrations(&mut out);

    // 13. Top Bar pill-rail sentinels / 1-row fallbacks + attached 2-row browser-style tab top caps
    //     & bottom hairline rule (U+10009C..=U+1000A7).
    // 1-row rail spans y=72..328 (64% height) cleanly inside VG_BTN_L's rounded corner curve;
    // in 2-row attached tab mode, `render_attached_tab_bar` matches this sentinel to draw `VG_TAB_*_CYAN`.
    let tab_fill = if float_frame_fill {
        fg_fill.as_str()
    } else {
        "fg"
    };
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
        &format!(
            "fill=nonzero,{tab_fill}:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=1,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|stroke=32/butt/round,#cdd6f424:M0 384 C0 304.5 34.0 240 76 240 L100 240"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TOP as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 H100 V400 H0 Z|fill=nonzero,#cdd6f424:M0 240 H100 V256 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=1,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|stroke=32/butt/round,#cdd6f424:M0 240 L24 240 C66.0 240 100 304.5 100 384"
        ),
    );
    // Focused/dragged tab top caps carry a clipped (clip=2) ~2px glowing CYAN top accent bar + soft downward wash.
    push_vg(
        &mut out,
        VG_TAB_TL_CYAN as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=2,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TOP_CYAN as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 H100 V400 H0 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TR_CYAN as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=2,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #94e2d53a / 1 #94e2d500):M0 240 H100 V384 H0 Z|fill=nonzero,#94e2d5:M0 240 H100 V274 H0 Z"
        ),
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
        &format!(
            "fill=nonzero,{tab_fill}:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|clip=2,nonzero:M0 400 L0 384 C0 304.5 34.0 240 76 240 L100 240 L100 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TOP_GREEN as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 H100 V400 H0 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z"
        ),
    );
    push_vg(
        &mut out,
        VG_TAB_TR_GREEN as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "fill=nonzero,{tab_fill}:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|clip=2,nonzero:M0 240 L24 240 C66.0 240 100 304.5 100 384 L100 400 L0 400 Z|fill=nonzero,lin(0 240 0 384 / 0 #a6e3a134 / 1 #a6e3a100):M0 240 H100 V384 H0 Z|fill=nonzero,#a6e3a1:M0 240 H100 V274 H0 Z"
        ),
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

    // 16. Unseen attention Eye icon (U+1000AA, Lucide 24x24 mapped to vb=0,0,100,145).
    push_vg(
        &mut out,
        VG_EYE as u32,
        ICON_VB,
        "contain",
        "stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M2.062 12.348a1 1 0 0 1 0-.696a10.75 10.75 0 0 1 19.876 0a1 1 0 0 1 0 .696a10.75 10.75 0 0 1-19.876 0z|stroke=2/round/round,fg,m 4 0 0 4 2 24.5:M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0",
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

    // 18. Orientation-specific glass frame bottom/right borders + top-border legend shoulders (U+1000BD..=U+1000C0).
    push_vg(
        &mut out,
        VG_FRAME_BOT as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M0 186 H100 V214 H0 Z",
            frame_ext("M0 0 H100 V186 H0 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_VR as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M43 0 H57 V400 H43 Z",
            frame_ext("M0 0 H43 V400 H0 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_HDR_L as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M0 186 H14 V214 H0 Z",
            frame_ext("M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 214 L0 214 L0 400 L100 400 Z")
        ),
    );
    push_vg(
        &mut out,
        VG_FRAME_HDR_R as u32,
        STRETCH_VB,
        "stretch",
        &format!(
            "{}fill=nonzero,fg:M86 186 H100 V214 H86 Z",
            frame_ext("M0 0 L24 0 C58.2 0 86 50.1 86 112 L86 214 L100 214 L100 400 L0 400 Z")
        ),
    );

    // 19. Disjoint inner-frame card caps (`VG_ICAP_*`, U+1000C1..=U+1000C6) and opaque-overflow
    //     fallback card caps (`VG_OCAP_*`, U+1000C7..=U+1000CC) to eliminate double-blending inside glass frames.
    push_cap_set(
        &mut out,
        [
            VG_ICAP_TL,
            VG_ICAP_TR,
            VG_ICAP_TOP,
            VG_ICAP_BL,
            VG_ICAP_BR,
            VG_ICAP_BOT,
        ],
        Some(base_hex.as_str()),
        &fg_fill,
    );
    push_cap_set(
        &mut out,
        [
            VG_OCAP_TL,
            VG_OCAP_TR,
            VG_OCAP_TOP,
            VG_OCAP_BL,
            VG_OCAP_BR,
            VG_OCAP_BOT,
        ],
        float_frame_fill.then_some(base_hex.as_str()),
        "fg",
    );

    out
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
}
