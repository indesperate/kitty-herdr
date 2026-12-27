use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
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
pub const FRAME_BG: Color = BASE;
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

pub use crate::vg_atlas::*;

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

fn is_glyph_protocol_cp(c: char) -> bool {
    matches!(c as u32, 0x100000..=0x1003FF)
}

/// Whether `c` is a `fg`-tinted card or attached-tab top/bottom cap glyph whose `cell.fg`
/// encodes the surface fill color of its adjacent card/tab body row.
pub fn is_surface_cap_glyph(c: char) -> bool {
    matches!(
        c,
        VG_CAP_TL..=VG_CAP_BOT
            | VG_TAB_TL..=VG_TAB_TR_CYAN
            | VG_TAB_TL_GREEN..=VG_TAB_TR_GREEN
            | VG_ICAP_TL..=VG_OCAP_BOT
    )
}

/// Whether a Glyph Protocol codepoint is a 2-cell cap-height icon (`vb=0,0,100,145;fit=contain`,
/// carrying a trailing ASCII space just like Nerd Font PUA icons).
pub fn is_vg_wide_icon(c: char) -> bool {
    matches!(
        c as u32,
        VG_SPINNER_BASE..=0x100038 | 0x100048..=0x10004F | 0x10005C..=0x10005D | 0x1000A8..=0x1000AA
    ) || crate::icons::is_vg_icon_cp(c)
}

/// 2-cell cap-height vector icon + color for attached (`open`) vs. detached state.
fn attach_icon(is_open: bool) -> (&'static str, Color) {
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

/// Canonical machine icon + accent color (`local` = `CYAN`, `remote` = `MAUVE`, `offline` = `RED`).
pub fn host_visual(is_local: bool, offline: bool) -> (&'static str, Color) {
    let icon = if is_local {
        ICON_LOCAL
    } else if offline {
        ICON_OFFLINE
    } else {
        ICON_REMOTE
    };
    let color = if offline {
        RED
    } else if is_local {
        CYAN
    } else {
        MAUVE
    };
    (icon, color)
}

/// Path-safe title-to-program icon matcher (`None` for empty or directory-path titles).
pub fn title_program_icon(title: &str) -> Option<(&'static str, Color)> {
    let t = title.trim();
    (!t.is_empty() && !is_title_dir_path(t))
        .then(|| program_icon_match_title(t))
        .flatten()
}

/// Path-safe program icon resolver shared by Hub, Floats, and Toast:
/// prefers explicit `app`, then `title_program_icon`, falling back to `(ICON_TERM, OV1)`.
pub fn program_icon_for(app: &str, title: &str) -> (&'static str, Color) {
    let app_trimmed = app.trim();
    if !app_trimmed.is_empty() {
        return program_icon(app_trimmed);
    }
    title_program_icon(title).unwrap_or((ICON_TERM, OV1))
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

/// Left-truncate a path/string to at most `max_cols` display cells using whole Unicode graphemes,
/// prefixing `"…"` when clipped so the trailing path components stay visible.
pub fn truncate_left_path(path: &str, max_cols: usize) -> String {
    if max_cols == 0 || path.is_empty() {
        return String::new();
    }
    if display_width(path) <= max_cols {
        return path.to_owned();
    }
    if max_cols <= 1 {
        return "…".to_owned();
    }
    let budget = max_cols - 1;
    let mut kept = Vec::new();
    let mut used = 0usize;
    for g in path.graphemes(true).rev() {
        let w = display_width(g);
        if used + w > budget {
            break;
        }
        used += w;
        kept.push(g);
    }
    kept.reverse();
    let mut out = String::with_capacity(kept.iter().map(|g| g.len()).sum::<usize>() + 3);
    out.push('…');
    for g in kept {
        out.push_str(g);
    }
    out
}

/// Compact transport route pill label + accent color shared by Transfer and RemoteFile floats.
pub fn route_badge(route: &str) -> Option<(&'static str, Color)> {
    match route {
        "ssh" => Some(("SSH", CYAN)),
        "hc" => Some(("hc", MAUVE)),
        _ => None,
    }
}

/// Rounded glass pill spans for transport route (`SSH` in `CYAN`, `hc` in `MAUVE`) painted over `outer_bg`.
pub fn route_pill_spans_on(route: &str, outer_bg: Option<Color>) -> Option<Vec<Span<'static>>> {
    let (tag, col) = route_badge(route)?;
    Some(badge_pill_spans(tag, col, blend(col, 0.20), outer_bg, true))
}

/// Format a `"host:session"` or `"session"` label truncated to `max_cols` using Hub's canonical
/// remote-host accent (`MAUVE` host + `SURFACE2` `:` + `SUB0` session).
pub fn session_label_spans(
    session: &str,
    max_cols: usize,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
    let fit = truncate(session, max_cols);
    if fit.is_empty() {
        return Vec::new();
    }
    if let Some((host, short)) = fit.split_once(':')
        && !host.is_empty()
    {
        let mut out = vec![
            span_styled(host.to_owned(), Some(MAUVE), bg, false),
            span_styled(":", Some(SURFACE2), bg, false),
        ];
        if !short.is_empty() {
            out.push(span_styled(short.to_owned(), Some(SUB0), bg, false));
        }
        return out;
    }
    vec![span_styled(fit, Some(SUB0), bg, false)]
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

/// Clear a rectangular region to Kitty's native `Color::Reset` open-air background.
pub fn clear_rect(buf: &mut Buffer, rect: Rect) {
    let clipped = rect.intersection(buf.area);
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            buf[(x, y)].reset();
        }
    }
}

