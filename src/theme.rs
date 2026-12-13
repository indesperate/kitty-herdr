use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::borrow::Cow;
use std::path::Path;
use unicode_width::UnicodeWidthChar;

// Catppuccin Mocha Glass Minimal palette.
pub const BASE: Color = Color::Rgb(0x11, 0x11, 0x1b);
pub const BLACK: Color = Color::Rgb(0x00, 0x00, 0x00);
pub const TEXT: Color = Color::Rgb(0xcd, 0xd6, 0xf4);
pub const SUB1: Color = Color::Rgb(0xba, 0xc2, 0xde);
pub const SUB0: Color = Color::Rgb(0xa6, 0xad, 0xc8);
pub const OV1: Color = Color::Rgb(0x7f, 0x84, 0x9c);
pub const OV0: Color = Color::Rgb(0x6c, 0x70, 0x86);
pub const SURFACE2: Color = Color::Rgb(0x58, 0x5b, 0x70);
pub const SURFACE1: Color = Color::Rgb(0x45, 0x47, 0x5a);
pub const SURFACE0: Color = Color::Rgb(0x31, 0x32, 0x44);
pub const TILE_BG: Color = Color::Rgb(0x18, 0x18, 0x25);
pub const TILE_ACTIVE_BG: Color = Color::Rgb(0x22, 0x22, 0x34);
pub const BORDER: Color = Color::Rgb(0x58, 0x5b, 0x70);
pub const DIVIDER: Color = Color::Rgb(0x45, 0x47, 0x5a);
pub const RED: Color = Color::Rgb(0xf3, 0x8b, 0xa8);
pub const GREEN: Color = Color::Rgb(0xa6, 0xe3, 0xa1);
pub const YELLOW: Color = Color::Rgb(0xf9, 0xe2, 0xaf);
pub const BLUE: Color = Color::Rgb(0x89, 0xb4, 0xfa);
pub const CYAN: Color = Color::Rgb(0x94, 0xe2, 0xd5);
pub const PEACH: Color = Color::Rgb(0xfa, 0xb3, 0x87);
pub const MAUVE: Color = Color::Rgb(0xcb, 0xa6, 0xf7);

pub const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

// Every PUA Nerd Font icon (codepoint >= 0xE000) carries a trailing ASCII space so
// Kitty allocates 2 cells and never clips the right half of the glyph.
pub const ICON_SESSIONS: &str = "\u{f0e8} ";
pub const ICON_PROGRAMS: &str = "\u{f06a9} ";
pub const ICON_BELL: &str = "\u{f009e} ";
pub const ICON_LOCAL: &str = "\u{f0322} ";
pub const ICON_REMOTE: &str = "\u{f048b} ";
pub const ICON_OFFLINE: &str = "\u{f0319} ";
pub const ICON_TAB: &str = "\u{f04e9} ";
pub const ICON_FOLDER: &str = "\u{f0256} ";
pub const ICON_WARN: &str = "\u{f071} ";
pub const ICON_ERR: &str = "\u{ea87} ";
pub const ICON_CHECK: &str = "\u{f00c} ";
pub const ICON_TERM: &str = "\u{e795} ";
pub const ICON_CMD: &str = "\u{f120} ";
pub const ICON_PLUS: &str = "\u{f457} ";
pub const ICON_EDIT: &str = "\u{f044} ";
pub const ICON_TRASH: &str = "\u{f1f8} ";
pub const ICON_SPLIT_R: &str = "\u{eb56} ";
pub const ICON_SPLIT_D: &str = "\u{eb57} ";
pub const ICON_CLOSE: &str = "\u{f00d} ";
pub const ICON_HUB: &str = "\u{f0c9} ";
pub const ICON_ZOOM: &str = "\u{f004c} ";

