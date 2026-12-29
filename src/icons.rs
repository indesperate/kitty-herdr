//! Embedded Kitty Glyph Protocol (`25a1`, `fmt=vg`) UI chrome & Rex 5:4 capsule icons.
//!
//! Atlas allocation (continuing after the base UI chrome/animation glyphs `U+100000..=U+10005B`):
//! - `U+10005C..=U+10005D` (2 slots): Rex 5:4 Session Attach / Detach capsules (`ICON_ATTACHED`, `ICON_DETACHED`).
//! - `U+10005E..=U+100072` (21 slots): 20 Rex 5:4 UI chrome capsules + monochrome `fg`-tinted `ICON_CHECK` (`U+100068`).
//! - `U+100073..=U+10009B` (41 slots), `U+1000E8..=U+1000ED` (6 slots), & `U+1000EF..=U+1000F7` (9 slots):
//!   Full-color Rex 5:4 (`30×24`) program & Session/Activity system capsules (56 badged-pool capsules).
//! - `U+1000A8` (1 slot) & `U+1000F8` (1 slot): Rex 5:4 Hidden Ghost (`ICON_GHOST`) & Hidden+Open Ghost (`ICON_GHOST_OPEN`).
//!
//! Monochrome `ICON_CHECK` (`U+100068`) uses `vb=0,0,100,145;fit=contain` (`desired_cells = 2`).
//! Full-color Rex 5:4 capsules use aspect-aware 2-cell `vb=0,0,{vb_w},1450;fit=contain`
//! (`vb_w = floor(1450 * 2 * cell_aspect * 0.985)`) so they keep `desired_cells = 2` on every
//! font while rendering at the exact same height as Top Bar solo capsules.

use crate::theme::{BLUE, CYAN, GREEN, MAUVE, OV1, PEACH, RED, TEXT, YELLOW};
use crate::vg_atlas::svg_rrect;
use ratatui::style::Color;
use std::fmt::Write as _;

#[cfg(test)]
const VG_ATTACH_FIRST_CP: u32 = 0x10005C;
#[cfg(test)]
const VG_ATTACH_LAST_CP: u32 = 0x10005D;
const VG_ICON_FIRST_CP: u32 = 0x10005E;
const VG_CHECK_CP: u32 = 0x100068;
const VG_PROG_FIRST_CP: u32 = 0x100073;
const VG_ICON_LAST_CP: u32 = 0x10009B;
const VG_GHOST_CP: u32 = 0x1000A8;
const VG_PROG_EXT_FIRST_CP: u32 = 0x1000E8;
const VG_PROG_EXT_LAST_CP: u32 = 0x1000ED;
const VG_PROG_EXT2_FIRST_CP: u32 = 0x1000EF;
const VG_PROG_EXT2_LAST_CP: u32 = 0x1000F7;
const VG_GHOST_OPEN_CP: u32 = 0x1000F8;

/// Whether `c` is a 2-cell UI or full-color Rex capsule icon registered by this module.
pub(crate) fn is_vg_icon_cp(c: char) -> bool {
    let cp = c as u32;
    (VG_ICON_FIRST_CP..VG_PROG_FIRST_CP).contains(&cp)
        || is_rex_capsule_cp(cp)
        || cp == VG_GHOST_OPEN_CP
}

/// Whether `cp` is registered using the aspect-aware Rex 5:4 static capsule layout (`vb=0,0,{vb_w},1450`).
#[cfg(test)]
pub(crate) fn is_static_rex_capsule_cp(cp: u32) -> bool {
    matches!(
        cp,
        VG_ATTACH_FIRST_CP..=VG_ATTACH_LAST_CP
            | VG_ICON_FIRST_CP..=0x100067
            | 0x100069..=0x100072
            | VG_GHOST_CP
            | VG_GHOST_OPEN_CP
    ) || is_rex_capsule_cp(cp)
}

/// Specification for a unified 5:4 (`30×24`, center `(15, 12)`) Rex-style program capsule.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RexCapsuleSpec {
    pub cp: u32,
    /// Top vertical gradient stop (`#RRGGBB`).
    pub top: &'static str,
    /// Bottom vertical gradient stop (`#RRGGBB`).
    pub bot: &'static str,
    /// Light pearl/cream capsule (`true`) vs rich colored/dark capsule (`false`).
    pub light: bool,
    /// Centered vector mark layers in canonical `30×24` capsule space (`fmt=vg` layers).
    pub mark: &'static str,
}

/// Frosted silver-pearl fallback terminal capsule (`>_`, `U+1000EF`) used consistently across
/// Top Bar, Toast, Activity, Hub Panes, and Inspector for unrecognized/generic programs.
pub(crate) const FALLBACK_TERM_CAPSULE: RexCapsuleSpec = RexCapsuleSpec {
    cp: 0x1000EF,
    top: "#eef2f8",
    bot: "#cfd7e6",
    light: true,
    mark: "stroke=2.25/round/round,#1e2433:M8.8 8 L13.8 12 L8.8 16|fill=nonzero,#475569:M15.8 14.3 H21.0 A1.15 1.15 0 0 1 22.15 15.45 V15.65 A1.15 1.15 0 0 1 21.0 16.8 H15.8 A1.15 1.15 0 0 1 14.65 15.65 V15.45 A1.15 1.15 0 0 1 15.8 14.3 Z",
};

/// Resolve the 5:4 Rex capsule spec for any program or system icon codepoint (falling back to Frost `>_`).
pub(crate) fn rex_capsule_spec(cp: u32) -> &'static RexCapsuleSpec {
    if let Some(spec) = cp
        .checked_sub(VG_PROG_FIRST_CP)
        .and_then(|idx| REX_CAPSULE_SPECS.get(idx as usize))
    {
        return spec;
    }
    if let Some(spec) = cp
        .checked_sub(VG_PROG_EXT_FIRST_CP)
        .and_then(|idx| REX_CAPSULE_EXT_SPECS.get(idx as usize))
    {
        return spec;
    }
    if let Some(spec) = cp
        .checked_sub(VG_PROG_EXT2_FIRST_CP)
        .and_then(|idx| REX_CAPSULE_EXT2_SPECS.get(idx as usize))
    {
        return spec;
    }
    &FALLBACK_TERM_CAPSULE
}

/// Canonical `30×24` Rex top-right corner cutout unseen dot geometry (Rex Signature Blue).
/// Sized so the colored dot (`x <= 29.5`) clears `halo(0)` cleanly on 2p/3p stacks with `clip=N,evenodd`.
pub(crate) const REX_DOT_CX: f64 = 25.5;
pub(crate) const REX_DOT_CY: f64 = 4.1;
pub(crate) const REX_DOT_R: f64 = 4.0;
pub(crate) const REX_DOT_CUT_R: f64 = 5.4;
const REX_DOT_FILL_PATH: &str = "M21.5 4.1 A4 4 0 1 0 29.5 4.1 A4 4 0 1 0 21.5 4.1 Z";

/// Build an SVG circle path in viewBox coordinates for true alpha=0 `clip=N,evenodd` cutouts.
pub(crate) fn svg_circle(cx: f64, cy: f64, r: f64) -> String {
    let mut out = String::with_capacity(64);
    out.push('M');
    fmt_vg_num(&mut out, cx - r);
    out.push(' ');
    fmt_vg_num(&mut out, cy);
    out.push_str(" A");
    fmt_vg_num(&mut out, r);
    out.push(' ');
    fmt_vg_num(&mut out, r);
    out.push_str(" 0 1 0 ");
    fmt_vg_num(&mut out, cx + r);
    out.push(' ');
    fmt_vg_num(&mut out, cy);
    out.push_str(" A");
    fmt_vg_num(&mut out, r);
    out.push(' ');
    fmt_vg_num(&mut out, r);
    out.push_str(" 0 1 0 ");
    fmt_vg_num(&mut out, cx - r);
    out.push(' ');
    fmt_vg_num(&mut out, cy);
    out.push_str(" Z");
    out
}

/// Dynamic Hub badged Rex capsule pool (`U+100100..=U+100137`, 56 deterministic slots:
/// slot 0 = fallback `ICON_PROG_TERM`, 1..=41 = core Rex capsules, 42..=47 = extended capsules,
/// 48 = `ICON_PROG_SLEEP`, 49..=55 = Session/Activity system Rex capsules).
/// Safe alongside Top Bar's `U+100100..=U+1003FB` stack pool because Hub and Bar are separate Kitty windows.
pub(crate) const HUB_BADGED_REX_BASE: u32 = 0x100100;

/// Map any Rex capsule codepoint to its deterministic `0..56` badged-capsule slot index.
pub(crate) fn rex_capsule_slot_index(cp: u32) -> usize {
    if let Some(idx) = cp
        .checked_sub(VG_PROG_FIRST_CP)
        .filter(|&i| (i as usize) < REX_CAPSULE_SPECS.len())
    {
        return 1 + idx as usize;
    }
    if let Some(idx) = cp
        .checked_sub(VG_PROG_EXT_FIRST_CP)
        .filter(|&i| (i as usize) < REX_CAPSULE_EXT_SPECS.len())
    {
        return 1 + REX_CAPSULE_SPECS.len() + idx as usize;
    }
    if let Some(idx) = cp
        .checked_sub(VG_PROG_EXT2_FIRST_CP + 1)
        .filter(|&i| (i as usize + 1) < REX_CAPSULE_EXT2_SPECS.len())
    {
        return 1 + REX_CAPSULE_SPECS.len() + REX_CAPSULE_EXT_SPECS.len() + idx as usize;
    }
    0
}

/// Deterministic dynamic Glyph Protocol codepoint (`U+100100..=U+100137`) for a Hub Rex capsule
/// wearing the Rex Signature Blue top-right corner cutout dot (`clip=N,evenodd`).
pub(crate) fn badged_rex_capsule_char(icon: &str) -> char {
    let cp = icon
        .chars()
        .next()
        .map_or(FALLBACK_TERM_CAPSULE.cp, |c| c as u32);
    char::from_u32(HUB_BADGED_REX_BASE + rex_capsule_slot_index(cp) as u32).unwrap_or(' ')
}

/// Whether `cp` has an explicit badged/stackable program or Top Bar system Rex capsule
/// (`U+100073..=U+10009B`, `U+1000E8..=U+1000ED`, or `U+1000EF..=U+1000F7`).
pub(crate) fn is_rex_capsule_cp(cp: u32) -> bool {
    matches!(
        cp,
        VG_PROG_FIRST_CP..=VG_ICON_LAST_CP
            | VG_PROG_EXT_FIRST_CP..=VG_PROG_EXT_LAST_CP
            | VG_PROG_EXT2_FIRST_CP..=VG_PROG_EXT2_LAST_CP
    )
}

// 20 Rex 5:4 UI chrome capsules + monochrome `ICON_CHECK` (U+10005E..=U+100072).

#[cfg(test)]
pub const ICON_SESSIONS: &str = "\u{10005e} ";
#[cfg(test)]
pub const ICON_INBOX: &str = "\u{10005f} ";
pub const ICON_BELL: &str = "\u{100060} ";
pub(crate) const ICON_LOCAL: &str = "\u{100061} ";
pub const ICON_REMOTE: &str = "\u{100062} ";
pub(crate) const ICON_OFFLINE: &str = "\u{100063} ";
pub const ICON_TAB: &str = "\u{100064} ";
pub const ICON_FOLDER: &str = "\u{100065} ";
pub const ICON_WARN: &str = "\u{100066} ";
pub const ICON_ERR: &str = "\u{100067} ";
pub const ICON_CHECK: &str = "\u{100068} ";
pub const ICON_TERM: &str = "\u{100069} ";
pub(crate) const ICON_CMD: &str = "\u{10006a} ";
pub const ICON_PLUS: &str = "\u{10006b} ";
pub const ICON_EDIT: &str = "\u{10006c} ";
// U+10006D..=U+100070 (trash, split-r, split-d, close) stay registered in REX_UI_TAIL_SPECS.
#[cfg(test)]
pub const ICON_HUB: &str = "\u{100071} ";
pub const ICON_ZOOM: &str = "\u{100072} ";

// 41 full-color Rex 5:4 capsule program icons (U+100073..=U+10009B).
const ICON_PROG_AGY: &str = "\u{100073} ";
const ICON_PROG_CLAUDE: &str = "\u{100074} ";
const ICON_PROG_CODEX: &str = "\u{100075} ";
const ICON_PROG_OPENCODE: &str = "\u{100076} ";
const ICON_PROG_PI: &str = "\u{100077} ";
const ICON_PROG_NVIM: &str = "\u{100078} ";
const ICON_PROG_VIM: &str = "\u{100079} ";
const ICON_PROG_FISH: &str = "\u{10007a} ";
const ICON_PROG_BASH: &str = "\u{10007b} ";
const ICON_PROG_ZSH: &str = "\u{10007c} ";
const ICON_PROG_NUSHELL: &str = "\u{10007d} ";
const ICON_PROG_GIT: &str = "\u{10007e} ";
const ICON_PROG_JJ: &str = "\u{10007f} ";
const ICON_PROG_YAZI: &str = "\u{100080} ";
const ICON_PROG_TUICR: &str = "\u{100081} ";
const ICON_PROG_GDB: &str = "\u{100082} ";
const ICON_PROG_TMUX: &str = "\u{100083} ";
const ICON_PROG_SSH: &str = "\u{100084} ";
const ICON_PROG_PARU: &str = "\u{100085} ";
const ICON_PROG_MPV: &str = "\u{100086} ";
const ICON_PROG_BTOP: &str = "\u{100087} ";
const ICON_PROG_MAN: &str = "\u{100088} ";
const ICON_PROG_CARGO: &str = "\u{100089} ";
const ICON_PROG_GH: &str = "\u{10008a} ";
const ICON_PROG_GO: &str = "\u{10008b} ";
const ICON_PROG_BUN: &str = "\u{10008c} ";
const ICON_PROG_MISE: &str = "\u{10008d} ";
const ICON_PROG_JUST: &str = "\u{10008e} ";
const ICON_PROG_FZF: &str = "\u{10008f} ";
const ICON_PROG_BAT: &str = "\u{100090} ";
const ICON_PROG_DOCKER: &str = "\u{100091} ";
const ICON_PROG_PYTHON: &str = "\u{100092} ";
const ICON_PROG_NODE: &str = "\u{100093} ";
const ICON_PROG_UV: &str = "\u{100094} ";
const ICON_PROG_ZIG: &str = "\u{100095} ";
const ICON_PROG_PNPM: &str = "\u{100096} ";
const ICON_PROG_NPM: &str = "\u{100097} ";
const ICON_PROG_YARN: &str = "\u{100098} ";
const ICON_PROG_CMAKE: &str = "\u{100099} ";
const ICON_PROG_MAKE: &str = "\u{10009a} ";
const ICON_PROG_NINJA: &str = "\u{10009b} ";

// 6 extended full-color Rex 5:4 capsule program icons (U+1000E8..=U+1000ED).
const ICON_PROG_CLANG: &str = "\u{1000e8} ";
const ICON_PROG_LOGS: &str = "\u{1000e9} ";
const ICON_PROG_FFMPEG: &str = "\u{1000ea} ";
const ICON_PROG_SYNC: &str = "\u{1000eb} ";
const ICON_PROG_JUPYTER: &str = "\u{1000ec} ";
const ICON_PROG_DISK: &str = "\u{1000ed} ";

// 2 additional full-color Rex 5:4 program capsules (U+1000EF..=U+1000F0): generic Frost Terminal & sleep.
pub const ICON_PROG_TERM: &str = "\u{1000ef} ";
const ICON_PROG_SLEEP: &str = "\u{1000f0} ";