/// Fill a rectangular region with blank spaces on an explicit `bg` surface color, erasing
/// underlying glyphs inside a glass frame without punching a `Color::Reset` hole.
pub fn fill_rect(buf: &mut Buffer, rect: Rect, bg: Color) {
    let clipped = rect.intersection(buf.area);
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            let cell = &mut buf[(x, y)];
            cell.reset();
            cell.set_bg(bg);
        }
    }
}

fn build_frame_rule(
    left_corner: char,
    right_corner: char,
    inner: usize,
    border_col: Color,
    inner_fill: Color,
    left_spans: Vec<Span<'static>>,
    right_spans: Vec<Span<'static>>,
) -> Vec<Span<'static>> {
    let lw = spans_width(&left_spans);
    let rw = spans_width(&right_spans);
    let has_left = lw > 0 && inner >= lw + 3;
    let left_need = if has_left { 2 + lw + 1 } else { 0 };
    let has_right = rw > 0 && inner >= left_need + rw + 3;

    let with_fill_bg = |spans: Vec<Span<'static>>| {
        spans
            .into_iter()
            .map(|mut sp| {
                if sp.style.bg.is_none() {
                    sp.style = sp.style.bg(inner_fill);
                }
                sp
            })
            .collect::<Vec<_>>()
    };

    let mut rule = vec![span_fg(left_corner.to_string(), border_col)];
    if has_left {
        rule.push(span_fg(format!("{VG_FRAME_H}{VG_FRAME_HDR_L}"), border_col));
        rule.extend(with_fill_bg(left_spans));
        rule.push(span_fg(VG_FRAME_HDR_R.to_string(), border_col));
    }
    let right_need = if has_right { 1 + rw + 2 } else { 0 };
    let used = spans_width(&rule).saturating_sub(1);
    let fill = inner.saturating_sub(used + right_need);
    if fill > 0 {
        rule.push(span_fg(VG_FRAME_H.to_string().repeat(fill), border_col));
    }
    if has_right {
        rule.push(span_fg(VG_FRAME_HDR_L.to_string(), border_col));
        rule.extend(with_fill_bg(right_spans));
        rule.push(span_fg(format!("{VG_FRAME_HDR_R}{VG_FRAME_H}"), border_col));
    }
    rule.push(span_fg(right_corner.to_string(), border_col));
    rule
}