// Kitty Glyph Protocol (25a1, fmt=vg) rounded card caps & pill endcaps in reserved PUA-B.
// ViewBox 0,0,100,400 with fit=stretch guarantees 1-cell width at every font aspect ratio
// and aligns card corners/bars to exact half-cell (y = 200..400 / 0..200) coordinates.
pub const VG_CAP_TL: char = '\u{100000}';
pub const VG_CAP_TR: char = '\u{100001}';
pub const VG_CAP_BL: char = '\u{100002}';
pub const VG_CAP_BR: char = '\u{100003}';
pub const VG_CAP_TOP: char = '\u{100004}';
pub const VG_CAP_BOT: char = '\u{100005}';
pub const VG_BTN_L: char = '\u{100006}';
pub const VG_BTN_R: char = '\u{100007}';

pub const GLYPH_PROTOCOL_CLEAR: &str = "\x1b_25a1;c;reply=0\x1b\\";

/// Build APC registration sequences for the 8 smooth SVG UI glyphs (`U+100000..=U+100007`):
/// 6 half-block card caps + 2 rounded-rect 1-row button/pill endcaps.
pub fn vg_ui_glyph_registrations() -> String {
    const DEFS: [(u32, &str); 8] = [
        (
            VG_CAP_TL as u32,
            "M0 400 L0 360 C0 271.6 36.7 200 82 200 L100 200 L100 400 Z",
        ),
        (
            VG_CAP_TR as u32,
            "M0 200 L18 200 C63.3 200 100 271.6 100 360 L100 400 L0 400 Z",
        ),
        (
            VG_CAP_BL as u32,
            "M0 0 L100 0 L100 200 L82 200 C36.7 200 0 128.4 0 40 Z",
        ),
        (
            VG_CAP_BR as u32,
            "M0 0 L100 0 L100 40 C100 128.4 63.3 200 18 200 L0 200 Z",
        ),
        (VG_CAP_TOP as u32, "M0 200 H100 V400 H0 Z"),
        (VG_CAP_BOT as u32, "M0 0 H100 V200 H0 Z"),
        (
            VG_BTN_L as u32,
            "M100 0 L76 0 C41.8 0 14 50.1 14 112 L14 288 C14 349.9 41.8 400 76 400 L100 400 Z",
        ),
        (
            VG_BTN_R as u32,
            "M0 0 L24 0 C58.2 0 86 50.1 86 112 L86 288 C86 349.9 58.2 400 24 400 L0 400 Z",
        ),
    ];
    let mut out = String::with_capacity(8 * 144);
    for (cp, path) in DEFS {
        use std::fmt::Write as _;
        let _ = write!(
            out,
            "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb=0,0,100,400;fit=stretch;fill=nonzero,fg:{path}\x1b\\"
        );
    }
    out
}

const CMD_WRAPPERS: &[&str] = &[
    "env", "sudo", "doas", "time", "nice", "nohup", "exec", "command",
];