// 7 full-color Rex 5:4 Session & Activity system capsules (U+1000F1..=U+1000F7).
pub const ICON_REX_SESSION_LOCAL: &str = "\u{1000f1} ";
const ICON_REX_SESSION_REMOTE: &str = "\u{1000f2} ";
const ICON_REX_ACTIVITY_QUIET: &str = "\u{1000f3} ";
const ICON_REX_ACTIVITY_WORKING: &str = "\u{1000f4} ";
const ICON_REX_ACTIVITY_BLOCKED: &str = "\u{1000f5} ";
const ICON_REX_ACTIVITY_ERROR: &str = "\u{1000f6} ";
const ICON_REX_ACTIVITY_DONE: &str = "\u{1000f7} ";

// Hidden + Open/Attached Ghost Rex 5:4 capsule (U+1000F8).
pub(crate) const ICON_GHOST_OPEN: &str = "\u{1000f8} ";

/// Resolve the Rex 5:4 Session capsule (`ICON_REX_SESSION_REMOTE` vs `ICON_REX_SESSION_LOCAL`).
pub fn session_rex_icon(is_remote: bool) -> &'static str {
    if is_remote {
        ICON_REX_SESSION_REMOTE
    } else {
        ICON_REX_SESSION_LOCAL
    }
}

/// Resolve the Rex 5:4 Activity capsule for the highest-priority state (or quiet).
pub fn activity_rex_icon(top_state: Option<&str>) -> &'static str {
    match top_state {
        Some("error") => ICON_REX_ACTIVITY_ERROR,
        Some("blocked") => ICON_REX_ACTIVITY_BLOCKED,
        Some("working") => ICON_REX_ACTIVITY_WORKING,
        Some("done") => ICON_REX_ACTIVITY_DONE,
        _ => ICON_REX_ACTIVITY_QUIET,
    }
}

const ICON_VB: &str = "0,0,100,145";
const VG_CHECK_LAYERS: &str = "stroke=2,fg,m 4 0 0 4 2 24.5:M20 6 9 17l-5-5";

/// 2 Rex 5:4 Session row attachment capsules (`U+10005C..=U+10005D`: Attached / Detached).
const REX_SESSION_ATTACH_SPECS: &[RexCapsuleSpec] = &[
    // 0x10005C ICON_ATTACHED — Emerald-Green Satin + Crisp White Linked Chain
    RexCapsuleSpec {
        cp: 0x10005C,
        top: "#3ec97d",
        bot: "#18874b",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M13.3 8.2 H10.6 A3.8 3.8 0 0 0 10.6 15.8 H13.3 M16.7 8.2 H19.4 A3.8 3.8 0 0 1 19.4 15.8 H16.7|stroke=2.2/round/round,#ffffff:M11.6 12 H18.4",
    },
    // 0x10005D ICON_DETACHED — Graphite-Slate Satin + Muted Split Chain Link
    RexCapsuleSpec {
        cp: 0x10005D,
        top: "#454b66",
        bot: "#262a3d",
        light: false,
        mark: "stroke=2/round/round,#9aa4c2:M12.2 8.2 H10.3 A3.8 3.8 0 0 0 10.3 15.8 H12.2 M17.8 8.2 H19.7 A3.8 3.8 0 0 1 19.7 15.8 H17.8|stroke=1.6/round/round,#7f849c:M14.1 6.7 L15.9 9.1 M14.1 14.9 L15.9 17.3",
    },
];

/// First 10 Rex 5:4 UI chrome capsules (`U+10005E..=U+100067`, immediately preceding monochrome `ICON_CHECK`).
const REX_UI_HEAD_SPECS: &[RexCapsuleSpec] = &[
    // 0x10005E ICON_SESSIONS — Teal-Cyan Satin + Crisp White Layered Workspace Panes
    RexCapsuleSpec {
        cp: 0x10005E,
        top: "#4fd4c7",
        bot: "#1b8e8c",
        light: false,
        mark: "stroke=1.6/round/round,#ffffff85:M13.5 5.5 H20.5 A2.3 2.3 0 0 1 22.8 7.8 V12.6 A2.3 2.3 0 0 1 20.5 14.9 H13.5 A2.3 2.3 0 0 1 11.2 12.6 V7.8 A2.3 2.3 0 0 1 13.5 5.5 Z|fill=nonzero,#ffffff38:M9.5 8.8 H17.1 A2.3 2.3 0 0 1 19.4 11.1 V16.3 A2.3 2.3 0 0 1 17.1 18.6 H9.5 A2.3 2.3 0 0 1 7.2 16.3 V11.1 A2.3 2.3 0 0 1 9.5 8.8 Z|stroke=1.8/round/round,#ffffff:M9.5 8.8 H17.1 A2.3 2.3 0 0 1 19.4 11.1 V16.3 A2.3 2.3 0 0 1 17.1 18.6 H9.5 A2.3 2.3 0 0 1 7.2 16.3 V11.1 A2.3 2.3 0 0 1 9.5 8.8 Z|stroke=1.6/round/round,#ffffff:M7.8 12.1 H18.8",
    },
    // 0x10005F ICON_INBOX — Graphite-Slate Satin + Calm Pulse Waveform
    RexCapsuleSpec {
        cp: 0x10005F,
        top: "#3f445c",
        bot: "#25283a",
        light: false,
        mark: "stroke=1.9/round/round,#bac2de:M7.5 12 H10.7 L12.5 8 L15.3 16 L17.3 12 H22.5",
    },
    // 0x100060 ICON_BELL — Cobalt-Blue Satin + Crisp White Notification Bell
    RexCapsuleSpec {
        cp: 0x100060,
        top: "#64a0fb",
        bot: "#2b64d8",
        light: false,
        mark: "fill=nonzero,#ffffff33:M10.2 15.6 H19.8 C18.6 14.4 18.2 13.2 18.2 10.9 A3.2 3.2 0 1 0 11.8 10.9 C11.8 13.2 11.4 14.4 10.2 15.6 Z|stroke=1.8/round/round,#ffffff:M10.2 15.6 H19.8 C18.6 14.4 18.2 13.2 18.2 10.9 A3.2 3.2 0 1 0 11.8 10.9 C11.8 13.2 11.4 14.4 10.2 15.6 Z|stroke=1.9/round/round,#ffffff:M13.6 18.2 A1.6 1.6 0 0 0 16.4 18.2",
    },
    // 0x100061 ICON_LOCAL — Teal-Cyan Satin + Crisp White Laptop (distinct from SESSIONS panes)
    RexCapsuleSpec {
        cp: 0x100061,
        top: "#4fd4c7",
        bot: "#1b8e8c",
        light: false,
        mark: "fill=nonzero,#ffffff38:M10.1 6.3 H19.9 A1.7 1.7 0 0 1 21.6 8.0 V13.0 A1.7 1.7 0 0 1 19.9 14.7 H10.1 A1.7 1.7 0 0 1 8.4 13.0 V8.0 A1.7 1.7 0 0 1 10.1 6.3 Z|stroke=1.8/round/round,#ffffff:M10.1 6.3 H19.9 A1.7 1.7 0 0 1 21.6 8.0 V13.0 A1.7 1.7 0 0 1 19.9 14.7 H10.1 A1.7 1.7 0 0 1 8.4 13.0 V8.0 A1.7 1.7 0 0 1 10.1 6.3 Z|stroke=2.1/round/round,#ffffff:M6.6 17.3 H23.4",
    },
    // 0x100062 ICON_REMOTE — Mauve-Violet Satin + Crisp White Server Rack
    RexCapsuleSpec {
        cp: 0x100062,
        top: "#c08bf8",
        bot: "#7a45d6",
        light: false,
        mark: "fill=nonzero,#ffffff2e:M9.2 5.8 H20.8 A1.8 1.8 0 0 1 22.6 7.6 V9.2 A1.8 1.8 0 0 1 20.8 11.0 H9.2 A1.8 1.8 0 0 1 7.4 9.2 V7.6 A1.8 1.8 0 0 1 9.2 5.8 Z|stroke=1.7/round/round,#ffffff:M9.2 5.8 H20.8 A1.8 1.8 0 0 1 22.6 7.6 V9.2 A1.8 1.8 0 0 1 20.8 11.0 H9.2 A1.8 1.8 0 0 1 7.4 9.2 V7.6 A1.8 1.8 0 0 1 9.2 5.8 Z|stroke=1.7/round/round,#ffffff:M9.2 13.0 H20.8 A1.8 1.8 0 0 1 22.6 14.8 V16.4 A1.8 1.8 0 0 1 20.8 18.2 H9.2 A1.8 1.8 0 0 1 7.4 16.4 V14.8 A1.8 1.8 0 0 1 9.2 13.0 Z|fill=nonzero,#ffffff:M9.55 8.4 A1.05 1.05 0 1 0 11.65 8.4 A1.05 1.05 0 1 0 9.55 8.4 Z|fill=nonzero,#ffffff:M9.55 15.6 A1.05 1.05 0 1 0 11.65 15.6 A1.05 1.05 0 1 0 9.55 15.6 Z|stroke=1.5/round/round,#ffffff85:M14.2 8.4 H19.6 M14.2 15.6 H19.6",
    },
    // 0x100063 ICON_OFFLINE — Dark Ruby Satin + Slashed Server Rack
    RexCapsuleSpec {
        cp: 0x100063,
        top: "#5c2d3f",
        bot: "#341825",
        light: false,
        mark: "stroke=1.6/round/round,#f38ba880:M9.2 5.8 H20.8 A1.8 1.8 0 0 1 22.6 7.6 V9.2 A1.8 1.8 0 0 1 20.8 11.0 H9.2 A1.8 1.8 0 0 1 7.4 9.2 V7.6 A1.8 1.8 0 0 1 9.2 5.8 Z M9.2 13.0 H20.8 A1.8 1.8 0 0 1 22.6 14.8 V16.4 A1.8 1.8 0 0 1 20.8 18.2 H9.2 A1.8 1.8 0 0 1 7.4 16.4 V14.8 A1.8 1.8 0 0 1 9.2 13.0 Z|stroke=2.1/round/round,#f38ba8:M9.5 18.2 L20.5 5.8",
    },
    // 0x100064 ICON_TAB — Periwinkle Indigo Satin + Split Panes Layout
    RexCapsuleSpec {
        cp: 0x100064,
        top: "#7b93fb",
        bot: "#465fd6",
        light: false,
        mark: "fill=nonzero,#ffffff47:M9.3 7.1 H11.9 A1 1 0 0 1 12.9 8.1 V15.9 A1 1 0 0 1 11.9 16.9 H9.3 A1 1 0 0 1 8.3 15.9 V8.1 A1 1 0 0 1 9.3 7.1 Z|stroke=1.8/round/round,#ffffff:M9.1 5.6 H20.9 A2.3 2.3 0 0 1 23.2 7.9 V16.1 A2.3 2.3 0 0 1 20.9 18.4 H9.1 A2.3 2.3 0 0 1 6.8 16.1 V7.9 A2.3 2.3 0 0 1 9.1 5.6 Z|stroke=1.6/round/round,#ffffff:M14.4 5.8 V18.2 M14.4 12 H23.0",
    },
    // 0x100065 ICON_FOLDER — Warm Peach-Amber Satin + Crisp White Folder
    RexCapsuleSpec {
        cp: 0x100065,
        top: "#f7ad7e",
        bot: "#d46d3a",
        light: false,
        mark: "fill=nonzero,#ffffff38:M7.6 8.2 A1.7 1.7 0 0 1 9.3 6.5 H12.7 L14.4 8.3 H20.7 A1.7 1.7 0 0 1 22.4 10.0 V16.1 A1.7 1.7 0 0 1 20.7 17.8 H9.3 A1.7 1.7 0 0 1 7.6 16.1 Z|stroke=1.8/round/round,#ffffff:M7.6 8.2 A1.7 1.7 0 0 1 9.3 6.5 H12.7 L14.4 8.3 H20.7 A1.7 1.7 0 0 1 22.4 10.0 V16.1 A1.7 1.7 0 0 1 20.7 17.8 H9.3 A1.7 1.7 0 0 1 7.6 16.1 Z",
    },
    // 0x100066 ICON_WARN — Amber-Gold Satin + High-Contrast Dark Warning Triangle
    RexCapsuleSpec {
        cp: 0x100066,
        top: "#f6c768",
        bot: "#d48a1c",
        light: false,
        mark: "stroke=1.95/round/round,#2b1e08:M15 6.2 L21.8 17.5 H8.2 Z|stroke=1.9/round/round,#2b1e08:M15 10.2 V13.3|fill=nonzero,#2b1e08:M14 15.3 A1 1 0 1 0 16 15.3 A1 1 0 1 0 14 15.3 Z",
    },
    // 0x100067 ICON_ERR — Ruby-Red Satin + Crisp White Alert Circle
    RexCapsuleSpec {
        cp: 0x100067,
        top: "#f47195",
        bot: "#c42c57",
        light: false,
        mark: "stroke=1.85/round/round,#ffffff:M8.7 12 A6.3 6.3 0 1 0 21.3 12 A6.3 6.3 0 1 0 8.7 12 Z|stroke=2.1/round/round,#ffffff:M15 8.7 V12.4|fill=nonzero,#ffffff:M13.85 15.1 A1.15 1.15 0 1 0 16.15 15.1 A1.15 1.15 0 1 0 13.85 15.1 Z",
    },
];