/// Compute the starting column of `header_right` inside a `draw_glass_frame*` top border,
/// matching `build_frame_rule` so hitboxes and rendered border rules share one source of truth.
pub fn frame_header_right_x(rect: Rect, left_w: usize, right_w: usize) -> Option<u16> {
    if rect.width < 3 || right_w == 0 {
        return None;
    }
    let inner = rect.width.saturating_sub(2) as usize;
    let has_left = left_w > 0 && inner >= left_w + 3;
    let left_need = if has_left { 2 + left_w + 1 } else { 0 };
    if inner < left_need + right_w + 3 {
        return None;
    }
    Some(rect.right().saturating_sub(3 + right_w as u16))
}

/// Draw the shared Catppuccin Glass Minimal precision rounded frame with `Color::Reset` outer
/// corners and `inner_bg.unwrap_or(FRAME_BG)` interior surface backdrop (shared by Hub panes,
/// floats, and modals).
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
    let fill_bg = inner_bg.unwrap_or(FRAME_BG);

    let top = build_frame_rule(
        VG_FRAME_TL,
        VG_FRAME_TR,
        inner,
        border_col,
        fill_bg,
        header_left,
        header_right,
    );
    render_spans(buf, rect.x, rect.y, rect.width, top, None);

    let vbar_l = VG_FRAME_V.to_string();
    let vbar_r = VG_FRAME_VR.to_string();
    for y in rect.y + 1..rect.bottom().saturating_sub(1) {
        render_spans(
            buf,
            rect.x,
            y,
            1,
            vec![span_fg(vbar_l.clone(), border_col)],
            None,
        );
        render_spans(
            buf,
            rect.x + 1,
            y,
            rect.width - 2,
            Vec::new(),
            Some(fill_bg),
        );
        render_spans(
            buf,
            rect.right() - 1,
            y,
            1,
            vec![span_fg(vbar_r.clone(), border_col)],
            None,
        );
    }

    let bot_y = rect.bottom() - 1;
    let mut bot = String::with_capacity((inner + 2) * 4);
    bot.push(VG_FRAME_BL);
    for _ in 0..inner {
        bot.push(VG_FRAME_BOT);
    }
    bot.push(VG_FRAME_BR);
    render_spans(
        buf,
        rect.x,
        bot_y,
        rect.width,
        vec![span_fg(bot, border_col)],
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

/// Sub-cell slim rounded capsule progress bar (`VG_SLIM_PROG_*`, `frac` in `0.0..=1.0`,
/// `1/8`-cell resolution) painted over `bg` (`None` for Kitty `Color::Reset` seamless padding).
pub fn slim_progress_bar_spans(
    frac: f64,
    width: usize,
    color: Color,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let clamped = frac.clamp(0.0, 1.0);
    if width == 1 {
        let e = (clamped * 8.0).round() as u32;
        let ch = char::from_u32(VG_SLIM_PROG_MID_BASE + e.min(8)).unwrap_or('━');
        return vec![span_styled(ch.to_string(), Some(color), bg, false)];
    }
    let total_eighths = (width * 8) as f64;
    let filled_eighths = (clamped * total_eighths).round() as usize;

    let mut s = String::with_capacity(width * 4);
    for col in 0..width {
        let e = filled_eighths.saturating_sub(col * 8).min(8) as u32;
        let base = if col == 0 {
            VG_SLIM_PROG_L_BASE
        } else if col + 1 == width {
            VG_SLIM_PROG_R_BASE
        } else {
            VG_SLIM_PROG_MID_BASE
        };
        s.push(char::from_u32(base + e).unwrap_or('━'));
    }
    vec![span_styled(s, Some(color), bg, false)]
}

/// Append the shared top-right Style A card close (`×`) slot (`" × "`, `OV1` idle / bold `RED` hovered).
pub fn push_card_close_glyph(right: &mut Vec<Span<'static>>, hovered: bool, card_bg: Color) {
    let fg = if hovered { RED } else { OV1 };
    right.push(span_styled(" × ", Some(fg), Some(card_bg), hovered));
}

pub type ToastCardRow = (Vec<Span<'static>>, Vec<Span<'static>>);

/// Draw a Style A rounded Glass-Rim Card (`VG_CAP_TOP` + `1..N` body rows with col-0 glowing
/// `VG_RAIL_*` / `VG_GUTTER_BAR` accent rail + clean `VG_CAP_BOT`),
/// returning the 3-cell clickable `×` `Rect` at the top-right of the first body row when `area.width >= 10`.
pub fn draw_glass_toast_card(
    buf: &mut Buffer,
    area: Rect,
    rail_col: Color,
    card_bg: Color,
    rows: Vec<ToastCardRow>,
) -> Option<Rect> {
    if area.width == 0 || area.height == 0 || rows.is_empty() {
        return None;
    }
    clear_rect(buf, area);
    let w = area.width as usize;
    let has_caps = area.height as usize >= rows.len() + 2 && w >= 4;
    let y0 = if has_caps {
        render_spans(
            buf,
            area.x,
            area.y,
            area.width,
            vec![card_cap_top(w, card_bg)],
            None,
        );
        area.y + 1
    } else {
        area.y
    };
    let max_body_rows =
        (area.bottom().saturating_sub(y0) as usize).saturating_sub(usize::from(has_caps));
    let total = rows.len().min(max_body_rows);
    for (idx, (left, right)) in rows.into_iter().take(total).enumerate() {
        let y = y0 + idx as u16;
        let rail = rail_char(idx, total);
        let mut line = Vec::with_capacity(left.len() + 2);
        line.push(span_styled(
            rail.to_string(),
            Some(rail_col),
            Some(card_bg),
            true,
        ));
        line.push(span_styled(" ", None, Some(card_bg), false));
        line.extend(left);
        let right_w = spans_width(&right).min(w.saturating_sub(2));
        let left_max = area.width.saturating_sub(right_w as u16);
        render_spans(buf, area.x, y, left_max, line, Some(card_bg));
        if right_w > 0 {
            let rx = area.right() - right_w as u16;
            render_spans(buf, rx, y, right_w as u16, right, Some(card_bg));
        }
    }
    if has_caps {
        let bot_y = y0 + total as u16;
        if bot_y < area.bottom() {
            render_spans(
                buf,
                area.x,
                bot_y,
                area.width,
                vec![card_cap_bot(w, card_bg)],
                None,
            );
        }
    }
    (total > 0 && area.width >= 10).then(|| Rect::new(area.right() - 3, y0, 3, 1))
}

/// Paint the top (`mid_y - 1`) and bottom (`mid_y + 1`) half-block rounded glass-rim caps
/// for a 3-row card or input field of `width` cells starting at `x`.
pub fn draw_card_caps(buf: &mut Buffer, x: u16, mid_y: u16, width: u16, bg: Color) {
    if width == 0 {
        return;
    }
    let w = width as usize;
    if mid_y > 0 {
        render_spans(buf, x, mid_y - 1, width, vec![card_cap_top(w, bg)], None);
    }
    render_spans(buf, x, mid_y + 1, width, vec![card_cap_bot(w, bg)], None);
}

/// Left outer rounded-rect endcap painted over an explicit `outer_bg` (or `None` for `Color::Reset`).
pub fn pill_left_on(bg: Color, outer_bg: Option<Color>) -> Span<'static> {
    span_styled(VG_BTN_L.to_string(), Some(bg), outer_bg, false)
}