const PROG_MATCHES: &[(&[&str], (&str, Color))] = &[
    (&["claude"], ("\u{ec82} ", PEACH)),
    (&["codex"], ("\u{ec81} ", TEXT)),
    (&["gemini"], ("\u{f0ae2} ", BLUE)),
    (&["pi", "omp"], ("π ", MAUVE)),
    (&["opencode"], ("\u{eac4} ", CYAN)),
    (&["nvim"], ("\u{e6ae} ", GREEN)),
    (&["vim", "vi"], ("\u{e62b} ", GREEN)),
    (&["fish"], ("\u{f023a} ", CYAN)),
    (&["bash", "sh"], ("\u{ebca} ", GREEN)),
    (&["zsh"], ("\u{f0b21} ", GREEN)),
    (&["git", "lazygit", "jj"], ("\u{e702} ", YELLOW)),
];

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
        if before.chars().next_back().is_some_and(is_pua) {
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
    // Never leave a trailing PUA codepoint without its space.
    while cut_byte > 0 {
        let prefix = &safe[..cut_byte];
        if let Some(last) = prefix.chars().next_back()
            && is_pua(last)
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
/// padding any remaining cells with `fill_bg` (and optional underline seam).
pub fn render_spans(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    spans: Vec<Span<'static>>,
    fill_bg: Option<Color>,
    fill_ul: Option<Color>,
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
                && is_pua(last)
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
        clipped.push(Span::styled(pad, mk_style(None, fill_bg, false, fill_ul)));
    }

    buf.set_line(x, y, &Line::from(clipped), max_w as u16);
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
    left_corner: &'static str,
    right_corner: &'static str,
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

    let mut rule = vec![span_fg(left_corner, border_col)];
    if has_left {
        rule.push(span_fg("─ ", border_col));
        rule.extend(left_spans);
        rule.push(Span::raw(" "));
    }
    let right_need = if has_right { 1 + rw + 2 } else { 0 };
    let used = spans_width(&rule).saturating_sub(1);
    let fill = inner.saturating_sub(used + right_need);
    if fill > 0 {
        rule.push(span_fg("─".repeat(fill), border_col));
    }
    if has_right {
        rule.push(Span::raw(" "));
        rule.extend(right_spans);
        rule.push(span_fg(" ─", border_col));
    }
    rule.push(span_fg(right_corner, border_col));
    rule
}

/// Draw the shared Catppuccin Glass Minimal rounded frame (`╭─ ... ─╮ / │ ... │ / ╰───╯`)
/// on Kitty's native `Color::Reset` translucent canvas (shared by Hub panes, modals, and Toast).
pub fn draw_glass_frame(
    buf: &mut Buffer,
    rect: Rect,
    border_col: Color,
    header_left: Vec<Span<'static>>,
    header_right: Vec<Span<'static>>,
    inner_bg: Option<Color>,
) {
    if rect.width < 3 || rect.height < 3 {
        return;
    }
    clear_rect(buf, rect);
    let inner = rect.width.saturating_sub(2) as usize;

    let top = build_frame_rule("╭", "╮", inner, border_col, header_left, header_right);
    render_spans(buf, rect.x, rect.y, rect.width, top, None, None);

    for y in rect.y + 1..rect.bottom().saturating_sub(1) {
        render_spans(
            buf,
            rect.x,
            y,
            1,
            vec![span_fg("│", border_col)],
            None,
            None,
        );
        if let Some(bg) = inner_bg {
            render_spans(
                buf,
                rect.x + 1,
                y,
                rect.width - 2,
                Vec::new(),
                Some(bg),
                None,
            );
        }
        render_spans(
            buf,
            rect.right() - 1,
            y,
            1,
            vec![span_fg("│", border_col)],
            None,
            None,
        );
    }

    let bot_y = rect.bottom() - 1;
    let bot = vec![span_fg(format!("╰{}╯", "─".repeat(inner)), border_col)];
    render_spans(buf, rect.x, bot_y, rect.width, bot, None, None);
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

/// Spinner glyph stepped every 3 frames (~100 ms/step at 30 FPS).
pub fn spinner_char(frame: usize) -> &'static str {
    SPINNER_FRAMES[(frame / 3) % SPINNER_FRAMES.len()]
}

pub fn spinner_glyph(frame: usize) -> String {
    format!("{} ", spinner_char(frame))
}

/// Whether a status state continuously animates (Bar 30 FPS / Hub 10 FPS).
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
        "blocked" => (ICON_WARN.to_owned(), col),
        "error" => (ICON_ERR.to_owned(), col),
        "done" => (ICON_CHECK.to_owned(), col),
        _ => ("· ".to_owned(), col),
    }
}