/// Remaining 10 Rex 5:4 UI chrome capsules (`U+100069..=U+100072`, following monochrome `ICON_CHECK`).
const REX_UI_TAIL_SPECS: &[RexCapsuleSpec] = &[
    // 0x100069 ICON_TERM — Ocean-Cyan Satin + Crisp White Peek Eye
    RexCapsuleSpec {
        cp: 0x100069,
        top: "#45bfd8",
        bot: "#1b7999",
        light: false,
        mark: "stroke=1.85/round/round,#ffffff:M6.4 12 C8.6 8.3 11.6 6.6 15 6.6 C18.4 6.6 21.4 8.3 23.6 12 C21.4 15.7 18.4 17.4 15 17.4 C11.6 17.4 8.6 15.7 6.4 12 Z|fill=nonzero,#ffffff40:M12.3 12 A2.7 2.7 0 1 0 17.7 12 A2.7 2.7 0 1 0 12.3 12 Z|stroke=1.7/round/round,#ffffff:M12.3 12 A2.7 2.7 0 1 0 17.7 12 A2.7 2.7 0 1 0 12.3 12 Z",
    },
    // 0x10006A ICON_CMD — Warm Amber Satin + High-Contrast Dark `>_` Kind Tag
    RexCapsuleSpec {
        cp: 0x10006A,
        top: "#f5c16c",
        bot: "#c88322",
        light: false,
        mark: "stroke=2.2/round/round,#2b1e08:M9.0 8.2 L13.8 12 L9.0 15.8 M15.4 15.6 H21.0",
    },
    // 0x10006B ICON_PLUS — Hollow Dashed 5:4 Empty-Slot Capsule (`fg`-tinted, zero solid fill)
    RexCapsuleSpec {
        cp: 0x10006B,
        top: "",
        bot: "",
        light: false,
        mark: "stroke=1.7/round/round,fg@0.62:M1.8 6.2 A4.4 4.4 0 0 1 6.2 1.8 M9.0 1.8 H13.5 M16.5 1.8 H21.0 M23.8 1.8 A4.4 4.4 0 0 1 28.2 6.2 M28.2 9.5 V14.5 M28.2 17.8 A4.4 4.4 0 0 1 23.8 22.2 M21.0 22.2 H16.5 M13.5 22.2 H9.0 M6.2 22.2 A4.4 4.4 0 0 1 1.8 17.8 M1.8 14.5 V9.5|stroke=2.3/round/round,fg:M15 7.6 V16.4 M10.6 12 H19.4",
    },
    // 0x10006C ICON_EDIT — Mauve-Violet Satin + Crisp White Pencil
    RexCapsuleSpec {
        cp: 0x10006C,
        top: "#c08bf8",
        bot: "#7a45d6",
        light: false,
        mark: "fill=nonzero,#ffffff33:M17.8 6.8 L20.2 9.2 L12.8 16.6 L9.6 17.4 L10.4 14.2 Z|stroke=1.8/round/round,#ffffff:M17.8 6.8 L20.2 9.2 L12.8 16.6 L9.6 17.4 L10.4 14.2 Z",
    },
    // 0x10006D ICON_TRASH — Ruby-Red Satin + Crisp White Trash Bin
    RexCapsuleSpec {
        cp: 0x10006D,
        top: "#f47195",
        bot: "#c42c57",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M9.4 8.6 H20.6 M12.6 8.6 V7 A1 1 0 0 1 13.6 6 H16.4 A1 1 0 0 1 17.4 7 V8.6 M10.8 8.6 L11.4 17.0 A1.2 1.2 0 0 0 12.6 18.1 H17.4 A1.2 1.2 0 0 0 18.6 17.0 L19.2 8.6",
    },
    // 0x10006E ICON_SPLIT_R — Mint-Emerald Satin + Vertical Split Frame
    RexCapsuleSpec {
        cp: 0x10006E,
        top: "#54d4a6",
        bot: "#208c6c",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M9.6 6 H20.4 A2.2 2.2 0 0 1 22.6 8.2 V15.8 A2.2 2.2 0 0 1 20.4 18 H9.6 A2.2 2.2 0 0 1 7.4 15.8 V8.2 A2.2 2.2 0 0 1 9.6 6 Z M15 6.2 V17.8",
    },
    // 0x10006F ICON_SPLIT_D — Violet-Indigo Satin + Horizontal Split Frame
    RexCapsuleSpec {
        cp: 0x10006F,
        top: "#9b8afb",
        bot: "#5c48c8",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M9.6 6 H20.4 A2.2 2.2 0 0 1 22.6 8.2 V15.8 A2.2 2.2 0 0 1 20.4 18 H9.6 A2.2 2.2 0 0 1 7.4 15.8 V8.2 A2.2 2.2 0 0 1 9.6 6 Z M7.6 12 H22.4",
    },
    // 0x100070 ICON_CLOSE — Slate Satin + Crisp `×`
    RexCapsuleSpec {
        cp: 0x100070,
        top: "#4a4e69",
        bot: "#2a2d40",
        light: false,
        mark: "stroke=2.2/round/round,#cdd6f4:M11 8 L19 16 M19 8 L11 16",
    },
    // 0x100071 ICON_HUB — Teal-Cyan Satin + Crisp White Menu Bars
    RexCapsuleSpec {
        cp: 0x100071,
        top: "#4fd4c7",
        bot: "#1b8e8c",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M9.4 8.2 H20.6 M9.4 12 H20.6 M9.4 15.8 H20.6",
    },
    // 0x100072 ICON_ZOOM — Deep Indigo-Slate Satin + Cyan Expand Arrows
    RexCapsuleSpec {
        cp: 0x100072,
        top: "#3e4a6b",
        bot: "#232a40",
        light: false,
        mark: "stroke=2/round/round,#94e2d5:M16.5 6.6 H21.4 V11.5 M21.4 6.6 L16.2 11.8 M13.5 17.4 H8.6 V12.5 M8.6 17.4 L13.8 12.2",
    },
];

/// Hidden / Tucked session Ghost Rex 5:4 capsule (`U+1000A8`).
const REX_GHOST_SPEC: RexCapsuleSpec = RexCapsuleSpec {
    cp: VG_GHOST_CP,
    top: "#514d73",
    bot: "#2e2b47",
    light: false,
    mark: "fill=nonzero,#cdd6f433:M9.6 17.6 V11.2 A5.4 5.4 0 1 1 20.4 11.2 V17.6 L18.6 16.1 L16.8 17.6 L15.0 16.1 L13.2 17.6 L11.4 16.1 Z|stroke=1.7/round/round,#cdd6f4:M9.6 17.6 V11.2 A5.4 5.4 0 1 1 20.4 11.2 V17.6 L18.6 16.1 L16.8 17.6 L15.0 16.1 L13.2 17.6 L11.4 16.1 Z|fill=nonzero,#ffffff:M12.05 11.2 A1.05 1.05 0 1 0 14.15 11.2 A1.05 1.05 0 1 0 12.05 11.2 Z M15.85 11.2 A1.05 1.05 0 1 0 17.95 11.2 A1.05 1.05 0 1 0 15.85 11.2 Z",
};

/// Hidden + Open/Attached daemon session Ghost Rex 5:4 capsule (`U+1000F8`).
const REX_GHOST_OPEN_SPEC: RexCapsuleSpec = RexCapsuleSpec {
    cp: VG_GHOST_OPEN_CP,
    top: "#35bd8e",
    bot: "#177d5c",
    light: false,
    mark: "fill=nonzero,#ffffff42:M9.6 17.6 V11.2 A5.4 5.4 0 1 1 20.4 11.2 V17.6 L18.6 16.1 L16.8 17.6 L15.0 16.1 L13.2 17.6 L11.4 16.1 Z|stroke=1.75/round/round,#ffffff:M9.6 17.6 V11.2 A5.4 5.4 0 1 1 20.4 11.2 V17.6 L18.6 16.1 L16.8 17.6 L15.0 16.1 L13.2 17.6 L11.4 16.1 Z|fill=nonzero,#ffffff:M12.05 11.2 A1.05 1.05 0 1 0 14.15 11.2 A1.05 1.05 0 1 0 12.05 11.2 Z M15.85 11.2 A1.05 1.05 0 1 0 17.95 11.2 A1.05 1.05 0 1 0 15.85 11.2 Z",
};