/// Left outer rounded-rect endcap for a 1-row button, chip, pill, or tab on `Color::Reset`.
pub fn pill_left(bg: Color) -> Span<'static> {
    pill_left_on(bg, None)
}

/// Left outer rounded-rect endcap with flush glowing `CYAN` selection rail painted over `outer_bg`.
pub fn pill_left_rail_on(bg: Color, outer_bg: Option<Color>) -> Span<'static> {
    span_styled(VG_BTN_L_RAIL.to_string(), Some(bg), outer_bg, false)
}

/// Left outer rounded-rect endcap with flush glowing `CYAN` selection rail (matches Hub's `VG_GUTTER_BAR`).
pub fn pill_left_rail(bg: Color) -> Span<'static> {
    pill_left_rail_on(bg, None)
}

/// Left outer rounded-rect endcap with calm `GREEN` accent (expanded to `VG_TAB_*_GREEN` top bar in 2-row mode).
pub fn pill_left_done(bg: Color) -> Span<'static> {
    span_fg(VG_BTN_L_DONE.to_string(), bg)
}

/// Right outer rounded-rect endcap painted over an explicit `outer_bg` (or `None` for `Color::Reset`).
pub fn pill_right_on(bg: Color, outer_bg: Option<Color>) -> Span<'static> {
    span_styled(VG_BTN_R.to_string(), Some(bg), outer_bg, false)
}