pub fn program_icon(app_or_title: &str) -> (&'static str, Color) {
    let mut prog = Cow::Borrowed("");
    for tok in app_or_title.split_whitespace() {
        let trimmed = Path::new(tok)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(tok)
            .trim_start_matches('-');
        let base: Cow<'_, str> = if trimmed.chars().any(char::is_uppercase) {
            Cow::Owned(trimmed.to_lowercase())
        } else {
            Cow::Borrowed(trimmed)
        };
        if !CMD_WRAPPERS.contains(&base.as_ref()) && !base.contains('=') {
            prog = base;
            break;
        }
    }
    if prog.is_empty() {
        return (ICON_TERM, OV1);
    }
    for (names, spec) in PROG_MATCHES {
        if names.contains(&prog.as_ref()) {
            return *spec;
        }
    }
    for (names, spec) in PROG_MATCHES {
        if names.iter().any(|n| n.len() > 2 && prog.contains(n)) {
            return *spec;
        }
    }
    (ICON_TERM, OV1)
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

/// Card/row background for Hub Sessions, Programs, and Pane tiles.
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
            0.16 + 0.09 * w
        } else {
            0.08 + 0.09 * w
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

pub fn box_gutter(
    digit: Option<usize>,
    is_sel: bool,
    is_hov: bool,
    col_focused: bool,
    bg: Color,
    seam: Option<Color>,
    accent: Option<Color>,
) -> Vec<Span<'static>> {
    if is_sel {
        let bar = match accent {
            Some(col) if col_focused => col,
            Some(col) => blend(col, 0.58),
            None if col_focused => CYAN,
            None => OV1,
        };
        return vec![span_full(" ▎ ", Some(bar), Some(bg), true, seam)];
    }
    let Some(d) = digit else {
        return vec![span_full("   ", None, Some(bg), false, seam)];
    };
    if is_hov {
        return vec![span_full(
            format!(" {d} "),
            Some(PEACH),
            Some(blend(PEACH, 0.28)),
            true,
            seam,
        )];
    }
    let fg = blend(PEACH, if col_focused { 0.62 } else { 0.34 });
    let box_bg = blend(PEACH, if col_focused { 0.11 } else { 0.05 });
    vec![span_full(
        format!(" {d} "),
        Some(fg),
        Some(box_bg),
        true,
        seam,
    )]
}

/// Extra separating space after a 2-cell Nerd Font PUA icon.
pub fn icon_gap(icon: &str) -> &'static str {
    if icon.chars().next().is_some_and(is_pua) {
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
        assert_eq!(display_width(ICON_PROGRAMS), 2);
        assert_eq!(ensure_pua_spacing("\u{f0e8}abc"), "\u{f0e8} abc");
        assert_eq!(ensure_pua_spacing("\u{e0b0}\u{e0b0}\u{e0c6}\u{e0c7}"), "\u{e0b0}\u{e0b0}\u{e0c6}\u{e0c7}");
        assert_eq!(char_width('\u{e0b0}'), 1);
        assert_eq!(char_width('🚀'), 2);
        assert_eq!(char_width('？'), 2);
        assert_eq!(ensure_pua_spacing("🚀？"), "🚀？");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("\u{f0e8} hello", 2), "…");
        assert_eq!(truncate("\u{f0e8} hello", 3), "\u{f0e8} …");
        assert_eq!(truncate("\u{f0e8} hello", 5), "\u{f0e8} he…");
        assert_eq!(chip_spans("●", "t6x", GREEN)[1].content.as_ref(), "● ");
        assert_eq!(chip_spans(ICON_FOLDER, "app", PEACH)[1].content.as_ref(), "\u{f0256} ");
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
        assert_eq!(surface_bg("working", 18, true, true, false), blend(CYAN, 0.24));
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
        for ch in [
            VG_CAP_TL, VG_CAP_TR, VG_CAP_BL, VG_CAP_BR, VG_CAP_TOP, VG_CAP_BOT, VG_BTN_L, VG_BTN_R,
        ] {
            assert!(is_glyph_protocol_cp(ch));
            assert!(!is_pua(ch));
            assert_eq!(char_width(ch), 1);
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

        let regs = vg_ui_glyph_registrations();
        for cp in 0x100000u32..=0x100007u32 {
            let needle = format!("\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb=0,0,100,400;fit=stretch;fill=nonzero,fg:");
            assert!(regs.contains(&needle), "missing registration for U+{cp:X}");
        }
    }
}