/// 41 unified Rex 5:4 (`30×24`) program capsules (`U+100073..=U+10009B`).
/// Every capsule shares the identical satin vertical gradient + soft neutral top bevel + subtle
/// neutral inner hairline rim, paired with a bold, high-contrast centered mark.
const REX_CAPSULE_SPECS: &[RexCapsuleSpec] = &[
    // 0x100073 ICON_PROG_AGY — Pearl White + 4-Color Official Mark
    RexCapsuleSpec {
        cp: 0x100073,
        top: "#ffffff",
        bot: "#e4e7f1",
        light: true,
        mark: "fill=nonzero,#3186ff,m 0.68 0 0 0.68 6.84 3.84:M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z|fill=nonzero,rad(5.2 7.8 0 5.2 7.8 8.2 / 0 #00b95c / 0.5 #00b95cbf / 1 #00b95c00),m 0.68 0 0 0.68 6.84 3.84:M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z|fill=nonzero,rad(11.2 1.8 0 11.2 1.8 7.2 / 0 #ffe432 / 0.45 #fbbc04e6 / 1 #fbbc0400),m 0.68 0 0 0.68 6.84 3.84:M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z|fill=nonzero,rad(17.2 5.6 0 17.2 5.6 7.4 / 0 #fc413d / 0.48 #fc413dd9 / 1 #fc413d00),m 0.68 0 0 0.68 6.84 3.84:M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z",
    },
    // 0x100074 ICON_PROG_CLAUDE — Rex Coral Terracotta + Crisp White Starburst
    RexCapsuleSpec {
        cp: 0x100074,
        top: "#eb7b54",
        bot: "#cd542e",
        light: false,
        mark: "stroke=1.75/round/round,#ffffff:M15 5.4 V18.6 M8.4 12 H21.6 M10.3 7.3 L19.7 16.7 M19.7 7.3 L10.3 16.7|stroke=1.25/round/round,#ffffff:M12.5 5.9 L17.5 18.1 M17.5 5.9 L12.5 18.1 M8.9 9.5 L21.1 14.5 M21.1 9.5 L8.9 14.5|fill=nonzero,#ffffff:M12.9 12 A2.1 2.1 0 1 0 17.1 12 A2.1 2.1 0 1 0 12.9 12 Z",
    },
    // 0x100075 ICON_PROG_CODEX — Pearl White + Crisp Ink Cloud Prompt
    RexCapsuleSpec {
        cp: 0x100075,
        top: "#fafbfe",
        bot: "#dfe3ee",
        light: true,
        mark: "fill=evenodd,#151722,m 0.70 0 0 0.70 6.6 3.6:M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z",
    },
    // 0x100076 ICON_PROG_OPENCODE — Deep Charcoal + Crisp 2-Tone Frame
    RexCapsuleSpec {
        cp: 0x100076,
        top: "#2c303c",
        bot: "#161821",
        light: false,
        mark: "fill=nonzero,#7f849c,m 0.048 0 0 0.048 9.24 4.8:M180 240H60V120H180V240Z|fill=evenodd,#f8fafc,m 0.048 0 0 0.048 9.24 4.8:M180 60H60V240H180V60ZM240 300H0V0H240V300Z",
    },
    // 0x100077 ICON_PROG_PI — Warm Off-White + Bold 3-Color π
    RexCapsuleSpec {
        cp: 0x100077,
        top: "#f6f3ee",
        bot: "#dfdbd2",
        light: true,
        mark: "fill=nonzero,#d99a1e,m 0.0272 0 0 0.0272 7.384 4.384:M560 560H420V280H560V560Z|fill=nonzero,#de6058,m 0.0272 0 0 0.0272 7.384 4.384:M420 0V280H280V140H0V0H420Z|fill=nonzero,#2d7ea6,m 0.0272 0 0 0.0272 7.384 4.384:M140 560H0V140H140V280H280V420H140V560Z",
    },
    // 0x100078 ICON_PROG_NVIM — Rex Azure Blue + Crisp White/Mint Faceted N
    RexCapsuleSpec {
        cp: 0x100078,
        top: "#38a5ff",
        bot: "#1876cf",
        light: false,
        mark: "fill=evenodd,#e0f2fe,m 0.095 0 0 0.095 8.92 4.64:M.426 33.703 33.383.426v154.722L.426 122.258Z|fill=evenodd,#bbf7d0,m 0.095 0 0 0.095 8.92 4.64:M127.773 34 94.406.426l.676 154.722L128 122.254Z|fill=evenodd,#ffffff,m 0.095 0 0 0.095 8.92 4.64:m33.379.637 85.691 130.75-23.98 23.976L9.355 24.903Z",
    },
    // 0x100079 ICON_PROG_VIM — Classic Forest Green + Crisp White Vim V
    RexCapsuleSpec {
        cp: 0x100079,
        top: "#2dc45c",
        bot: "#16863c",
        light: false,
        mark: "fill=nonzero,#ffffff:M8.2 6.6 H13.8 V8.8 H12.5 V13.8 L18.2 8.8 H16.6 V6.6 H22.6 V8.6 L13.4 17.8 H9.8 V8.8 H8.2 Z",
    },
    // 0x10007A ICON_PROG_FISH — Ocean Cyan-Blue + Crisp White Geometric ><>
    RexCapsuleSpec {
        cp: 0x10007A,
        top: "#22c7e8",
        bot: "#0277bd",
        light: false,
        mark: "fill=nonzero,#e0f2fe:M6.4 7 L11.8 12 L6.4 17 L5.3 15.6 L9 12 L5.3 8.4 Z|fill=nonzero,#ffffff:M11.1 12 L17.3 6.1 L24.8 12 L17.3 17.9 Z|fill=nonzero,#0369a1:M18.1 11.2 A1.4 1.4 0 1 0 20.9 11.2 A1.4 1.4 0 1 0 18.1 11.2 Z",
    },
    // 0x10007B ICON_PROG_BASH — Official GNU Bash Emerald Green + Crisp White $ & Mint _
    RexCapsuleSpec {
        cp: 0x10007B,
        top: "#39a84f",
        bot: "#1c7430",
        light: false,
        mark: "stroke=2.25/round/round,#ffffff:M11.6 6.0 V18.0 M14.5 8.7 C14.5 7.4 13.3 6.8 11.6 6.8 C9.9 6.8 8.7 7.5 8.7 8.7 C8.7 10.0 9.8 10.6 11.6 11.1 C13.6 11.6 14.6 12.4 14.6 13.8 C14.6 15.2 13.4 16.1 11.6 16.1 C9.8 16.1 8.6 15.3 8.6 13.9|fill=nonzero,#bbf7d0:M17.5 14.4 H20.9 A1.15 1.15 0 0 1 22.05 15.55 V15.75 A1.15 1.15 0 0 1 20.9 16.9 H17.5 A1.15 1.15 0 0 1 16.35 15.75 V15.55 A1.15 1.15 0 0 1 17.5 14.4 Z",
    },
    // 0x10007C ICON_PROG_ZSH — Flame Orange-Red + Crisp White % & Lemon _
    RexCapsuleSpec {
        cp: 0x10007C,
        top: "#fb7c2b",
        bot: "#dc2f2f",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M8.35 9.2 A1.85 1.85 0 1 0 12.05 9.2 A1.85 1.85 0 1 0 8.35 9.2 Z|stroke=1.8/round/round,#ffffff:M12.75 14.8 A1.85 1.85 0 1 0 16.45 14.8 A1.85 1.85 0 1 0 12.75 14.8 Z|stroke=1.9/round/round,#ffffff:M14.6 7.3 L10.2 16.7|fill=nonzero,#fef08a:M18.9 14.5 H21.3 A1.1 1.1 0 0 1 22.4 15.6 V15.8 A1.1 1.1 0 0 1 21.3 16.9 H18.9 A1.1 1.1 0 0 1 17.8 15.8 V15.6 A1.1 1.1 0 0 1 18.9 14.5 Z",
    },
    // 0x10007D ICON_PROG_NUSHELL — Vivid Leaf Green + Crisp White Nushell Chevron
    RexCapsuleSpec {
        cp: 0x10007D,
        top: "#65c41a",
        bot: "#3d8b06",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.54 0 0 0.54 6.36 3.36:M6.67 2.404A20 20 0 0 1 9.35 3.68l.639.363.678.393c2.004 1.13 3.91 2.28 5.903 3.419 2.004 1.237 4.097 2.387 6.189 3.624a81 81 0 0 0 2.485 1.366c.717.363 1.14.59 1.434 1.326.256 1.434.393 3.536-.452 4.764a7.9 7.9 0 0 1-2.671 1.532c-1.14.521-2.093 1.14-3.144 1.71-.53.314-1.041.609-1.62.913-1.621.923-3.242 1.906-4.853 2.859-1.051.638-2.19 1.237-3.242 1.905l-.599.354c-.51.295-1.051.59-1.523.884l-.432.265c-.393.216-.393.216-1.05.511-.934-.314-1.14-.953-1.622-1.807l-.245-.452-.6-1.14a8.8 8.8 0 0 1 2.85-2.102q.56-.295 1.05-.59l.59-.314c1.709-.952 3.428-2.003 5.147-3.045.688-.412 1.424-.815 2.092-1.237.6-.344 1.238-.698 1.808-1.051l.884-.501 1.228-.718.717-.412c.56-.295.56-.295.756-.786l-.491-.187a15 15 0 0 1-1.807-.913l-.688-.393-.727-.432-.776-.452-6.287-3.713C8.88 8.386 6.68 7.148 4.587 5.9q.521-1.326 1.238-2.476l.432-.717.324-.55z",
    },
    // 0x10007E ICON_PROG_GIT — Rex Emerald Green + Crisp White Branch Graph
    RexCapsuleSpec {
        cp: 0x10007E,
        top: "#46d16d",
        bot: "#259e48",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M11.6 6.6 V17.4 M11.6 10.2 C11.6 10.2 18.4 10.2 18.4 14|fill=nonzero,#ffffff:M9.55 6.4 A2.05 2.05 0 1 0 13.65 6.4 A2.05 2.05 0 1 0 9.55 6.4 Z|fill=nonzero,#ffffff:M9.55 17.6 A2.05 2.05 0 1 0 13.65 17.6 A2.05 2.05 0 1 0 9.55 17.6 Z|fill=nonzero,#ffffff:M16.35 14.2 A2.05 2.05 0 1 0 20.45 14.2 A2.05 2.05 0 1 0 16.35 14.2 Z",
    },
    // 0x10007F ICON_PROG_JJ — Vibrant Violet-Indigo + Crisp White/Lavender jj Monogram
    RexCapsuleSpec {
        cp: 0x10007F,
        top: "#7c6ef7",
        bot: "#4f3fd1",
        light: false,
        mark: "stroke=2.3/round/round,#ffffff:M13.75 7.95 V15.45 C13.75 17.25 12.55 18.45 10.65 18.45 C9.55 18.45 8.65 17.95 8.35 17.15|fill=nonzero,#ffffff:M12.5 5.65 A1.25 1.25 0 1 0 15 5.65 A1.25 1.25 0 1 0 12.5 5.65 Z|stroke=2.3/round/round,#e0e7ff:M21.55 7.95 V15.45 C21.55 17.25 20.35 18.45 18.45 18.45 C17.35 18.45 16.45 17.95 16.15 17.15|fill=nonzero,#e0e7ff:M20.3 5.65 A1.25 1.25 0 1 0 22.8 5.65 A1.25 1.25 0 1 0 20.3 5.65 Z",
    },
    // 0x100080 ICON_PROG_YAZI — Golden Amber + Crisp White Minimal Duck
    RexCapsuleSpec {
        cp: 0x100080,
        top: "#fbbf24",
        bot: "#ea660c",
        light: false,
        mark: "fill=nonzero,#ffffff:M9 13.9 C9 17 11.7 18.8 15.6 18.8 C19.2 18.8 22 16.6 22.6 13.5 C22.7 12.6 22 12.1 21.3 12.4 C19.4 13.1 17.6 12.7 16.6 11.4 C17.4 10.6 17.7 9.3 17.2 8 C16.6 6.4 15 5.4 13.2 5.6 C11.2 5.8 9.8 7.4 9.8 9.4 C9.8 10.5 10.2 11.3 10.8 11.9 C9.8 12.4 9 13 9 13.9 Z|fill=nonzero,#fef08a:M9.9 8.7 L6.9 9.5 L9.9 10.6 Z|fill=nonzero,#9a3412:M11.95 8.3 A1.05 1.05 0 1 0 14.05 8.3 A1.05 1.05 0 1 0 11.95 8.3 Z",
    },
    // 0x100081 ICON_PROG_TUICR — Cobalt Blue + Side-by-Side Diff (+ / -)
    RexCapsuleSpec {
        cp: 0x100081,
        top: "#3b82f6",
        bot: "#1d4ed8",
        light: false,
        mark: "stroke=1.6/round/round,#ffffff66:M15 6.4 V17.6|stroke=2.1/round/round,#bbf7d0:M8 12 H12.6 M10.3 9.7 V14.3|stroke=2.1/round/round,#fecaca:M17.4 12 H22",
    },
    // 0x100082 ICON_PROG_GDB — Crimson Red + Crisp White Debugger Beetle
    RexCapsuleSpec {
        cp: 0x100082,
        top: "#ef4444",
        bot: "#b91c1c",
        light: false,
        mark: "stroke=1.7/round/round,#ffffff:M10.8 10.6 H19.2 V14 C19.2 16.4 17.3 18.2 15 18.2 C12.7 18.2 10.8 16.4 10.8 14 Z|stroke=1.6/round/round,#ffffff:M12.4 10.4 V9.4 C12.4 8 13.6 6.8 15 6.8 C16.4 6.8 17.6 8 17.6 9.4 V10.4|stroke=1.6/round/round,#ffffff:M15 10.8 V18 M8.4 10 L10.8 11.4 M8 14 H10.8 M8.8 17.4 L11.2 16 M21.6 10 L19.2 11.4 M22 14 H19.2 M21.2 17.4 L18.8 16 M12.2 6.2 L13.4 7.4 M17.8 6.2 L16.6 7.4",
    },
    // 0x100083 ICON_PROG_TMUX — Deep Forest Slate + White Split Frame & Emerald Status Bar
    RexCapsuleSpec {
        cp: 0x100083,
        top: "#1f3d2e",
        bot: "#102219",
        light: false,
        mark: "stroke=1.7/round/round,#f8fafc:M9.6 6.4 H20.4 A1.4 1.4 0 0 1 21.8 7.8 V16.2 A1.4 1.4 0 0 1 20.4 17.6 H9.6 A1.4 1.4 0 0 1 8.2 16.2 V7.8 A1.4 1.4 0 0 1 9.6 6.4 Z|stroke=1.6/round/round,#f8fafc:M15 6.6 V15.4 M15 11 H21.6|fill=nonzero,#4ade80:M8.2 15.2 H21.8 V16.4 A1.2 1.2 0 0 1 20.6 17.6 H9.4 A1.2 1.2 0 0 1 8.2 16.4 Z",
    },
    // 0x100084 ICON_PROG_SSH — Deep Teal + Crisp White Key
    RexCapsuleSpec {
        cp: 0x100084,
        top: "#14b8a6",
        bot: "#0f766e",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M7.4 12 A3.2 3.2 0 1 0 13.8 12 A3.2 3.2 0 1 0 7.4 12 Z|stroke=2.1/round/round,#ffffff:M13.8 12 H22.4 M19.2 12 V15 M22 12 V14.4",
    },
    // 0x100085 ICON_PROG_PARU — Arch Azure + Crisp White Arch Emblem
    RexCapsuleSpec {
        cp: 0x100085,
        top: "#229ee0",
        bot: "#0e6da4",
        light: false,
        mark: "fill=evenodd,#ffffff,m 0.13 0 0 0.13 6.68 3.68:M61.113 4.886C55.82 17.788 52.629 26.23 46.738 38.749c3.613 3.805 8.047 8.242 15.246 13.25-7.742-3.168-13.02-6.347-16.969-9.648-7.539 15.644-19.351 37.933-43.324 80.77 18.844-10.817 33.45-17.485 47.059-20.032a33.989 33.989 0 0 1-.895-8.023l.024-.602c.296-12.004 6.578-21.238 14.015-20.61 7.438.626 13.223 10.872 12.922 22.876-.055 2.261-.312 4.433-.762 6.449 13.465 2.621 27.914 9.273 46.5 19.941-3.664-6.707-6.933-12.757-10.058-18.52-4.922-3.792-10.055-8.726-20.524-14.073 7.196 1.863 12.348 4.007 16.364 6.406C74.578 38.12 72.004 30.308 61.113 4.886Z",
    },
    // 0x100086 ICON_PROG_MPV — Royal Plum Purple + Crisp White Play Ring
    RexCapsuleSpec {
        cp: 0x100086,
        top: "#9333ea",
        bot: "#581c87",
        light: false,
        mark: "stroke=1.8/round/round,#ffffffcc:M8.6 12 A6.4 6.4 0 1 0 21.4 12 A6.4 6.4 0 1 0 8.6 12 Z|fill=nonzero,#ffffff:M13.2 8.7 L19 12 L13.2 15.3 Z",
    },
    // 0x100087 ICON_PROG_BTOP — Dark Obsidian Crimson + Tri-Color Speed Gauge
    RexCapsuleSpec {
        cp: 0x100087,
        top: "#3a2229",
        bot: "#201318",
        light: false,
        mark: "stroke=2.2/round/round,#4ade80:M7.8 16.6 A7.4 7.4 0 0 1 11.9 7.8|stroke=2.2/round/round,#fbbf24:M13.1 7.4 A7.4 7.4 0 0 1 16.9 7.4|stroke=2.2/round/round,#f87171:M18.1 7.8 A7.4 7.4 0 0 1 22.2 16.6|stroke=2/round/round,#ffffff:M15 15.8 L18.8 10.6|fill=nonzero,#f87171:M13.2 15.8 A1.8 1.8 0 1 0 16.8 15.8 A1.8 1.8 0 1 0 13.2 15.8 Z",
    },
    // 0x100088 ICON_PROG_MAN — Warm Burgundy + Crisp White Open Book
    RexCapsuleSpec {
        cp: 0x100088,
        top: "#dc4a3d",
        bot: "#99261e",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M15 8.2 C13.2 6.8 10.6 6.6 8.2 7.4 V16.8 C10.6 16 13.2 16.2 15 17.6 C16.8 16.2 19.4 16 21.8 16.8 V7.4 C19.4 6.6 16.8 6.8 15 8.2 Z|stroke=1.7/round/round,#ffffff:M15 8.2 V17.4",
    },
    // 0x100089 ICON_PROG_CARGO — Rust Terracotta + Crisp White Isometric Crate
    RexCapsuleSpec {
        cp: 0x100089,
        top: "#ea580c",
        bot: "#9a3412",
        light: false,
        mark: "stroke=2/round/round,#ffffff:M15 4.6 L21.6 8.2 V15.8 L15 19.4 L8.4 15.8 V8.2 Z|stroke=1.8/round/round,#fed7aa:M8.6 8.4 L15 12 L21.4 8.4 M15 12 V19.2",
    },
    // 0x10008A ICON_PROG_GH — GitHub Obsidian + Crisp White Octocat
    RexCapsuleSpec {
        cp: 0x10008A,
        top: "#2b313a",
        bot: "#14171c",
        light: false,
        mark: "fill=evenodd,#ffffff,m 0.032 0 0 0.032 6.8 3.8:M256 6.3C114.6 6.3 0 120.9 0 262.3c0 113.3 73.3 209 175 242.9 12.8 2.2 17.6-5.4 17.6-12.2 0-6.1-.3-26.2-.3-47.7-64.3 11.8-81-15.7-86.1-30.1-2.9-7.4-15.4-30.1-26.2-36.2-9-4.8-21.8-16.6-.3-17 20.2-.3 34.6 18.6 39.4 26.2 23 38.7 59.8 27.8 74.6 21.1 2.2-16.6 9-27.8 16.3-34.2-57-6.4-116.5-28.5-116.5-126.4 0-27.8 9.9-50.9 26.2-68.8-2.6-6.4-11.5-32.6 2.6-67.8 0 0 21.4-6.7 70.4 26.2 20.5-5.8 42.2-8.6 64-8.6s43.5 2.9 64 8.6c49-33.3 70.4-26.2 70.4-26.2 14.1 35.2 5.1 61.4 2.6 67.8 16.3 17.9 26.2 40.6 26.2 68.8 0 98.2-59.8 120-116.8 126.4 9.3 8 17.3 23.4 17.3 47.4 0 34.2-.3 61.8-.3 70.4 0 6.7 4.8 14.7 17.6 12.2C438.7 471.3 512 375.3 512 262.3c0-141.4-114.6-256-256-256",
    },
    // 0x10008B ICON_PROG_GO — Gopher Cyan + Crisp White Speed-Lines GO Mark
    RexCapsuleSpec {
        cp: 0x10008B,
        top: "#06b6d4",
        bot: "#0284c7",
        light: false,
        mark: "stroke=1.7/round/round,#cffafe:M6.4 9.5 H9.2 M5.6 12 H8.6 M6.6 14.5 H9.2|stroke=2.1/round/round,#ffffff:M15.4 9.4 C14.8 8.3 13.7 7.8 12.5 7.8 C10.6 7.8 9.3 9.5 9.3 12 C9.3 14.5 10.6 16.2 12.5 16.2 C14.3 16.2 15.6 14.9 15.6 12.8 H12.8|stroke=2.1/round/round,#ffffff:M17.8 12 A3.2 4.2 0 1 0 24.2 12 A3.2 4.2 0 1 0 17.8 12 Z",
    },
    // 0x10008C ICON_PROG_BUN — Warm Cream + Minimal Dark Bun Dumpling
    RexCapsuleSpec {
        cp: 0x10008C,
        top: "#fbf0df",
        bot: "#e7d5ba",
        light: true,
        mark: "fill=nonzero,#fffaf2:M7.4 12.4 A7.6 5.6 0 1 0 22.6 12.4 A7.6 5.6 0 1 0 7.4 12.4 Z|stroke=1.5/round/round,#2c241d:M7.4 12.4 A7.6 5.6 0 1 0 22.6 12.4 A7.6 5.6 0 1 0 7.4 12.4 Z|fill=nonzero,#2c241d:M11.1 11.8 A1.2 1.2 0 1 0 13.5 11.8 A1.2 1.2 0 1 0 11.1 11.8 Z|fill=nonzero,#2c241d:M16.5 11.8 A1.2 1.2 0 1 0 18.9 11.8 A1.2 1.2 0 1 0 16.5 11.8 Z|fill=nonzero,#f9a8d4:M9 13.2 A1.2 0.7 0 1 0 11.4 13.2 A1.2 0.7 0 1 0 9 13.2 Z|fill=nonzero,#f9a8d4:M18.6 13.2 A1.2 0.7 0 1 0 21 13.2 A1.2 0.7 0 1 0 18.6 13.2 Z|stroke=1.4/round/round,#b91c1c:M13.6 14 Q15 15.4 16.4 14",
    },
    // 0x10008D ICON_PROG_MISE — Magenta-Rose + Crisp White Flame Spark
    RexCapsuleSpec {
        cp: 0x10008D,
        top: "#ec4899",
        bot: "#9d174d",
        light: false,
        mark: "fill=nonzero,#ffffff:M15.3 5 C15.3 5 20.6 9.1 20.6 13.6 C20.6 16.8 18.1 19 15 19 C11.9 19 9.4 16.8 9.4 13.6 C9.4 11.3 10.9 9.5 12 8.4 C11.9 10.1 13.1 11 14 10.5 C14.7 8.9 14.9 6.6 15.3 5 Z|fill=nonzero,#fde68a:M15 12.4 C15 12.4 17.2 14 17.2 15.8 C17.2 17 16.2 17.8 15 17.8 C13.8 17.8 12.8 17 12.8 15.8 C12.8 14.6 14 13.3 15 12.4 Z",
    },
    // 0x10008E ICON_PROG_JUST — Indigo + Crisp White Recipe Colon & Chevron
    RexCapsuleSpec {
        cp: 0x10008E,
        top: "#6366f1",
        bot: "#4338ca",
        light: false,
        mark: "fill=nonzero,#ffffff:M9.2 8.8 A1.8 1.8 0 1 0 12.8 8.8 A1.8 1.8 0 1 0 9.2 8.8 Z|fill=nonzero,#ffffff:M9.2 15.2 A1.8 1.8 0 1 0 12.8 15.2 A1.8 1.8 0 1 0 9.2 15.2 Z|stroke=2.2/round/round,#e0e7ff:M16.2 8 L20.4 12 L16.2 16",
    },
    // 0x10008F ICON_PROG_FZF — Rose-Pink + Crisp White Magnifying Loupe
    RexCapsuleSpec {
        cp: 0x10008F,
        top: "#f43f5e",
        bot: "#be123c",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M9 10.6 A4.4 4.4 0 1 0 17.8 10.6 A4.4 4.4 0 1 0 9 10.6 Z|stroke=2.4/round/round,#ffffff:M16.8 14 L21 18.2",
    },
    // 0x100090 ICON_PROG_BAT — Slate-Indigo + Crisp White Origami Bat
    RexCapsuleSpec {
        cp: 0x100090,
        top: "#4f46e5",
        bot: "#312e81",
        light: false,
        mark: "fill=nonzero,#ffffff:M6.2 11.4 C8.2 8.2 11.2 8.2 13 10.2 L13.8 7.6 L15 9.4 L16.2 7.6 L17 10.2 C18.8 8.2 21.8 8.2 23.8 11.4 C21.2 12.2 19.4 13.8 18.6 16 C17 14.4 15.8 14.6 15 16.6 C14.2 14.6 13 14.4 11.4 16 C10.6 13.8 8.8 12.2 6.2 11.4 Z",
    },
    // 0x100091 ICON_PROG_DOCKER — Rex Deep Ocean Blue + Crisp White Whale
    RexCapsuleSpec {
        cp: 0x100091,
        top: "#2663eb",
        bot: "#183e9e",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.14 0 0 0.14 3.7 3.27:M110.4 55.1c.8-5.9-3.6-10.5-6.4-12.7-3.1 3.6-3.6 13.2 1.3 17.2-2.8 2.4-8.5 4.7-14.5 4.7H18.6c-.6 6.2.5 11.9 3 16.8l.8 1.5c.5.9 1.1 1.7 1.7 2.6 3 .2 5.7.3 8.2.2 4.9-.1 8.9-.7 12-1.7 6 6.8 15.4 10.8 27.2 10.8 25 0 46.2-11.1 55.5-35.9 6.7.7 13.1-1 16-6.7-4.5-2.7-10.5-1.8-13.9-.1z|fill=nonzero,#bfdbfe,m 0.14 0 0 0.14 3.7 3.27:M28.4 52.7h9.8v9.8h-9.8zm11.2 0h9.8v9.8h-9.8zm11.3 0h9.8v9.8h-9.8zm11.3 0h9.8v9.8h-9.8zm11.3 0h9.8v9.8h-9.8zM39.6 41.5h9.8v9.8h-9.8zm11.3 0h9.8v9.8h-9.8zm11.3 0h9.8v9.8h-9.8zm0-11.3h9.8v9.8h-9.8z",
    },
    // 0x100092 ICON_PROG_PYTHON — Cobalt Blue + Crisp White & Gold Snakes
    RexCapsuleSpec {
        cp: 0x100092,
        top: "#3374d6",
        bot: "#1e4b99",
        light: false,
        mark: "fill=nonzero,#ffffff:M14.8 4.4 C11.9 4.4 11.2 5.7 11.2 7.2 V9 H15.2 V9.8 H9.8 C8.4 9.8 7.4 10.9 7.4 12.8 C7.4 14.7 8.4 15.8 9.8 15.8 H11 V13.6 C11 12 12.1 10.9 13.8 10.9 H17.4 C18.6 10.9 19.4 10.1 19.4 8.9 V6.9 C19.4 5.5 18 4.4 14.8 4.4 Z|fill=nonzero,#1e4b99:M12.15 6.6 A0.95 0.95 0 1 0 14.05 6.6 A0.95 0.95 0 1 0 12.15 6.6 Z|fill=nonzero,#facc15:M15.2 19.6 C18.1 19.6 18.8 18.3 18.8 16.8 V15 H14.8 V14.2 H20.2 C21.6 14.2 22.6 13.1 22.6 11.2 C22.6 9.3 21.6 8.2 20.2 8.2 H19 V10.4 C19 12 17.9 13.1 16.2 13.1 H12.6 C11.4 13.1 10.6 13.9 10.6 15.1 V17.1 C10.6 18.5 12 19.6 15.2 19.6 Z|fill=nonzero,#1e4b99:M15.95 17.4 A0.95 0.95 0 1 0 17.85 17.4 A0.95 0.95 0 1 0 15.95 17.4 Z",
    },
    // 0x100093 ICON_PROG_NODE — Node Green + Rex Crisp White Hexagon
    RexCapsuleSpec {
        cp: 0x100093,
        top: "#4caf50",
        bot: "#257a29",
        light: false,
        mark: "fill=nonzero,#ffffff:M15 4.8 L21.2 8.4 V15.6 L15 19.2 L8.8 15.6 V8.4 Z|fill=nonzero,#257a29:M15 8.2 L18.3 10.1 V13.9 L15 15.8 L11.7 13.9 V10.1 Z",
    },
    // 0x100094 ICON_PROG_UV — Vibrant Orchid Magenta + Crisp White uv Block Mark
    RexCapsuleSpec {
        cp: 0x100094,
        top: "#d946ef",
        bot: "#9333ea",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.34 0 0 0.34 8.2 5.2:M0 0.17L0.08 20.17L0.15 36.17C0.16 38.38 1.96 40.16 4.17 40.15L31.19 40.04C33.39 40.03 35.17 38.2 35.17 36L37 36L37 40L40.17 40L40 0L21.6 0.08L21.68 26L18.4 26L18.4 0.09Z",
    },
    // 0x100095 ICON_PROG_ZIG — Rex Zig Gold-Orange + Crisp White Lightning Z
    RexCapsuleSpec {
        cp: 0x100095,
        top: "#f59e0b",
        bot: "#c26a04",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.54 0 0 0.54 6.36 3.36:M5.733 19.731v-7.467h2.8V8.531H2v14.933h3.547l3.36-3.733zm20.72-11.2-3.36 3.733h3.174v7.467h-2.8v3.733H30V8.531z|fill=nonzero,#ffffff,m 0.54 0 0 0.54 6.36 3.36:m26.875 6.707-6.362 1.824H9.467v3.733h7.38L5.115 25.293l6.382-1.829h11.036v-3.733h-7.385z",
    },
    // 0x100096 ICON_PROG_PNPM — Warm Amber + Crisp White & Cream Block Grid
    RexCapsuleSpec {
        cp: 0x100096,
        top: "#f59e0b",
        bot: "#b45309",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.48 0 0 0.48 7.32 4.32:M30 10.75h-8.749V2H30Zm-9.626 0h-8.75V2h8.75Zm-9.625 0H2V2h8.749ZM30 20.375h-8.749v-8.75H30Z|fill=nonzero,#fef3c7,m 0.48 0 0 0.48 7.32 4.32:M20.374 20.375h-8.75v-8.75h8.75Zm0 9.625h-8.75v-8.75h8.75ZM30 30h-8.749v-8.75H30Zm-19.251 0H2v-8.75h8.749Z",
    },
    // 0x100097 ICON_PROG_NPM — npm Crimson + Bold White n
    RexCapsuleSpec {
        cp: 0x100097,
        top: "#dc2626",
        bot: "#991b1b",
        light: false,
        mark: "fill=nonzero,#ffffff,m 0.58 0 0 0.58 5.72 2.72:M7.25 7.25h17.5v17.5h-3.5v-14H16v14H7.25 Z",
    },
    // 0x100098 ICON_PROG_YARN — Cerulean Blue + Crisp White Yarn Ball
    RexCapsuleSpec {
        cp: 0x100098,
        top: "#2c8ebb",
        bot: "#16658c",
        light: false,
        mark: "stroke=1.8/round/round,#ffffff:M7.9 12 A5.6 5.6 0 1 0 19.1 12 A5.6 5.6 0 1 0 7.9 12 Z|stroke=1.6/round/round,#bae6fd:M9.5 8.4 C12.3 9.8 15.5 9.8 18.1 8.8 M8.5 12.4 C11.5 11.2 14.9 12.6 18.7 13 M10.1 16.2 C12.9 14.6 15.5 14.8 17.7 15.8|stroke=1.8/round/round,#ffffff:M17.7 15.6 C19.5 17.2 20.9 16.8 22.1 15.8",
    },
    // 0x100099 ICON_PROG_CMAKE — Deep Slate Blue + Crisp 3-Color CMake Triangle
    RexCapsuleSpec {
        cp: 0x100099,
        top: "#254b82",
        bot: "#152b4f",
        light: false,
        mark: "fill=nonzero,#38bdf8,m 0.125 0 0 0.125 7 4:M62.8.4L.3 123.8l68.1-57.9z|fill=nonzero,#4ade80,m 0.125 0 0 0.125 7 4:M123.8 127.7l-84-33.9L0 127.7z|fill=nonzero,#f87171,m 0.125 0 0 0.125 7 4:M128 126.6L65.6 2.5l9.2 102.6z|fill=nonzero,#f1f5f9,m 0.125 0 0 0.125 7 4:M71.9 104l-3.1-34.9L42 92z",
    },
    // 0x10009A ICON_PROG_MAKE — Warm Bronze-Slate + Crisp White Build Gear
    RexCapsuleSpec {
        cp: 0x10009A,
        top: "#785a46",
        bot: "#4a3528",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M11.2 12 A3.8 3.8 0 1 0 18.8 12 A3.8 3.8 0 1 0 11.2 12 Z|stroke=2.2/round/round,#ffffff:M15 5.6 V7.6 M15 16.4 V18.4 M8.6 12 H10.6 M19.4 12 H21.4 M10.5 7.5 L11.9 8.9 M18.1 15.1 L19.5 16.5 M19.5 7.5 L18.1 8.9 M11.9 15.1 L10.5 16.5",
    },
    // 0x10009B ICON_PROG_NINJA — Gunmetal Steel + Crisp White Shuriken & Crimson Core
    RexCapsuleSpec {
        cp: 0x10009B,
        top: "#475569",
        bot: "#1e293b",
        light: false,
        mark: "fill=nonzero,#f8fafc:M15 5.2 L17 10 L21.8 12 L17 14 L15 18.8 L13 14 L8.2 12 L13 10 Z|fill=nonzero,#ef4444:M12.7 12 A2.3 2.3 0 1 0 17.3 12 A2.3 2.3 0 1 0 12.7 12 Z|fill=nonzero,#1e293b:M14 12 A1 1 0 1 0 16 12 A1 1 0 1 0 14 12 Z",
    },
];