/// Right outer rounded-rect endcap for a 1-row button, chip, pill, or tab on `Color::Reset`.
pub fn pill_right(bg: Color) -> Span<'static> {
    pill_right_on(bg, None)
}

/// Single-tone rounded glass badge pill (`[pill_left_on, label, pill_right_on]`) shared across
/// Hub (`current` badge), Bar (`+` new-tab button), Toast (`+N` count), Transfer, and RemoteFile (`SSH`/`hc`).
pub fn badge_pill_spans(
    label: impl Into<String>,
    fg: Color,
    pill_bg: Color,
    outer_bg: Option<Color>,
    bold: bool,
) -> Vec<Span<'static>> {
    vec![
        pill_left_on(pill_bg, outer_bg),
        span_styled(label, Some(fg), Some(pill_bg), bold),
        pill_right_on(pill_bg, outer_bg),
    ]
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
fn pulse_wave(frame: usize, period: usize) -> f64 {
    let p = period.max(2) as f64;
    let phase = (frame % period.max(2)) as f64 / p;
    0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()
}

/// 16-frame running indicator glyph (3-dot pulsing wave default, or orbital comet via
/// `KITTY_HERDR_SPINNER=orbital`) stepped every 2 frames (~66 ms/step at 30 FPS).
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
fn split_map_char(kind: &str) -> Option<char> {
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

/// Whether `state` is an active OSC 7501 program status (`working`, `blocked`, `error`, or `done`).
pub fn is_program_status(state: &str) -> bool {
    state == "done" || is_pulsing_state(state)
}

/// Whether `state` continuously animates at 30 FPS (`working`, `blocked`, or `error`).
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

/// Unified single-slot status glyph: replaces the `working` running wave with the
/// radial progress donut when a percentage is reported, avoiding duplicate icons.
pub fn state_glyph_with_progress(
    state: &str,
    progress: Option<i64>,
    frame: usize,
) -> (String, Color) {
    if state == "working"
        && let Some(pct) = progress
    {
        return (donut_glyph(pct), pulse_color(state, frame));
    }
    state_glyph(state, frame)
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

/// Card/row background for Hub Sessions, Activity, and Pane tiles (`TILE_BG` resting surface).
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

/// Exclusive flush col-0 cursor rail color and bold flag for Hub cards & tiles (Sessions, Activity, Panes).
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

    pub fn spans(self, frame: usize, bg: Option<Color>) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        for (state, count) in self.nonzero() {
            if !spans.is_empty() {
                spans.push(span_styled("  ", None, bg, false));
            }
            spans.extend(state_spans(
                state,
                frame,
                &count.to_string(),
                state_color(state),
                bg,
                true,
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

pub fn button_spans_on(
    btn: ActionBtn,
    hovered: bool,
    compact: bool,
    outer_bg: Option<Color>,
) -> Vec<Span<'static>> {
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
            pill_left_on(k_bg, outer_bg),
            span_styled(format!("{} ", btn.key), Some(k_fg), Some(k_bg), true),
            span_styled(format!(" {}", btn.label), Some(TEXT), Some(b_bg), bold),
            pill_right_on(b_bg, outer_bg),
        ];
    }
    vec![
        pill_left_on(k_bg, outer_bg),
        span_styled(format!("{} ", btn.key), Some(k_fg), Some(k_bg), true),
        span_styled(format!(" {}", btn.icon), Some(ic_fg), Some(b_bg), false),
        span_styled(
            format!("{}{}", icon_gap(btn.icon), btn.label),
            Some(TEXT),
            Some(b_bg),
            bold,
        ),
        pill_right_on(b_bg, outer_bg),
    ]
}

pub fn button_spans(btn: ActionBtn, hovered: bool, compact: bool) -> Vec<Span<'static>> {
    button_spans_on(btn, hovered, compact, None)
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

/// 4-tier Starship-style CWD shortening (2-char shortened parent segments).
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
    let parents_2_all: Vec<String> = all_raw_parents
        .iter()
        .map(|p| fish_shorten_segment(p, 2))
        .collect();
    if raw_tail.len() > 1 {
        result = join(&parents_2_all, &[leaf], false);
        if result.chars().count() <= max_len {
            return result;
        }
    }

    // 3. Drop leftmost 2-char parents with `…/` while it shortens the path.
    let mut trimmed_parents = parents_2_all;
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

    // 4. Truncate the leaf itself to fit within max_len.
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
        assert_eq!(
            short_cwd("/home/alice/work/foo/bar", 11, true),
            "~/wo/fo/bar"
        );
        assert_eq!(
            short_cwd("/home/alice/work/foo/bar", 10, true),
            "~/…/fo/bar"
        );
        assert_eq!(short_cwd("/home/alice/work/foo/bar", 9, true), "~/…/bar");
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

        // Verify all 175 registrations (U+100000..=U+1000AE) conform to fmt=vg framing.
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
        // 16-frame running indicator cycles across VG_SPINNER_BASE..+16 every 2 frames.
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

        // state_glyph routes working -> 3-dot wave (or orbital), blocked/error -> sonar, done -> static check.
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

        // state_glyph_with_progress replaces working's running wave with radial donut when % is present,
        // without overriding blocked/error sonar beacons or static done check.
        assert_eq!(
            state_glyph_with_progress("working", None, 0).0,
            spinner_glyph(0)
        );
        assert_eq!(
            state_glyph_with_progress("working", Some(50), 0).0,
            donut_glyph(50)
        );
        assert_eq!(
            state_glyph_with_progress("blocked", Some(50), 10).0,
            sonar_glyph("blocked", 10)
        );
        assert_eq!(
            state_glyph_with_progress("error", Some(50), 10).0,
            sonar_glyph("error", 10)
        );
        assert_eq!(
            state_glyph_with_progress("done", Some(100), 10).0,
            ICON_CHECK
        );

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

        // Slim inset capsule progress bar (Option B toast footer): empty, half, full, transparent bg.
        let sp0 = slim_progress_bar_spans(0.0, 6, GREEN, None);
        let ss0: Vec<char> = sp0[0].content.chars().collect();
        assert_eq!(ss0.len(), 6);
        assert_eq!(ss0[0], VG_SLIM_PROG_L_EMPTY);
        assert_eq!(ss0[5], VG_SLIM_PROG_R_EMPTY);
        assert!(ss0[1..5].iter().all(|&c| c as u32 == VG_SLIM_PROG_MID_BASE));
        assert_eq!(sp0[0].style.bg, None);

        let sp50 = slim_progress_bar_spans(0.5, 6, YELLOW, None);
        let ss50: Vec<char> = sp50[0].content.chars().collect();
        assert_eq!(ss50[0], VG_SLIM_PROG_L_FULL);
        assert_eq!(ss50[1] as u32, VG_SLIM_PROG_MID_BASE + 8);
        assert_eq!(ss50[2] as u32, VG_SLIM_PROG_MID_BASE + 8);
        assert_eq!(ss50[3] as u32, VG_SLIM_PROG_MID_BASE);
        assert_eq!(ss50[5], VG_SLIM_PROG_R_EMPTY);

        let sp100 = slim_progress_bar_spans(1.0, 6, GREEN, None);
        let ss100: Vec<char> = sp100[0].content.chars().collect();
        assert_eq!(ss100[0], VG_SLIM_PROG_L_FULL);
        assert_eq!(ss100[5], VG_SLIM_PROG_R_FULL);
        assert!(
            ss100[1..5]
                .iter()
                .all(|&c| c as u32 == VG_SLIM_PROG_MID_BASE + 8)
        );
        // Partial left & right endcap stepping (zero snap / zero dead zone at either end).
        let sp_r7 = slim_progress_bar_spans(47.0 / 48.0, 6, GREEN, None);
        let ssr7: Vec<char> = sp_r7[0].content.chars().collect();
        assert_eq!(ssr7[5] as u32, VG_SLIM_PROG_R_BASE + 7);
        assert_eq!(ssr7[4] as u32, VG_SLIM_PROG_MID_BASE + 8);
        let sp_l1 = slim_progress_bar_spans(1.0 / 48.0, 6, GREEN, None);
        let ssl1: Vec<char> = sp_l1[0].content.chars().collect();
        assert_eq!(ssl1[0] as u32, VG_SLIM_PROG_L_BASE + 1);
        assert_eq!(ssl1[1] as u32, VG_SLIM_PROG_MID_BASE);
        for cp in VG_SLIM_PROG_L_BASE..=(VG_SLIM_PROG_R_BASE + 8) {
            assert!(!is_vg_wide_icon(char::from_u32(cp).unwrap()));
        }

        // Style A 4-row glass card (Transfer) paints top cap, multi-row rail, right-aligned ×, and clean plain bottom cap.
        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 4));
        let mut r1_right = Vec::new();
        push_card_close_glyph(&mut r1_right, false, TILE_BG);
        assert_eq!(spans_width(&r1_right), 3);
        let close_rect = draw_glass_toast_card(
            &mut buf,
            Rect::new(0, 0, 14, 4),
            YELLOW,
            TILE_BG,
            vec![
                (
                    vec![span_styled("claude", Some(PEACH), Some(TILE_BG), true)],
                    r1_right,
                ),
                (
                    vec![span_styled("ready", Some(TEXT), Some(TILE_BG), false)],
                    Vec::new(),
                ),
            ],
        );
        assert_eq!(close_rect, Some(Rect::new(11, 1, 3, 1)));
        assert_eq!(buf[(0, 0)].symbol(), VG_CAP_TL.to_string());
        assert_eq!(buf[(13, 0)].symbol(), VG_CAP_TR.to_string());
        assert_eq!(buf[(0, 1)].symbol(), VG_RAIL_TOP.to_string());
        assert_eq!(buf[(0, 2)].symbol(), VG_RAIL_BOT.to_string());
        assert_eq!(buf[(12, 1)].symbol(), "×");
        assert_eq!(buf[(0, 3)].symbol(), VG_CAP_BL.to_string());
        assert_eq!(buf[(1, 3)].symbol(), VG_CAP_BOT.to_string());
        assert_eq!(buf[(1, 3)].fg, TILE_BG);
        assert_eq!(buf[(13, 3)].symbol(), VG_CAP_BR.to_string());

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
                && is_vg_wide_icon(VG_EYE)
        );
        assert_eq!(icon_gap(ICON_ATTACHED), " ");
        assert_eq!(icon_gap(ICON_DETACHED), " ");
        assert_eq!(icon_gap(ICON_GHOST), " ");
        assert_eq!(icon_gap(ICON_SEARCH), " ");
        assert_eq!(icon_gap(ICON_UNSEEN), " ");
    }

    #[test]
    fn shared_pills_hosts_card_close_and_card_caps_stay_consistent() {
        assert_eq!(host_visual(true, false), (ICON_LOCAL, CYAN));
        assert_eq!(host_visual(false, false), (ICON_REMOTE, MAUVE));
        assert_eq!(host_visual(false, true), (ICON_OFFLINE, RED));

        // Path-like title never false-matches Go, while explicit app or command title resolves cleanly.
        assert_eq!(program_icon_for("", "/srv/go"), (ICON_TERM, OV1));
        assert_eq!(
            program_icon_for("claude", "/srv/go"),
            program_icon("claude")
        );
        assert_eq!(program_icon_for("", "gitui ~/repo"), program_icon("git"));

        let cur = badge_pill_spans("current", SUB0, SURFACE0, Some(TILE_BG), false);
        assert_eq!(spans_width(&cur), 9);
        assert_eq!(cur[0].style.fg, Some(SURFACE0));
        assert_eq!(cur[0].style.bg, Some(TILE_BG));
        assert_eq!(cur[2].style.bg, Some(TILE_BG));

        let ssh = route_pill_spans_on("ssh", Some(TILE_BG)).expect("ssh route pill");
        assert_eq!(spans_width(&ssh), 5);
        assert_eq!(ssh[0].style.bg, Some(TILE_BG));
        assert_eq!(ssh[1].content.as_ref(), "SSH");
        assert_eq!(ssh[1].style.fg, Some(CYAN));
        assert!(route_pill_spans_on("local", None).is_none());

        let btn = button_spans_on(
            ActionBtn {
                key: "o",
                icon: ICON_TAB,
                label: "open",
                color: CYAN,
                primary: true,
            },
            false,
            false,
            Some(TILE_BG),
        );
        assert_eq!(btn.first().unwrap().style.bg, Some(TILE_BG));
        assert_eq!(btn.last().unwrap().style.bg, Some(TILE_BG));

        let sess = session_label_spans("vps:dev", 20, Some(TILE_BG));
        assert_eq!(spans_width(&sess), 7);
        assert_eq!(sess[0].style.fg, Some(MAUVE));
        assert_eq!(sess[1].style.fg, Some(SURFACE2));
        assert_eq!(sess[2].style.fg, Some(SUB0));

        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        draw_card_caps(&mut buf, 1, 1, 8, SURFACE0);
        assert_eq!(buf[(1, 0)].symbol(), VG_CAP_TL.to_string());
        assert_eq!(buf[(8, 0)].symbol(), VG_CAP_TR.to_string());
        assert_eq!(buf[(1, 2)].symbol(), VG_CAP_BL.to_string());
        assert_eq!(buf[(8, 2)].symbol(), VG_CAP_BR.to_string());

        let counts = StatusCounts {
            errors: 2,
            blocked: 3,
            working: 4,
            done: 5,
        };
        let count_spans = counts.spans(0, Some(TILE_BG));
        for (digit, col) in [("2", RED), ("3", YELLOW), ("4", BLUE), ("5", GREEN)] {
            let sp = count_spans
                .iter()
                .find(|s| s.content.trim() == digit)
                .expect("count digit span");
            assert_eq!(sp.style.fg, Some(col));
            assert!(sp.style.add_modifier.contains(Modifier::BOLD));
        }
    }
}