/// 6 extended unified Rex 5:4 (`30×24`) program capsules (`U+1000E8..=U+1000ED`).
const REX_CAPSULE_EXT_SPECS: &[RexCapsuleSpec] = &[
    // 0x1000E8 ICON_PROG_CLANG — ISO C++ Sapphire + Crisp White C & Sky ++
    RexCapsuleSpec {
        cp: 0x1000E8,
        top: "#2f64c8",
        bot: "#183982",
        light: false,
        mark: "stroke=2.4/round/round,#ffffff:M13.9 8.5 A4.6 4.6 0 1 0 13.9 15.5|stroke=1.8/round/round,#93c5fd:M15.6 12 H19.2 M17.4 10.2 V13.8 M20.4 12 H24.0 M22.2 10.2 V13.8",
    },
    // 0x1000E9 ICON_PROG_LOGS — Deep Petrol Slate + Severity-Coded Live Log Lines
    RexCapsuleSpec {
        cp: 0x1000E9,
        top: "#1e3a4c",
        bot: "#0f202c",
        light: false,
        mark: "fill=nonzero,#4ade80:M7.25 7.6 A1.35 1.35 0 1 0 9.95 7.6 A1.35 1.35 0 1 0 7.25 7.6 Z|fill=nonzero,#fbbf24:M7.25 12 A1.35 1.35 0 1 0 9.95 12 A1.35 1.35 0 1 0 7.25 12 Z|fill=nonzero,#f87171:M7.25 16.4 A1.35 1.35 0 1 0 9.95 16.4 A1.35 1.35 0 1 0 7.25 16.4 Z|stroke=2.1/round/round,#f8fafc:M12.4 7.6 H22.0 M12.4 12 H19.2 M12.4 16.4 H21.0",
    },
    // 0x1000EA ICON_PROG_FFMPEG — Jade Emerald + Iconic White FFmpeg Zigzag
    RexCapsuleSpec {
        cp: 0x1000EA,
        top: "#059669",
        bot: "#065f46",
        light: false,
        mark: "stroke=2.0/round/round,#ffffff:M7.4 6.8 H12.4 L7.4 11.8 V17.2 L17.8 6.8 H22.6 L12.2 17.2 H17.6 L22.6 12.2 V17.2",
    },
    // 0x1000EB ICON_PROG_SYNC — Ice Pearl + Bidirectional Sapphire & Emerald Transfer Arrows
    RexCapsuleSpec {
        cp: 0x1000EB,
        top: "#f2f7ff",
        bot: "#d5e2f5",
        light: true,
        mark: "stroke=2.15/round/round,#2563eb:M7.8 9.0 H21.6 M18.0 5.9 L21.8 9.0 L18.0 12.1|stroke=2.15/round/round,#059669:M22.2 15.0 H8.4 M12.0 11.9 L8.2 15.0 L12.0 18.1",
    },
    // 0x1000EC ICON_PROG_JUPYTER — Warm Ivory Pearl + Iconic Jupyter Orange Orbits & Slate Moons
    RexCapsuleSpec {
        cp: 0x1000EC,
        top: "#fffaf5",
        bot: "#ebe1d6",
        light: true,
        mark: "fill=nonzero,#f37626:M7.8 10.3 C9.6 7.1 12.2 6.0 15 6.0 C17.8 6.0 20.4 7.1 22.2 10.3 C20.1 8.8 17.7 8.1 15 8.1 C12.3 8.1 9.9 8.8 7.8 10.3 Z|fill=nonzero,#f37626:M7.8 13.7 C9.9 15.2 12.3 15.9 15 15.9 C17.7 15.9 20.1 15.2 22.2 13.7 C20.4 16.9 17.8 18.0 15 18.0 C12.2 18.0 9.6 16.9 7.8 13.7 Z|fill=nonzero,#64748b:M18.15 5.7 A1.45 1.45 0 1 0 21.05 5.7 A1.45 1.45 0 1 0 18.15 5.7 Z|fill=nonzero,#64748b:M8.55 18.2 A1.65 1.65 0 1 0 11.85 18.2 A1.65 1.65 0 1 0 8.55 18.2 Z|fill=nonzero,#94a3b8:M8.75 6.0 A1.05 1.05 0 1 0 10.85 6.0 A1.05 1.05 0 1 0 8.75 6.0 Z",
    },
    // 0x1000ED ICON_PROG_DISK — Deep Navy Slate + Ice-Sky & Popped Amber Disk Usage Donut
    RexCapsuleSpec {
        cp: 0x1000ED,
        top: "#293852",
        bot: "#151e30",
        light: false,
        mark: "fill=nonzero,#bae6fd:M14.2 12.8 L20.9 12.8 A6.7 6.7 0 1 1 14.2 6.1 Z|fill=nonzero,#fbbf24:M15.8 11.2 L15.8 4.6 A6.6 6.6 0 0 1 22.4 11.2 Z|fill=nonzero,#1b263b:M11.75 12.8 A2.45 2.45 0 1 0 16.65 12.8 A2.45 2.45 0 1 0 11.75 12.8 Z",
    },
];

/// 9 additional unified Rex 5:4 (`30×24`) capsules (`U+1000EF..=U+1000F7`):
/// frosted silver-pearl generic terminal fallback (`ICON_PROG_TERM`), `sleep` (`ICON_PROG_SLEEP`),
/// and the 7 Session/Activity system capsules (`ICON_REX_SESSION_*`, `ICON_REX_ACTIVITY_*`).
const REX_CAPSULE_EXT2_SPECS: &[RexCapsuleSpec] = &[
    // 0x1000EF ICON_PROG_TERM — Frosted Silver-Pearl + Crisp Ink >_
    FALLBACK_TERM_CAPSULE,
    // 0x1000F0 ICON_PROG_SLEEP — Periwinkle Indigo + Bold White Z & Rising Lavender z
    RexCapsuleSpec {
        cp: 0x1000F0,
        top: "#5c6ee6",
        bot: "#313c9e",
        light: false,
        mark: "stroke=2.3/round/round,#ffffff:M8.2 9.4 H15.4 L8.2 17.4 H15.4|stroke=1.85/round/round,#c7d2fe:M17.3 6.2 H21.9 L17.3 10.9 H21.9",
    },
    // 0x1000F1 ICON_REX_SESSION_LOCAL — Teal-Cyan Satin + Crisp White Layered Workspace Panes
    RexCapsuleSpec {
        cp: 0x1000F1,
        top: "#4fd4c7",
        bot: "#1b8e8c",
        light: false,
        mark: "stroke=1.6/round/round,#ffffff85:M13.5 5.5 H20.5 A2.3 2.3 0 0 1 22.8 7.8 V12.6 A2.3 2.3 0 0 1 20.5 14.9 H13.5 A2.3 2.3 0 0 1 11.2 12.6 V7.8 A2.3 2.3 0 0 1 13.5 5.5 Z|fill=nonzero,#ffffff38:M9.5 8.8 H17.1 A2.3 2.3 0 0 1 19.4 11.1 V16.3 A2.3 2.3 0 0 1 17.1 18.6 H9.5 A2.3 2.3 0 0 1 7.2 16.3 V11.1 A2.3 2.3 0 0 1 9.5 8.8 Z|stroke=1.8/round/round,#ffffff:M9.5 8.8 H17.1 A2.3 2.3 0 0 1 19.4 11.1 V16.3 A2.3 2.3 0 0 1 17.1 18.6 H9.5 A2.3 2.3 0 0 1 7.2 16.3 V11.1 A2.3 2.3 0 0 1 9.5 8.8 Z|stroke=1.6/round/round,#ffffff:M7.8 12.1 H18.8",
    },
    // 0x1000F2 ICON_REX_SESSION_REMOTE — Mauve-Violet Satin + Crisp White Server-Node Glyph
    RexCapsuleSpec {
        cp: 0x1000F2,
        top: "#c08bf8",
        bot: "#7a45d6",
        light: false,
        mark: "fill=nonzero,#ffffff2e:M9.2 5.8 H20.8 A1.8 1.8 0 0 1 22.6 7.6 V9.2 A1.8 1.8 0 0 1 20.8 11.0 H9.2 A1.8 1.8 0 0 1 7.4 9.2 V7.6 A1.8 1.8 0 0 1 9.2 5.8 Z|stroke=1.7/round/round,#ffffff:M9.2 5.8 H20.8 A1.8 1.8 0 0 1 22.6 7.6 V9.2 A1.8 1.8 0 0 1 20.8 11.0 H9.2 A1.8 1.8 0 0 1 7.4 9.2 V7.6 A1.8 1.8 0 0 1 9.2 5.8 Z|stroke=1.7/round/round,#ffffff:M9.2 13.0 H20.8 A1.8 1.8 0 0 1 22.6 14.8 V16.4 A1.8 1.8 0 0 1 20.8 18.2 H9.2 A1.8 1.8 0 0 1 7.4 16.4 V14.8 A1.8 1.8 0 0 1 9.2 13.0 Z|fill=nonzero,#ffffff:M9.55 8.4 A1.05 1.05 0 1 0 11.65 8.4 A1.05 1.05 0 1 0 9.55 8.4 Z|fill=nonzero,#ffffff:M9.55 15.6 A1.05 1.05 0 1 0 11.65 15.6 A1.05 1.05 0 1 0 9.55 15.6 Z|stroke=1.5/round/round,#ffffff85:M14.2 8.4 H19.6 M14.2 15.6 H19.6",
    },
    // 0x1000F3 ICON_REX_ACTIVITY_QUIET — Graphite-Slate Satin + Calm Pulse Waveform
    RexCapsuleSpec {
        cp: 0x1000F3,
        top: "#3f445c",
        bot: "#25283a",
        light: false,
        mark: "stroke=1.9/round/round,#bac2de:M7.5 12 H10.7 L12.5 8 L15.3 16 L17.3 12 H22.5",
    },
    // 0x1000F4 ICON_REX_ACTIVITY_WORKING — Cobalt-Blue Satin + Crisp White Live Pulse Waveform
    RexCapsuleSpec {
        cp: 0x1000F4,
        top: "#64a0fb",
        bot: "#2b64d8",
        light: false,
        mark: "stroke=2.1/round/round,#ffffff:M6.8 12.2 H10.2 L12.3 7.4 L15.5 16.6 L17.7 12.2 H23.2",
    },
    // 0x1000F5 ICON_REX_ACTIVITY_BLOCKED — Amber-Gold Satin + High-Contrast Dark Warning Triangle
    RexCapsuleSpec {
        cp: 0x1000F5,
        top: "#f6c768",
        bot: "#d48a1c",
        light: false,
        mark: "stroke=1.95/round/round,#2b1e08:M15 6.2 L21.8 17.5 H8.2 Z|stroke=1.9/round/round,#2b1e08:M15 10.2 V13.3|fill=nonzero,#2b1e08:M14 15.3 A1 1 0 1 0 16 15.3 A1 1 0 1 0 14 15.3 Z",
    },
    // 0x1000F6 ICON_REX_ACTIVITY_ERROR — Ruby-Red Satin + Crisp White Alert Circle
    RexCapsuleSpec {
        cp: 0x1000F6,
        top: "#f47195",
        bot: "#c42c57",
        light: false,
        mark: "stroke=1.85/round/round,#ffffff:M8.7 12 A6.3 6.3 0 1 0 21.3 12 A6.3 6.3 0 1 0 8.7 12 Z|stroke=2.1/round/round,#ffffff:M15 8.7 V12.4|fill=nonzero,#ffffff:M13.85 15.1 A1.15 1.15 0 1 0 16.15 15.1 A1.15 1.15 0 1 0 13.85 15.1 Z",
    },
    // 0x1000F7 ICON_REX_ACTIVITY_DONE — Emerald-Green Satin + Crisp White Circled Check
    RexCapsuleSpec {
        cp: 0x1000F7,
        top: "#5bd98d",
        bot: "#22964e",
        light: false,
        mark: "stroke=1.5/round/round,#ffffff85:M8.7 12 A6.3 6.3 0 1 0 21.3 12 A6.3 6.3 0 1 0 8.7 12 Z|stroke=2.15/round/round,#ffffff:M11.6 12.3 L14 14.7 L18.7 9.7",
    },
];

fn fmt_vg_num(out: &mut String, value: f64) {
    let rounded = if value.abs() < 5e-5 { 0.0 } else { value };
    let mut tmp = format!("{rounded:.4}");
    if tmp.contains('.') {
        while tmp.ends_with('0') {
            tmp.pop();
        }
        if tmp.ends_with('.') {
            tmp.pop();
        }
    }
    if tmp == "-0" {
        out.push('0');
    } else {
        out.push_str(&tmp);
    }
}

pub(crate) fn blend_hex_toward(hex: &str, target: (u8, u8, u8), t: f64) -> Option<String> {
    let clean = hex.strip_prefix('#').unwrap_or(hex);
    let bytes = clean.as_bytes();
    if bytes.len() != 6 && bytes.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
    let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
    let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
    let inv = 1.0 - t;
    let nr = (f64::from(r) * inv + f64::from(target.0) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let ng = (f64::from(g) * inv + f64::from(target.1) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let nb = (f64::from(b) * inv + f64::from(target.2) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    if bytes.len() == 8 {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}{}", &clean[6..8]))
    } else {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}"))
    }
}

fn rewrite_dim_paint(out: &mut String, prefix: &str, dim_target: Option<((u8, u8, u8), f64)>) {
    let Some((target, t)) = dim_target.filter(|&(_, t)| t > 0.0) else {
        out.push_str(prefix);
        return;
    };
    let bytes = prefix.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let rem = &bytes[i + 1..];
            let hex_len = rem.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let take = if hex_len >= 8 {
                8
            } else if hex_len >= 6 {
                6
            } else {
                0
            };
            if take > 0
                && let Some(blended) = blend_hex_toward(&prefix[i + 1..i + 1 + take], target, t)
            {
                out.push_str(&blended);
                i += 1 + take;
                continue;
            }
        }
        let ch = prefix[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// Append a `RexCapsuleSpec`'s `mark` layers (authored in canonical `30×24` capsule space) scaled
/// by `scale` and translated by `(tx, ty)`, optionally dimming hex colors toward `dim_target`.
/// Returns the number of layers appended.
pub(crate) fn append_rex_mark_layers(
    out: &mut String,
    has_layer: &mut bool,
    mark: &str,
    scale: f64,
    tx: f64,
    ty: f64,
    dim_target: Option<((u8, u8, u8), f64)>,
) -> usize {
    let mut count = 0usize;
    for layer in mark.split('|') {
        let Some((hdr, path)) = layer.split_once(':') else {
            continue;
        };
        let (prefix, a, b, c, d, e, f) = if let Some((p, mat)) = hdr.rsplit_once(",m ") {
            let mut nums = mat.split_whitespace().filter_map(|s| s.parse::<f64>().ok());
            let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                nums.next(),
                nums.next(),
                nums.next(),
                nums.next(),
                nums.next(),
                nums.next(),
            ) else {
                continue;
            };
            (p, a, b, c, d, e, f)
        } else {
            (hdr, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
        };
        if *has_layer {
            out.push('|');
        }
        *has_layer = true;
        count += 1;
        rewrite_dim_paint(out, prefix, dim_target);
        out.push_str(",m ");
        fmt_vg_num(out, scale * a);
        out.push(' ');
        fmt_vg_num(out, scale * b);
        out.push(' ');
        fmt_vg_num(out, scale * c);
        out.push(' ');
        fmt_vg_num(out, scale * d);
        out.push(' ');
        fmt_vg_num(out, scale * e + tx);
        out.push(' ');
        fmt_vg_num(out, scale * f + ty);
        out.push(':');
        out.push_str(path);
    }
    count
}

fn vg_scale_translate_mat(scale: f64, tx: f64, ty: f64) -> String {
    let mut scale_s = String::new();
    let mut tx_s = String::new();
    let mut ty_s = String::new();
    fmt_vg_num(&mut scale_s, scale);
    fmt_vg_num(&mut tx_s, tx);
    fmt_vg_num(&mut ty_s, ty);
    format!("m {scale_s} 0 0 {scale_s} {tx_s} {ty_s}")
}

/// Append the 2 glossy Rex Signature Blue corner unseen dot fill layers (`#74c0ff → #2578e6` +
/// top white specular sheen) mapped from canonical `30×24` space. Pairs with a true alpha=0
/// `clip=N,evenodd` cutout around the underlying capsule so it works on any transparent or tinted bg.
pub(crate) fn append_rex_unseen_dot_fill_layers(
    out: &mut String,
    has_layer: &mut bool,
    scale: f64,
    tx: f64,
    ty: f64,
) {
    let mat = vg_scale_translate_mat(scale, tx, ty);
    if *has_layer {
        out.push('|');
    }
    *has_layer = true;
    let _ = write!(
        out,
        "fill=nonzero,lin(25.5 0.1 25.5 8.1 / 0 #74c0ff / 1 #2578e6),{mat}:{REX_DOT_FILL_PATH}|fill=nonzero,lin(25.5 0.1 25.5 4.1 / 0 #ffffff80 / 1 #ffffff00),{mat}:{REX_DOT_FILL_PATH}"
    );
}

const REX_STATIC_VB_H: u32 = 1450;

/// ViewBox width for static 2-cell Rex 5:4 program capsules at `cell_aspect` (`cell_w / cell_h`),
/// keeping `(vb_w / vb_h) / cell_aspect <= 1.97` so Kitty always allocates `desired_cells = 2`
/// while filling the full 2-cell width identically to Top Bar solo capsules.
pub(crate) fn rex_static_vb_w(cell_aspect: f64) -> u32 {
    let clamped = if cell_aspect.is_finite() {
        cell_aspect.clamp(0.34, 0.72)
    } else {
        0.50
    };
    ((f64::from(REX_STATIC_VB_H) * 2.0 * clamped * 0.985).floor() as u32).max(1)
}

struct RexStaticLayout {
    vb_w: u32,
    scale: f64,
    tx: f64,
    ty: f64,
    mat: String,
    body_rect: String,
    rim_rect: String,
}

impl RexStaticLayout {
    fn for_aspect(cell_aspect: f64) -> Self {
        let vb_w = rex_static_vb_w(cell_aspect);
        let vb_wf = f64::from(vb_w);
        let vb_hf = f64::from(REX_STATIC_VB_H);
        // Match Top Bar's solo 2-cell Rex capsule geometry (`AR = 1.25`, `H_FRAC = 0.90`, `FILL = 0.96`).
        let base_h = (vb_hf * 0.90).min((vb_wf * 0.96) / 1.25);
        let base_w = base_h * 1.25;
        let scale = base_h / 24.0;
        let tx = (vb_wf - base_w) * 0.5;
        let ty = (vb_hf - base_h) * 0.5;
        Self {
            vb_w,
            scale,
            tx,
            ty,
            mat: vg_scale_translate_mat(scale, tx, ty),
            body_rect: svg_rrect(1.2, 1.2, 27.6, 21.6, 6.0),
            rim_rect: svg_rrect(1.75, 1.75, 26.5, 20.5, 5.45),
        }
    }

    fn append_capsule(
        &self,
        out: &mut String,
        dest_cp: u32,
        spec: &RexCapsuleSpec,
        with_unseen_dot: bool,
    ) {
        let _ = write!(
            out,
            "\x1b_25a1;r;cp={dest_cp:x};fmt=vg;reply=0;vb=0,0,{},{REX_STATIC_VB_H};fit=contain;",
            self.vb_w,
        );
        let mut cap_buf = String::with_capacity(512);
        let (mut has_cap_layer, base_layers) = if spec.top.is_empty() {
            (false, 0usize)
        } else {
            let bevel = if spec.light { "#ffffff90" } else { "#ffffff36" };
            let rim = if spec.light { "#ffffffaa" } else { "#ffffff24" };
            let _ = write!(
                cap_buf,
                "fill=nonzero,lin(0 1.2 0 22.8 / 0 {} / 1 {}),{}:{}|fill=nonzero,lin(0 1.2 0 10.9 / 0 {bevel} / 1 #ffffff00),{}:{}|stroke=0.9/round/round,{rim},{}:{}",
                spec.top,
                spec.bot,
                self.mat,
                self.body_rect,
                self.mat,
                self.body_rect,
                self.mat,
                self.rim_rect,
            );
            (true, 3usize)
        };
        let mark_layers = append_rex_mark_layers(
            &mut cap_buf,
            &mut has_cap_layer,
            spec.mark,
            self.scale,
            self.tx,
            self.ty,
            None,
        );
        if with_unseen_dot {
            let dot_cut = svg_circle(
                self.tx + REX_DOT_CX * self.scale,
                self.ty + REX_DOT_CY * self.scale,
                REX_DOT_CUT_R * self.scale,
            );
            let _ = write!(
                out,
                "clip={},evenodd:M0 0 H{} V{REX_STATIC_VB_H} H0 Z {dot_cut}|{cap_buf}",
                base_layers + mark_layers,
                self.vb_w,
            );
            let mut has_layer = true;
            append_rex_unseen_dot_fill_layers(out, &mut has_layer, self.scale, self.tx, self.ty);
        } else {
            out.push_str(&cap_buf);
        }
        out.push_str("\x1b\\");
    }
}

fn append_static_rex_capsules(out: &mut String, specs: &[RexCapsuleSpec], cell_aspect: f64) {
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    for spec in specs {
        layout.append_capsule(out, spec.cp, spec, false);
    }
}

/// Append a 2-cell Hub Rex capsule registration wearing the Rex Signature Blue corner cutout dot.
pub(crate) fn append_badged_rex_capsule_apc(
    out: &mut String,
    dest_cp: u32,
    spec: &RexCapsuleSpec,
    cell_aspect: f64,
) {
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    layout.append_capsule(out, dest_cp, spec, true);
}

/// Append registration sequences for the 2 Session Attach/Detach Rex 5:4 capsules (`U+10005C..=U+10005D`).
pub(crate) fn append_vg_session_attach_registrations(out: &mut String, cell_aspect: f64) {
    append_static_rex_capsules(out, REX_SESSION_ATTACH_SPECS, cell_aspect);
}

/// Append Kitty Glyph Protocol (`25a1`, `fmt=vg`) registration sequences for the core 62 UI &
/// program icons (`U+10005E..=U+10009B`) to `out` in ascending codepoint order.
pub(crate) fn append_vg_icon_registrations(out: &mut String, cell_aspect: f64) {
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    for spec in REX_UI_HEAD_SPECS {
        layout.append_capsule(out, spec.cp, spec, false);
    }
    let _ = write!(
        out,
        "\x1b_25a1;r;cp={VG_CHECK_CP:x};fmt=vg;reply=0;vb={ICON_VB};fit=contain;{VG_CHECK_LAYERS}\x1b\\"
    );
    for spec in REX_UI_TAIL_SPECS {
        layout.append_capsule(out, spec.cp, spec, false);
    }
    for spec in REX_CAPSULE_SPECS {
        layout.append_capsule(out, spec.cp, spec, false);
    }
}

/// Append registration sequence for the Hidden Ghost Rex 5:4 capsule (`U+1000A8`).
pub(crate) fn append_vg_ghost_registration(out: &mut String, cell_aspect: f64) {
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    layout.append_capsule(out, REX_GHOST_SPEC.cp, &REX_GHOST_SPEC, false);
}

/// Append registration sequences for the 6 extended program capsules (`U+1000E8..=U+1000ED`).
pub(crate) fn append_vg_ext_icon_registrations(out: &mut String, cell_aspect: f64) {
    append_static_rex_capsules(out, REX_CAPSULE_EXT_SPECS, cell_aspect);
}

/// Append registration sequences for the extended program/system capsules (`U+1000EF..=U+1000F7`)
/// and the Hidden+Open Ghost capsule (`U+1000F8`).
pub(crate) fn append_vg_ext2_icon_registrations(out: &mut String, cell_aspect: f64) {
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    for spec in REX_CAPSULE_EXT2_SPECS {
        layout.append_capsule(out, spec.cp, spec, false);
    }
    layout.append_capsule(out, REX_GHOST_OPEN_SPEC.cp, &REX_GHOST_OPEN_SPEC, false);
}

/// Build registration sequences for all 80 static Rex 5:4 Session, UI, and program capsules at
/// `cell_aspect` (used to refresh capsule sizing when terminal font aspect changes on `SIGWINCH`).
pub(crate) fn vg_rex_capsule_registrations_for_aspect(cell_aspect: f64) -> String {
    let mut out = String::with_capacity(72 * 1024);
    let layout = RexStaticLayout::for_aspect(cell_aspect);
    for table in [
        REX_SESSION_ATTACH_SPECS,
        REX_UI_HEAD_SPECS,
        REX_UI_TAIL_SPECS,
        REX_CAPSULE_SPECS,
        REX_CAPSULE_EXT_SPECS,
        REX_CAPSULE_EXT2_SPECS,
    ] {
        for spec in table {
            layout.append_capsule(&mut out, spec.cp, spec, false);
        }
    }
    layout.append_capsule(&mut out, REX_GHOST_SPEC.cp, &REX_GHOST_SPEC, false);
    layout.append_capsule(&mut out, REX_GHOST_OPEN_SPEC.cp, &REX_GHOST_OPEN_SPEC, false);
    out
}

const CMD_WRAPPERS: &[&str] = &[
    "env",
    "sudo",
    "doas",
    "time",
    "nice",
    "nohup",
    "exec",
    "command",
    "oscrun",
    "hc",
    "herdr-core",
    "herdr-hc-wrap",
    "kitty-herdr",
];

const RUNTIME_WRAPPERS: &[&str] = &[
    "node", "nodejs", "bun", "bunx", "python", "python3", "uvx", "npx", "pnpx", "kitten",
];

pub(crate) const SHELL_WRAPPERS: &[&str] =
    &["sh", "bash", "zsh", "fish", "nu", "nushell", "dash", "ash"];

const ALL_SHELL_NAMES: &[&str] = &[
    "sh", "bash", "zsh", "fish", "nu", "nushell", "dash", "ash", "csh", "tcsh", "ksh", "elvish",
    "xonsh",
];

const PROG_MATCHES: &[(&[&str], (&str, Color))] = &[
    (&["agy", "antigravity"], (ICON_PROG_AGY, BLUE)),
    (&["claude"], (ICON_PROG_CLAUDE, PEACH)),
    (&["codex", "gpt"], (ICON_PROG_CODEX, MAUVE)),
    (&["opencode"], (ICON_PROG_OPENCODE, TEXT)),
    (&["pi", "omp"], (ICON_PROG_PI, PEACH)),
    (&["nvim", "neovim"], (ICON_PROG_NVIM, GREEN)),
    (&["vim", "vi"], (ICON_PROG_VIM, GREEN)),
    (&["fish"], (ICON_PROG_FISH, BLUE)),
    (&["bash", "sh", "dash", "ash"], (ICON_PROG_BASH, GREEN)),
    (&["zsh"], (ICON_PROG_ZSH, PEACH)),
    (&["nu", "nushell"], (ICON_PROG_NUSHELL, GREEN)),
    (&["git", "lazygit", "lg", "gitui"], (ICON_PROG_GIT, PEACH)),
    (&["jj", "jujutsu"], (ICON_PROG_JJ, BLUE)),
    (&["yazi", "y"], (ICON_PROG_YAZI, YELLOW)),
    (&["tuicr", "cr"], (ICON_PROG_TUICR, BLUE)),
    (&["gdb", "gd", "gdt", "lldb"], (ICON_PROG_GDB, RED)),
    (&["tmux"], (ICON_PROG_TMUX, GREEN)),
    (&["ssh", "kssh", "mosh", "mosh-client", "sftp", "scp"], (ICON_PROG_SSH, CYAN)),
    (&["paru", "pacman", "yay"], (ICON_PROG_PARU, BLUE)),
    (&["mpv"], (ICON_PROG_MPV, MAUVE)),
    (&["btop", "htop", "btm", "bottom", "top"], (ICON_PROG_BTOP, CYAN)),
    (&["man", "less", "more", "most", "ov"], (ICON_PROG_MAN, RED)),
    (&["cargo", "rustc", "rustup", "bacon"], (ICON_PROG_CARGO, PEACH)),
    (&["gh"], (ICON_PROG_GH, TEXT)),
    (&["go"], (ICON_PROG_GO, CYAN)),
    (&["bun", "bunx"], (ICON_PROG_BUN, YELLOW)),
    (&["mise"], (ICON_PROG_MISE, MAUVE)),
    (&["just"], (ICON_PROG_JUST, BLUE)),
    (&["fzf"], (ICON_PROG_FZF, BLUE)),
    (&["bat", "batcat"], (ICON_PROG_BAT, MAUVE)),
    (&["docker", "podman", "docker-compose", "lazydocker"], (ICON_PROG_DOCKER, BLUE)),
    (&["python", "python3", "ipython", "pytest"], (ICON_PROG_PYTHON, YELLOW)),
    (&["node", "nodejs"], (ICON_PROG_NODE, GREEN)),
    (&["uv", "uvx"], (ICON_PROG_UV, MAUVE)),
    (&["zig"], (ICON_PROG_ZIG, YELLOW)),
    (&["pnpm", "pnpx"], (ICON_PROG_PNPM, YELLOW)),
    (&["npm", "npx"], (ICON_PROG_NPM, RED)),
    (&["yarn", "yarnpkg"], (ICON_PROG_YARN, BLUE)),
    (&["cmake", "ctest", "cpack"], (ICON_PROG_CMAKE, BLUE)),
    (&["make", "gmake"], (ICON_PROG_MAKE, YELLOW)),
    (&["ninja"], (ICON_PROG_NINJA, RED)),
    (&["clang", "clang++", "gcc", "g++", "cc", "c++"], (ICON_PROG_CLANG, BLUE)),
    (&["journalctl", "tail", "lnav", "multitail", "stern"], (ICON_PROG_LOGS, CYAN)),
    (&["ffmpeg", "ffprobe", "ffplay", "yt-dlp", "youtube-dl"], (ICON_PROG_FFMPEG, GREEN)),
    (&["rsync", "rclone", "aria2c"], (ICON_PROG_SYNC, BLUE)),
    (&["jupyter", "jupyter-lab", "jupyter-notebook", "marimo"], (ICON_PROG_JUPYTER, PEACH)),
    (&["ncdu", "gdu", "dua", "dust", "dysk"], (ICON_PROG_DISK, YELLOW)),
    (&["sleep"], (ICON_PROG_SLEEP, BLUE)),
];

const SCRIPT_EXTS: &[&str] = &[".exe", ".js", ".mjs", ".cjs", ".ts", ".py", ".sh"];

fn trim_token_punct(tok: &str) -> &str {
    tok.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | ':' | ',' | ';'))
}

fn looks_like_exec_path(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("/bin/")
        || lower.contains("/sbin/")
        || SCRIPT_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn is_home_dir_path(trimmed: &str) -> bool {
    trimmed == "~" || (trimmed.starts_with("~/") && !looks_like_exec_path(trimmed))
}

pub fn is_title_dir_path(trimmed: &str) -> bool {
    is_home_dir_path(trimmed)
        || ((trimmed.starts_with('/') || trimmed.starts_with("./") || trimmed.starts_with("../"))
            && !looks_like_exec_path(trimmed))
}

fn normalize_token(tok: &str) -> String {
    let trimmed = trim_token_punct(tok);
    crate::protocol::path_basename(trimmed)
        .trim_start_matches('-')
        .to_ascii_lowercase()
}

fn strip_script_ext(name: &str) -> &str {
    for ext in SCRIPT_EXTS {
        if let Some(stem) = name.strip_suffix(ext)
            && !stem.is_empty()
        {
            return stem;
        }
    }
    name
}

fn match_prog_name(raw: &str) -> Option<(&'static str, Color)> {
    if raw.is_empty() {
        return None;
    }
    let candidates = [raw, strip_script_ext(raw)];
    for cand in candidates {
        for &(names, spec) in PROG_MATCHES {
            if names.contains(&cand) {
                return Some(spec);
            }
        }
    }
    // Safe versioned / suffixed binary matching (never loose 3-char substring matching).
    let name = strip_script_ext(raw);
    if is_versioned_prefix(name, "python") {
        return Some((ICON_PROG_PYTHON, YELLOW));
    }
    if is_versioned_prefix(name, "node") {
        return Some((ICON_PROG_NODE, GREEN));
    }
    if is_prefixed_variant(name, "claude") {
        return Some((ICON_PROG_CLAUDE, PEACH));
    }
    if is_prefixed_variant(name, "codex") {
        return Some((ICON_PROG_CODEX, MAUVE));
    }
    if is_prefixed_variant(name, "antigravity") {
        return Some((ICON_PROG_AGY, BLUE));
    }
    if is_prefixed_variant(name, "nvim") {
        return Some((ICON_PROG_NVIM, GREEN));
    }
    if is_prefixed_variant(name, "vim") {
        return Some((ICON_PROG_VIM, GREEN));
    }
    if is_prefixed_variant(name, "docker") {
        return Some((ICON_PROG_DOCKER, BLUE));
    }
    if is_prefixed_variant(name, "gdb") || is_prefixed_variant(name, "lldb") {
        return Some((ICON_PROG_GDB, RED));
    }
    if is_prefixed_variant(name, "btop") || is_prefixed_variant(name, "htop") {
        return Some((ICON_PROG_BTOP, CYAN));
    }
    if is_prefixed_variant(name, "clang")
        || is_prefixed_variant(name, "gcc")
        || is_prefixed_variant(name, "g++")
    {
        return Some((ICON_PROG_CLANG, BLUE));
    }
    if is_prefixed_variant(name, "jupyter") {
        return Some((ICON_PROG_JUPYTER, PEACH));
    }
    None
}

fn is_versioned_prefix(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
}

fn is_prefixed_variant(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| matches!(c, '-' | '.' | '+'))
}

fn has_ascii_alnum(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_alphanumeric())
}

fn advance_to_primary_token(tokens: &[&str]) -> (usize, bool) {
    let mut idx = 0usize;
    let mut saw_wrapper = false;
    while idx < tokens.len() {
        let tok = tokens[idx];
        if !has_ascii_alnum(tok) {
            idx += 1;
            continue;
        }
        if tok.contains('=') && !tok.starts_with('/') && !tok.starts_with('.') {
            idx += 1;
            continue;
        }
        if saw_wrapper && tok.starts_with('-') {
            idx += 1;
            continue;
        }
        let norm = normalize_token(tok);
        if CMD_WRAPPERS.contains(&norm.as_str()) {
            saw_wrapper = true;
            idx += 1;
            continue;
        }
        break;
    }
    (idx, saw_wrapper)
}

fn resolve_primary_command(app_or_title: &str, reject_title_paths: bool) -> Option<(String, bool)> {
    let tokens: Vec<&str> = app_or_title.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }

    let (idx, saw_wrapper) = advance_to_primary_token(&tokens);
    let first_tok = *tokens.get(idx)?;
    let trimmed = trim_token_punct(first_tok);
    if is_home_dir_path(trimmed) || (reject_title_paths && is_title_dir_path(trimmed)) {
        return None;
    }

    let first = normalize_token(first_tok);
    if first.is_empty() {
        return None;
    }

    // Unwrap `<shell> -c|-lc <command>` so shell one-liners resolve to the inner command.
    if SHELL_WRAPPERS.contains(&first.as_str())
        && let Some(&flag) = tokens.get(idx + 1)
        && matches!(flag, "-c" | "-lc")
        && idx + 2 < tokens.len()
    {
        let inner = tokens[idx + 2..].join(" ");
        let inner_clean = inner.trim_matches(|c: char| matches!(c, '"' | '\''));
        if let Some((resolved, _)) = resolve_primary_command(inner_clean, false) {
            return Some((resolved, true));
        }
    }

    // Unwrap runtime/subcommand wrappers (`kitten ssh`, `node /path/to/pi`, `python3 -m pytest`,
    // `bunx opencode`, `npx codex`) when the target argument matches a known program.
    if RUNTIME_WRAPPERS.contains(&first.as_str()) {
        let mut arg_idx = idx + 1;
        let mut after_sep = false;
        while let Some(&arg) = tokens.get(arg_idx) {
            if !after_sep && arg == "--" {
                after_sep = true;
                arg_idx += 1;
                continue;
            }
            if !after_sep && arg.starts_with('-') {
                arg_idx += 1;
                continue;
            }
            // Handle `bun x <pkg>` / `pnpm dlx <pkg>` style subcommands.
            if !after_sep && first == "bun" && matches!(arg, "x" | "run") {
                arg_idx += 1;
                continue;
            }
            let sub = normalize_token(arg);
            if match_prog_name(&sub).is_some() {
                return Some((sub, true));
            }
            break;
        }
        if first == "kitten" {
            return None;
        }
    }

    Some((first, saw_wrapper))
}

/// Match `app_or_cmd` against the embedded full-color program icons, unwrapping shell/env/runtime
/// wrappers (`sudo`, `env`, `oscrun`, `kitten ssh`, `node .../pi`, `sh -c ...`) and skipping
/// leading decorative status symbols (e.g. `"✳ Claude Code"`).
/// Returns `None` when no known program matches.
fn program_icon_match(app_or_cmd: &str) -> Option<(&'static str, Color)> {
    let (primary, _) = resolve_primary_command(app_or_cmd, false)?;
    match_prog_name(&primary)
}

/// Like [`program_icon_match`], but ignores directory-like path tokens (`~/go`, `/home/u/git`,
/// `./node`) so shell window titles displaying the current working directory never false-match.
pub fn program_icon_match_title(title: &str) -> Option<(&'static str, Color)> {
    let (primary, _) = resolve_primary_command(title, true)?;
    match_prog_name(&primary)
}

/// Whether `app_or_cmd` resolves to an interactive shell (rather than a shell `-c` one-liner or
/// another foreground program).
pub fn is_shell_program(app_or_cmd: &str) -> bool {
    resolve_primary_command(app_or_cmd, false)
        .is_some_and(|(primary, _)| ALL_SHELL_NAMES.contains(&primary.as_str()))
}

/// Whether `cmd` is a wrapped invocation of `app` (e.g. `oscrun cargo` for `cargo`, or
/// `node /usr/local/bin/claude --resume` for `claude`), used to avoid repeating redundant wrapper
/// argv next to clean OSC 7501 app names.
pub fn is_wrapper_cmd_for(cmd: &str, app: &str) -> bool {
    let Some((c, wrapped)) = resolve_primary_command(cmd, false) else {
        return false;
    };
    if !wrapped {
        return false;
    }
    let Some((a, _)) = resolve_primary_command(app, false) else {
        return false;
    };
    if c == a {
        return true;
    }
    matches!((match_prog_name(&c), match_prog_name(&a)), (Some((ic, _)), Some((ia, _))) if ic == ia)
}

/// Extract the leading command word from a live window title (e.g. `"btop"` from
/// `"btop ~/kitty-herdr"`), skipping decorative symbols and command wrappers.
pub fn first_command_token(title: &str) -> Option<&str> {
    let tokens: Vec<&str> = title.split_whitespace().collect();
    let (idx, _) = advance_to_primary_token(&tokens);
    let tok = trim_token_punct(tokens.get(idx)?);
    if tok.is_empty() || is_title_dir_path(tok) {
        return None;
    }
    Some(tok)
}

/// Resolve the embedded full-color program icon for `app_or_title`, falling back to `ICON_PROG_TERM`.
pub fn program_icon(app_or_title: &str) -> (&'static str, Color) {
    program_icon_match(app_or_title).unwrap_or((ICON_PROG_TERM, OV1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codepoint_table_is_contiguous_and_valid() {
        assert_eq!(REX_SESSION_ATTACH_SPECS.len(), 2);
        assert_eq!(REX_UI_HEAD_SPECS.len(), 10);
        assert_eq!(REX_UI_TAIL_SPECS.len(), 10);
        assert_eq!(REX_CAPSULE_SPECS.len(), 41);
        assert_eq!(REX_CAPSULE_EXT_SPECS.len(), 6);
        assert_eq!(REX_CAPSULE_EXT2_SPECS.len(), 9);
        assert!(
            VG_CHECK_LAYERS
                .bytes()
                .all(|b| (0x20..=0x7E).contains(&b) && b != b';')
        );
        assert!(!is_static_rex_capsule_cp(VG_CHECK_CP));
        assert!(is_vg_icon_cp(char::from_u32(VG_CHECK_CP).unwrap()));

        for (base, table, check_vg_icon) in [
            (VG_ATTACH_FIRST_CP, REX_SESSION_ATTACH_SPECS, false),
            (VG_ICON_FIRST_CP, REX_UI_HEAD_SPECS, true),
            (VG_CHECK_CP + 1, REX_UI_TAIL_SPECS, true),
        ] {
            for (i, spec) in table.iter().enumerate() {
                let expected = base + i as u32;
                assert_eq!(spec.cp, expected, "non-contiguous UI capsule cp at index {i}");
                if check_vg_icon {
                    assert!(is_vg_icon_cp(char::from_u32(spec.cp).unwrap()));
                }
                assert!(is_static_rex_capsule_cp(spec.cp));
                assert!(!is_rex_capsule_cp(spec.cp));
                assert!(!spec.mark.is_empty());
                assert!(
                    spec.mark
                        .bytes()
                        .all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                    "invalid mark char in U+{:X}",
                    spec.cp
                );
            }
        }
        for spec in [&REX_GHOST_SPEC, &REX_GHOST_OPEN_SPEC] {
            assert!(is_static_rex_capsule_cp(spec.cp));
            assert!(!is_rex_capsule_cp(spec.cp));
            assert!(!spec.mark.is_empty());
            assert!(
                spec.mark
                    .bytes()
                    .all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                "invalid mark char in U+{:X}",
                spec.cp
            );
        }
        assert!(is_vg_icon_cp(char::from_u32(VG_GHOST_OPEN_CP).unwrap()));

        let mut seen_slots = std::collections::HashSet::new();
        for (base, table, last) in [
            (VG_PROG_FIRST_CP, REX_CAPSULE_SPECS, VG_ICON_LAST_CP),
            (VG_PROG_EXT_FIRST_CP, REX_CAPSULE_EXT_SPECS, VG_PROG_EXT_LAST_CP),
            (VG_PROG_EXT2_FIRST_CP, REX_CAPSULE_EXT2_SPECS, VG_PROG_EXT2_LAST_CP),
        ] {
            for (i, spec) in table.iter().enumerate() {
                let expected = base + i as u32;
                assert_eq!(spec.cp, expected, "non-contiguous program capsule cp at index {i}");
                assert!(is_vg_icon_cp(char::from_u32(spec.cp).unwrap()));
                assert!(is_rex_capsule_cp(spec.cp));
                assert!(is_static_rex_capsule_cp(spec.cp));
                assert_eq!(rex_capsule_spec(spec.cp).cp, spec.cp);
                let slot = rex_capsule_slot_index(spec.cp);
                assert!(slot < 64 && seen_slots.insert(slot), "duplicate or out-of-range badged slot {slot} for U+{:X}", spec.cp);
                assert!(!spec.mark.is_empty());
                assert!(
                    spec.mark
                        .bytes()
                        .all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                    "invalid mark char in U+{:X}",
                    spec.cp
                );
            }
            assert_eq!(table.last().unwrap().cp, last);
        }
        assert_eq!(seen_slots.len(), 56);
        assert_eq!(session_rex_icon(false), ICON_REX_SESSION_LOCAL);
        assert_eq!(session_rex_icon(true), ICON_REX_SESSION_REMOTE);
        assert_eq!(activity_rex_icon(None), ICON_REX_ACTIVITY_QUIET);
        assert_eq!(activity_rex_icon(Some("working")), ICON_REX_ACTIVITY_WORKING);
        assert_eq!(activity_rex_icon(Some("blocked")), ICON_REX_ACTIVITY_BLOCKED);
        assert_eq!(activity_rex_icon(Some("error")), ICON_REX_ACTIVITY_ERROR);
        assert_eq!(activity_rex_icon(Some("done")), ICON_REX_ACTIVITY_DONE);
        assert_eq!(rex_capsule_spec(0x100069).cp, FALLBACK_TERM_CAPSULE.cp);
        assert_eq!(rex_capsule_spec(0x1000EF).cp, FALLBACK_TERM_CAPSULE.cp);

        let mut plus_reg = String::new();
        append_vg_icon_registrations(&mut plus_reg, 0.50);
        let plus_seq = plus_reg
            .split("\x1b\\")
            .find(|s| s.contains("cp=10006b;"))
            .expect("ICON_PLUS registration");
        assert!(
            plus_seq.contains("stroke=1.7/round/round,fg@0.62,")
                && plus_seq.contains("stroke=2.3/round/round,fg,")
                && !plus_seq.contains("fill=nonzero,lin("),
            "ICON_PLUS must register as a hollow dashed fg-tinted capsule without solid fill: {plus_seq}"
        );
    }

    #[test]
    fn program_icon_exact_aliases_wrappers_and_no_false_substrings() {
        // AI agents + decorative title symbols
        assert_eq!(program_icon("agy").0, ICON_PROG_AGY);
        assert_eq!(program_icon("antigravity").0, ICON_PROG_AGY);
        assert_eq!(program_icon("✳ Claude Code").0, ICON_PROG_CLAUDE);
        assert_eq!(program_icon("codex").0, ICON_PROG_CODEX);
        assert_eq!(program_icon("gpt").0, ICON_PROG_CODEX);
        assert_eq!(program_icon("opencode").0, ICON_PROG_OPENCODE);
        assert_eq!(program_icon("pi").0, ICON_PROG_PI);
        assert_eq!(program_icon("omp").0, ICON_PROG_PI);

        // Shells including login-shell hyphen & nushell
        assert_eq!(program_icon("-fish").0, ICON_PROG_FISH);
        assert_eq!(program_icon("/bin/bash").0, ICON_PROG_BASH);
        assert_eq!(program_icon("-zsh").0, ICON_PROG_ZSH);
        assert_eq!(program_icon("nu").0, ICON_PROG_NUSHELL);
        assert_eq!(program_icon("nushell").0, ICON_PROG_NUSHELL);

        // Approved alias groupings
        assert_eq!(program_icon("git").0, ICON_PROG_GIT);
        assert_eq!(program_icon("lazygit").0, ICON_PROG_GIT);
        assert_eq!(program_icon("gitui").0, ICON_PROG_GIT);
        assert_eq!(program_icon("pacman -Syu").0, ICON_PROG_PARU);
        assert_eq!(program_icon("paru").0, ICON_PROG_PARU);
        assert_eq!(program_icon("kssh prod").0, ICON_PROG_SSH);
        assert_eq!(program_icon("kitten ssh prod").0, ICON_PROG_SSH);
        assert_eq!(program_icon("mosh dev").0, ICON_PROG_SSH);
        assert_eq!(program_icon("scp a b").0, ICON_PROG_SSH);
        assert_eq!(program_icon("sftp host").0, ICON_PROG_SSH);
        assert_eq!(program_icon("podman ps").0, ICON_PROG_DOCKER);
        assert_eq!(program_icon("docker-compose up").0, ICON_PROG_DOCKER);
        assert_eq!(program_icon("python3.12 app.py").0, ICON_PROG_PYTHON);
        assert_eq!(program_icon("ipython").0, ICON_PROG_PYTHON);
        assert_eq!(program_icon("pytest -q").0, ICON_PROG_PYTHON);
        assert_eq!(program_icon("rustc --version").0, ICON_PROG_CARGO);
        assert_eq!(program_icon("rustup update").0, ICON_PROG_CARGO);
        assert_eq!(program_icon("btop").0, ICON_PROG_BTOP);
        assert_eq!(program_icon("htop").0, ICON_PROG_BTOP);
        assert_eq!(program_icon("btm").0, ICON_PROG_BTOP);
        assert_eq!(program_icon("top").0, ICON_PROG_BTOP);
        assert_eq!(program_icon("less README.md").0, ICON_PROG_MAN);
        assert_eq!(program_icon("more file").0, ICON_PROG_MAN);
        assert_eq!(program_icon("most file").0, ICON_PROG_MAN);
        assert_eq!(program_icon("ov log.txt").0, ICON_PROG_MAN);
        assert_eq!(program_icon("gmake -j8").0, ICON_PROG_MAKE);
        assert_eq!(program_icon("yazi: ~/code").0, ICON_PROG_YAZI);
        assert_eq!(program_icon("y").0, ICON_PROG_YAZI);
        assert_eq!(program_icon("cr").0, ICON_PROG_TUICR);
        assert_eq!(program_icon("gdt ./app").0, ICON_PROG_GDB);

        // Runtime & command wrapper unwrapping
        assert_eq!(program_icon("env RUST_LOG=1 sudo nvim src/main.rs").0, ICON_PROG_NVIM);
        assert_eq!(program_icon("oscrun claude --resume").0, ICON_PROG_CLAUDE);
        assert_eq!(program_icon("node /usr/local/bin/pi --help").0, ICON_PROG_PI);
        assert_eq!(program_icon("node -- /usr/local/bin/pi").0, ICON_PROG_PI);
        assert_eq!(program_icon("node /home/u/.local/share/pnpm/pnpm.cjs i").0, ICON_PROG_PNPM);
        assert_eq!(program_icon("node server.js").0, ICON_PROG_NODE);
        assert_eq!(program_icon("python3 -m pytest").0, ICON_PROG_PYTHON);
        assert_eq!(program_icon("bash -lc 'lazygit'").0, ICON_PROG_GIT);

        // Separate package managers & build tools
        assert_eq!(program_icon("pnpm dev").0, ICON_PROG_PNPM);
        assert_eq!(program_icon("npm test").0, ICON_PROG_NPM);
        assert_eq!(program_icon("yarn build").0, ICON_PROG_YARN);
        assert_eq!(program_icon("cmake -B build").0, ICON_PROG_CMAKE);
        assert_eq!(program_icon("make all").0, ICON_PROG_MAKE);
        assert_eq!(program_icon("ninja -C build").0, ICON_PROG_NINJA);
        assert_eq!(program_icon("uv sync").0, ICON_PROG_UV);
        assert_eq!(program_icon("zig build").0, ICON_PROG_ZIG);

        // Extended long-running tools & bonus aliases
        assert_eq!(program_icon("clang++ -O2 main.cc").0, ICON_PROG_CLANG);
        assert_eq!(program_icon("gcc-14 app.c").0, ICON_PROG_CLANG);
        assert_eq!(program_icon("journalctl -fu sshd").0, ICON_PROG_LOGS);
        assert_eq!(program_icon("tail -f app.log").0, ICON_PROG_LOGS);
        assert_eq!(program_icon("lnav /var/log/syslog").0, ICON_PROG_LOGS);
        assert_eq!(program_icon("ffmpeg -i a.mp4 out.mkv").0, ICON_PROG_FFMPEG);
        assert_eq!(program_icon("yt-dlp https://example.com").0, ICON_PROG_FFMPEG);
        assert_eq!(program_icon("rsync -av src/ dst/").0, ICON_PROG_SYNC);
        assert_eq!(program_icon("rclone sync a b").0, ICON_PROG_SYNC);
        assert_eq!(program_icon("jupyter-lab").0, ICON_PROG_JUPYTER);
        assert_eq!(program_icon("marimo edit nb.py").0, ICON_PROG_JUPYTER);
        assert_eq!(program_icon("ncdu /home").0, ICON_PROG_DISK);
        assert_eq!(program_icon("gdu").0, ICON_PROG_DISK);
        assert_eq!(program_icon("lldb ./app").0, ICON_PROG_GDB);
        assert_eq!(program_icon("lazydocker").0, ICON_PROG_DOCKER);
        assert_eq!(program_icon("bacon").0, ICON_PROG_CARGO);

        // Directory paths must never falsely match Go/Git/Node; real bin paths still match.
        assert_eq!(program_icon_match("~/go"), None);
        assert_eq!(program_icon_match("~/code/git"), None);
        assert_eq!(program_icon_match("~/.local/bin/btop").unwrap().0, ICON_PROG_BTOP);
        assert_eq!(program_icon_match_title("/home/user/go"), None);
        assert_eq!(program_icon_match_title("./git"), None);
        assert_eq!(program_icon_match_title("btop ~/go").unwrap().0, ICON_PROG_BTOP);
        assert_eq!(program_icon_match_title("/usr/bin/btop").unwrap().0, ICON_PROG_BTOP);

        // Shell detection & wrapper detection
        assert!(is_shell_program("fish"));
        assert!(is_shell_program("/bin/bash"));
        assert!(is_shell_program("-zsh"));
        assert!(is_shell_program("nu"));
        assert!(!is_shell_program("bash -lc 'lazygit'"));
        assert!(!is_shell_program("btop"));
        assert!(!is_shell_program("gitui"));
        assert!(!is_shell_program(""));
        assert!(is_wrapper_cmd_for("oscrun cargo", "cargo"));
        assert!(is_wrapper_cmd_for("node /usr/local/bin/claude --resume", "claude"));
        assert!(!is_wrapper_cmd_for("Fix auth", "claude"));
        assert!(!is_wrapper_cmd_for("claude refactor auth", "claude"));
        assert_eq!(first_command_token("btop ~/kitty-herdr"), Some("btop"));
        assert_eq!(first_command_token("~/go"), None);

        // Zero false substring collisions!
        assert_eq!(program_icon_match("human"), None);
        assert_eq!(program_icon_match("command"), None);
        assert_eq!(program_icon_match("digit"), None);
        assert_eq!(program_icon_match("mango"), None);
        assert_eq!(program_icon_match("remake"), None);
        assert_eq!(program_icon("sleep 30").0, ICON_PROG_SLEEP);
        assert_eq!(program_icon("oscrun sleep 5").0, ICON_PROG_SLEEP);
        assert_eq!(program_icon_match("sleeping"), None);
        assert_eq!(program_icon("unknown-tool").0, ICON_PROG_TERM);
    }
}
