use crate::hub::model::{HUB_MIN_ROWS, HitMap};
use crate::hub::state::HubController;
use crate::protocol::StatusEntry;
use crate::terminal::{KeyCode, KeyEvent, Modifiers};
use crate::theme::{self as T, ActionBtn};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
};
use std::num::NonZeroU16;

pub const PEEK_SCROLLBACK: usize = 2000;

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap_or(NonZeroU16::MIN)
}

pub struct PeekState {
    pub entry: StatusEntry,
    pub session: String,
    pub title: String,
    pub parser: vt100::Parser,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    pub max_scroll: usize,
    pub row_start: u16,
    pub view_h: u16,
    pub interactive: bool,
    pub typing: bool,
    pub connected: bool,
    pub closed: bool,
    pub finished: bool,
    pub close_reason: String,
    pub error: String,
}

impl PeekState {
    pub fn new(entry: StatusEntry, session: String, title: String) -> Self {
        Self {
            entry,
            session,
            title,
            parser: vt100::Parser::new(nz(24), nz(80), PEEK_SCROLLBACK),
            cols: 80,
            rows: 24,
            scrollback: 0,
            max_scroll: 0,
            row_start: 0,
            view_h: 20,
            interactive: false,
            typing: false,
            connected: false,
            closed: false,
            finished: false,
            close_reason: String::new(),
            error: String::new(),
        }
    }

    pub fn reset(&mut self, cols: u16, rows: u16, interactive: bool) {
        let c = cols.max(1);
        let r = rows.max(1);
        self.cols = c;
        self.rows = r;
        self.parser = vt100::Parser::new(nz(r), nz(c), PEEK_SCROLLBACK);
        self.interactive = interactive;
        self.typing = false;
        self.connected = true;
        self.closed = false;
        self.finished = false;
        self.close_reason.clear();
        self.error.clear();
        self.scrollback = 0;
        self.sync_scrollback();
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.connected = true;
        if bytes.is_empty() {
            return;
        }
        let was_scrolled = self.scrollback > 0;
        self.parser.screen_mut().set_scrollback(0);
        let old_sb = self.parser.screen().scrollback_len();
        self.parser.process(bytes);
        let new_sb = self.parser.screen().scrollback_len();
        if was_scrolled {
            self.scrollback = self
                .scrollback
                .saturating_add(new_sb.saturating_sub(old_sb));
        }
        self.sync_scrollback();
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let c = cols.max(1);
        let r = rows.max(1);
        self.cols = c;
        self.rows = r;
        self.parser.screen_mut().set_scrollback(0);
        self.parser.set_size(nz(r), nz(c));
        self.sync_scrollback();
    }

    pub fn set_view_h(&mut self, view_h: u16) -> bool {
        let h = view_h.max(1);
        if self.view_h == h {
            return false;
        }
        self.view_h = h;
        self.sync_scrollback();
        true
    }

    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let prev = self.scrollback;
        let next = if delta >= 0 {
            self.scrollback
                .saturating_add(delta as usize)
                .min(self.max_scroll)
        } else {
            self.scrollback.saturating_sub(delta.unsigned_abs())
        };
        if next == prev {
            return false;
        }
        self.scrollback = next;
        self.sync_scrollback();
        true
    }

    pub fn scroll_to_top(&mut self) -> bool {
        if self.scrollback == self.max_scroll {
            return false;
        }
        self.scrollback = self.max_scroll;
        self.sync_scrollback();
        true
    }

    pub fn scroll_to_bottom(&mut self) -> bool {
        if self.scrollback == 0 {
            return false;
        }
        self.scrollback = 0;
        self.sync_scrollback();
        true
    }

    pub fn sync_scrollback(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
        let base_top = self.compute_live_base_top();
        let sb_len = self.parser.screen().scrollback_len();
        self.max_scroll = base_top as usize + sb_len;
        self.scrollback = self.scrollback.min(self.max_scroll);

        let (vt_sb, mut row_start) = if self.scrollback <= base_top as usize {
            (0usize, base_top.saturating_sub(self.scrollback as u16))
        } else {
            (self.scrollback - base_top as usize, 0u16)
        };

        // When actively typing at live bottom, keep the target cursor row inside the viewport.
        if self.typing && self.scrollback == 0 {
            let screen = self.parser.screen();
            let view_h = self.view_h.max(1);
            let rows = screen.size().0.get();
            if rows > view_h {
                let (cur_r, _) = screen.cursor_position();
                if cur_r < row_start {
                    row_start = cur_r;
                } else if cur_r >= row_start.saturating_add(view_h) {
                    row_start = cur_r + 1 - view_h;
                }
            }
        }

        self.row_start = row_start;
        self.parser.screen_mut().set_scrollback(vt_sb);
    }

    fn compute_live_base_top(&self) -> u16 {
        let screen = self.parser.screen();
        let (rows_nz, cols_nz) = screen.size();
        let rows = rows_nz.get();
        let cols = cols_nz.get();
        let view_h = self.view_h.max(1);
        if rows <= view_h {
            return 0;
        }

        let mut last_non_empty: u16 = 0;
        'scan: for r in (0..rows).rev() {
            for c in 0..cols {
                if let Some(cell) = screen.cell(r, c)
                    && cell.has_contents()
                    && !cell.contents().trim().is_empty()
                {
                    last_non_empty = r;
                    break 'scan;
                }
            }
        }
        let (cur_r, _) = screen.cursor_position();
        let active_end = (last_non_empty.max(cur_r) + 1).min(rows);
        active_end.saturating_sub(view_h)
    }
}

fn csi_modifier(mods: Modifiers) -> Option<u8> {
    let mut bits = 0u8;
    if mods.shift {
        bits |= 1;
    }
    if mods.alt {
        bits |= 2;
    }
    if mods.ctrl {
        bits |= 4;
    }
    if mods.super_key {
        bits |= 8;
    }
    (bits != 0).then_some(bits + 1)
}

fn encode_csi_cursor(ch: char, mods: Modifiers, app_cursor: bool) -> Vec<u8> {
    if let Some(m) = csi_modifier(mods) {
        format!("\x1b[1;{m}{ch}").into_bytes()
    } else if app_cursor {
        format!("\x1bO{ch}").into_bytes()
    } else {
        format!("\x1b[{ch}").into_bytes()
    }
}

fn encode_csi_tilde(code: u8, mods: Modifiers) -> Vec<u8> {
    if let Some(m) = csi_modifier(mods) {
        format!("\x1b[{code};{m}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

/// Encode a `KeyEvent` from Hub into standard VT input bytes for the target PTY.
pub fn encode_peek_key(ev: KeyEvent, app_cursor: bool) -> Vec<u8> {
    let mods = ev.mods;
    match ev.code {
        KeyCode::Escape => vec![0x1b],
        KeyCode::Enter => {
            if mods.alt {
                vec![0x1b, b'\r']
            } else {
                vec![b'\r']
            }
        }
        KeyCode::Tab => {
            if mods.alt {
                vec![0x1b, b'\t']
            } else {
                vec![b'\t']
            }
        }
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => {
            if mods.alt {
                vec![0x1b, 0x7f]
            } else {
                vec![0x7f]
            }
        }
        KeyCode::Delete => encode_csi_tilde(3, mods),
        KeyCode::Up => encode_csi_cursor('A', mods, app_cursor),
        KeyCode::Down => encode_csi_cursor('B', mods, app_cursor),
        KeyCode::Right => encode_csi_cursor('C', mods, app_cursor),
        KeyCode::Left => encode_csi_cursor('D', mods, app_cursor),
        KeyCode::Home => encode_csi_cursor('H', mods, app_cursor),
        KeyCode::End => encode_csi_cursor('F', mods, app_cursor),
        KeyCode::PageUp => encode_csi_tilde(5, mods),
        KeyCode::PageDown => encode_csi_tilde(6, mods),
        KeyCode::Char(ch) => {
            let mut out = Vec::with_capacity(6);
            if mods.alt {
                out.push(0x1b);
            }
            if mods.ctrl {
                let ctrl_byte = match ch {
                    'a'..='z' => Some((ch as u8) - b'a' + 1),
                    'A'..='Z' => Some((ch as u8) - b'A' + 1),
                    '@' | ' ' => Some(0x00),
                    '[' => Some(0x1b),
                    '\\' => Some(0x1c),
                    ']' => Some(0x1d),
                    '^' => Some(0x1e),
                    '_' => Some(0x1f),
                    '?' => Some(0x7f),
                    _ => None,
                };
                if let Some(b) = ctrl_byte {
                    out.push(b);
                    return out;
                }
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            out
        }
    }
}

fn map_vt_color(c: vt100::Color) -> Option<Color> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(Color::Indexed(i)),
        vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
    }
}

fn peek_accent(peek: &PeekState) -> Color {
    if !peek.error.is_empty() {
        return T::RED;
    }
    if peek.typing {
        return T::GREEN;
    }
    if peek.closed {
        return if peek.finished { T::OV1 } else { T::YELLOW };
    }
    match peek.entry.state.as_str() {
        "blocked" => T::YELLOW,
        "error" | "failed" => T::RED,
        "done" | "finished" => T::GREEN,
        _ => T::CYAN,
    }
}

fn render_peek_top_border(
    buf: &mut Buffer,
    modal: Rect,
    peek: &PeekState,
    accent: Color,
    frame: usize,
) {
    let cols = modal.width;
    let inner = cols.saturating_sub(2) as usize;
    let bg = Some(T::BASE);
    let prog_src = if !peek.entry.app.is_empty() {
        peek.entry.app.as_str()
    } else {
        peek.entry.title.as_str()
    };
    let (pi, pc) = T::program_icon(prog_src);

    let mut right = vec![T::span_styled(" ", None, bg, false)];
    if peek.scrollback > 0 {
        right.push(T::span_styled(
            format!("↑{}/{} ", peek.scrollback, peek.max_scroll),
            Some(T::YELLOW),
            bg,
            true,
        ));
    }
    right.push(T::span_styled(
        format!("{}×{}", peek.cols, peek.rows),
        Some(T::OV0),
        bg,
        false,
    ));
    right.push(T::span_styled(" ─", Some(accent), bg, false));
    let right_w = T::spans_width(&right);

    let badge: Vec<Span<'static>> = if !peek.error.is_empty() {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled("ERR", Some(T::RED), bg, true),
        ]
    } else if !peek.connected {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled(T::spinner_glyph(frame), Some(T::CYAN), bg, false),
            T::span_styled("connecting", Some(T::SUB0), bg, false),
        ]
    } else if peek.typing {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled("● TYPING", Some(T::GREEN), bg, true),
        ]
    } else if peek.closed && peek.finished {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled(T::ICON_CHECK, Some(T::GREEN), bg, false),
            T::span_styled("finished", Some(T::SUB0), bg, false),
        ]
    } else if peek.closed {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled("closed", Some(T::YELLOW), bg, true),
        ]
    } else if peek.interactive {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled("● LIVE", Some(T::CYAN), bg, true),
        ]
    } else {
        vec![
            T::span_styled(" ", None, bg, false),
            T::span_styled("READ-ONLY", Some(T::OV1), bg, false),
        ]
    };

    let prefix_w = 2 + T::display_width(pi) + T::spans_width(&badge) + 2;
    let title_budget = inner.saturating_sub(prefix_w + right_w + 2).max(4);
    let mut left = vec![
        T::span_styled("─ ", Some(accent), bg, false),
        T::span_styled(pi, Some(pc), bg, false),
        T::span_styled(
            T::truncate(&peek.title, title_budget),
            Some(T::TEXT),
            bg,
            true,
        ),
    ];
    left.extend(badge);
    left.push(T::span_styled(" ", None, bg, false));

    let mut line = vec![T::span_styled("╭", Some(accent), bg, false)];
    let fill = inner.saturating_sub(T::spans_width(&left) + right_w);
    line.extend(left);
    line.push(T::span_styled("─".repeat(fill), Some(accent), bg, false));
    line.extend(right);
    line.push(T::span_styled("╮", Some(accent), bg, false));
    T::render_spans(buf, modal.x, modal.y, cols, line, bg, None);
}

fn render_peek_body(
    buf: &mut Buffer,
    body: Rect,
    peek: &PeekState,
    frame: usize,
) -> Option<(u16, u16)> {
    let base_style = Style::default().fg(T::TEXT).bg(T::BASE);
    for y in body.top()..body.bottom() {
        for x in body.left()..body.right() {
            buf[(x, y)].set_symbol(" ").set_style(base_style);
        }
    }

    if !peek.error.is_empty() {
        let msg = vec![
            T::span_fg(T::ICON_ERR, T::RED),
            T::span_styled(
                format!(
                    " {}",
                    T::truncate(&peek.error, body.width.saturating_sub(6) as usize)
                ),
                Some(T::RED),
                Some(T::BASE),
                true,
            ),
        ];
        let mw = T::spans_width(&msg);
        let pad = (body.width as usize).saturating_sub(mw) / 2;
        let mut line = vec![T::span_styled(" ".repeat(pad), None, Some(T::BASE), false)];
        line.extend(msg);
        T::render_spans(
            buf,
            body.x,
            body.y + body.height / 2,
            body.width,
            line,
            Some(T::BASE),
            None,
        );
        return None;
    }

    if !peek.connected {
        let msg = vec![
            T::span_fg(T::spinner_glyph(frame), T::CYAN),
            T::span_styled(
                format!("attaching to {}…", peek.entry.hc_id),
                Some(T::SUB0),
                Some(T::BASE),
                false,
            ),
        ];
        let mw = T::spans_width(&msg);
        let pad = (body.width as usize).saturating_sub(mw) / 2;
        let mut line = vec![T::span_styled(" ".repeat(pad), None, Some(T::BASE), false)];
        line.extend(msg);
        T::render_spans(
            buf,
            body.x,
            body.y + body.height / 2,
            body.width,
            line,
            Some(T::BASE),
            None,
        );
        return None;
    }

    let screen = peek.parser.screen();
    let (rows_nz, cols_nz) = screen.size();
    let src_rows = rows_nz.get();
    let src_cols = cols_nz.get();
    let (cur_r, cur_c) = screen.cursor_position();

    let col_start: u16 = if peek.typing && cur_c >= body.width && body.width > 0 {
        (cur_c + 1)
            .saturating_sub(body.width)
            .min(src_cols.saturating_sub(body.width))
    } else {
        0
    };

    let vis_rows = body.height.min(src_rows.saturating_sub(peek.row_start));
    let vis_cols = body.width.min(src_cols.saturating_sub(col_start));

    for dy in 0..vis_rows {
        let sr = peek.row_start + dy;
        let by = body.y + dy;
        let mut dx = 0u16;
        while dx < vis_cols {
            let sc = col_start + dx;
            let bx = body.x + dx;
            let Some(cell) = screen.cell(sr, sc) else {
                dx += 1;
                continue;
            };
            if cell.is_wide_continuation() {
                if dx == 0 {
                    buf[(bx, by)].set_symbol(" ").set_style(base_style);
                }
                dx += 1;
                continue;
            }

            let mut fg = map_vt_color(cell.fgcolor()).unwrap_or(T::TEXT);
            let mut bg = map_vt_color(cell.bgcolor()).unwrap_or(T::BASE);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut style = Style::default().fg(fg).bg(bg);
            if cell.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if cell.dim() {
                style = style.add_modifier(Modifier::DIM);
            }
            if cell.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }

            let is_wide = cell.is_wide();
            if is_wide && dx + 1 >= vis_cols {
                buf[(bx, by)].set_symbol(" ").set_style(style);
                dx += 1;
                continue;
            }

            let sym = if cell.has_contents() && !cell.contents().is_empty() {
                cell.contents()
            } else {
                " "
            };
            buf[(bx, by)].set_symbol(sym).set_style(style);
            if is_wide {
                buf[(bx + 1, by)].reset();
                dx += 2;
            } else {
                dx += 1;
            }
        }
    }

    if peek.typing
        && peek.scrollback == 0
        && !screen.hide_cursor()
        && cur_r >= peek.row_start
        && cur_r < peek.row_start.saturating_add(body.height)
        && cur_c >= col_start
        && cur_c < col_start.saturating_add(body.width)
    {
        return Some((
            body.x + (cur_c - col_start),
            body.y + (cur_r - peek.row_start),
        ));
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn render_peek_action_bar(
    buf: &mut Buffer,
    modal: Rect,
    ctrl: &HubController,
    peek: &PeekState,
    accent: Color,
    inner_w: u16,
    sep_y: u16,
    bar_y: u16,
    hit_map: &mut HitMap,
) {
    let iw = inner_w as usize;
    let bg = Some(T::BASE);
    T::render_spans(
        buf,
        modal.x,
        sep_y,
        modal.width,
        vec![T::span_styled(
            format!("├{}┤", "─".repeat(iw)),
            Some(T::blend(accent, 0.55)),
            bg,
            false,
        )],
        bg,
        None,
    );

    let mut btns: Vec<(&'static str, ActionBtn)> = Vec::new();
    if peek.typing {
        btns.push((
            "exit_type",
            ActionBtn {
                key: "^]",
                icon: T::ICON_CLOSE,
                label: "stop typing",
                color: T::GREEN,
                primary: true,
            },
        ));
        btns.push((
            "jump",
            ActionBtn {
                key: "↵",
                icon: T::ICON_TERM,
                label: "jump",
                color: T::CYAN,
                primary: false,
            },
        ));
        btns.push((
            "close",
            ActionBtn {
                key: "×",
                icon: T::ICON_CLOSE,
                label: "back",
                color: T::OV1,
                primary: false,
            },
        ));
    } else {
        let can_type = peek.interactive && !peek.closed && peek.error.is_empty();
        if can_type {
            btns.push((
                "i",
                ActionBtn {
                    key: "i",
                    icon: T::ICON_TERM,
                    label: "type",
                    color: T::GREEN,
                    primary: true,
                },
            ));
        }
        btns.push((
            "↵",
            ActionBtn {
                key: "↵",
                icon: T::ICON_CHECK,
                label: "jump",
                color: T::CYAN,
                primary: !can_type,
            },
        ));
        btns.push((
            "esc",
            ActionBtn {
                key: "esc",
                icon: T::ICON_CLOSE,
                label: "back",
                color: T::OV1,
                primary: false,
            },
        ));
    }

    let hint_txt = if peek.typing {
        "typing live · Ctrl+] exit "
    } else if peek.max_scroll > 0 {
        "j/k PgUp/Dn g/G scroll "
    } else {
        "0-resize live view "
    };
    let hint_span = T::span_styled(hint_txt, Some(T::OV0), bg, false);
    let hw = T::display_width(hint_txt);

    let full_need: usize = btns
        .iter()
        .map(|(_, b)| T::spans_width(&T::button_spans(*b, false, false)))
        .sum::<usize>()
        + btns.len().saturating_sub(1);
    let compact = full_need > iw.saturating_sub(hw + 1).max(1);

    let mut segs = vec![T::span_styled(" ", None, bg, false)];
    let mut x = modal.x + 2;
    for (i, (hit_key, btn)) in btns.into_iter().enumerate() {
        let bs = T::button_spans(btn, ctrl.hover_btn == hit_key, compact);
        let bw = T::spans_width(&bs);
        if T::spans_width(&segs) + usize::from(i > 0) + bw > iw {
            break;
        }
        if i > 0 {
            segs.push(T::span_styled(" ", None, bg, false));
            x += 1;
        }
        hit_map.buttons.push((bar_y, x, x + bw as u16, hit_key));
        segs.extend(bs);
        x += bw as u16;
    }
    let used = T::spans_width(&segs);
    if used + hw <= iw {
        segs.push(T::span_styled(" ".repeat(iw - used - hw), None, bg, false));
        segs.push(hint_span);
    }
    T::render_spans(buf, modal.x + 1, bar_y, inner_w, segs, bg, None);
}

fn render_peek_bottom_border(
    buf: &mut Buffer,
    modal: Rect,
    y: u16,
    accent: Color,
    note: &str,
) {
    let cols = modal.width;
    let inner = cols.saturating_sub(2) as usize;
    let bg = Some(T::BASE);
    let clean = T::ensure_pua_spacing(&note.split_whitespace().collect::<Vec<_>>().join(" "));
    if clean.is_empty() || inner < 6 {
        T::render_spans(
            buf,
            modal.x,
            y,
            cols,
            vec![T::span_styled(
                format!("╰{}╯", "─".repeat(inner)),
                Some(accent),
                bg,
                false,
            )],
            bg,
            None,
        );
        return;
    }
    let mut segs = vec![
        T::span_styled("╰─ ", Some(accent), bg, false),
        T::span_styled(
            T::truncate(&clean, inner.saturating_sub(4).max(2)),
            Some(T::SUB1),
            bg,
            false,
        ),
        T::span_styled(" ", None, bg, false),
    ];
    let fill = (cols as usize).saturating_sub(T::spans_width(&segs) + 1);
    segs.push(T::span_styled("─".repeat(fill), Some(accent), bg, false));
    segs.push(T::span_styled("╯", Some(accent), bg, false));
    T::render_spans(buf, modal.x, y, cols, segs, bg, None);
}

/// Render Live Peek as a floating centered modal over the dimmed 3-column Hub.
pub fn render_peek_modal(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &HubController,
    peek: &PeekState,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    hit_map.buttons.clear();
    hit_map.delete_hits.clear();
    crate::hub::ui::dim_buffer(buf, area);

    let (mw, mh) = if area.width >= 36 && area.height >= 10 {
        let pad_x = (area.width / 16).clamp(2, 6);
        let pad_y = if area.height >= 24 { 2 } else { 1 };
        (
            area.width.saturating_sub(pad_x * 2).max(20),
            area.height.saturating_sub(pad_y * 2).max(6),
        )
    } else {
        (area.width.max(8), area.height.max(HUB_MIN_ROWS))
    };
    let mx = area.x + area.width.saturating_sub(mw) / 2;
    let my = area.y + area.height.saturating_sub(mh) / 2;
    let modal = Rect::new(mx, my, mw, mh);

    let inner_w = modal.width.saturating_sub(2).max(1);
    let body_h = modal.height.saturating_sub(4).max(1);
    let accent = peek_accent(peek);
    let bg = Some(T::BASE);

    hit_map.modal_rect = Some(modal);
    hit_map.peek_view_h = body_h;

    render_peek_top_border(buf, modal, peek, accent, ctrl.anim_frame);

    let body = Rect::new(modal.x + 1, modal.y + 1, inner_w, body_h);
    let cursor_xy = render_peek_body(buf, body, peek, ctrl.anim_frame);

    for row in 0..body_h {
        let y = modal.y + 1 + row;
        T::render_spans(
            buf,
            modal.x,
            y,
            1,
            vec![T::span_styled("│", Some(accent), bg, false)],
            bg,
            None,
        );
        if modal.width >= 2 {
            T::render_spans(
                buf,
                modal.right() - 1,
                y,
                1,
                vec![T::span_styled("│", Some(accent), bg, false)],
                bg,
                None,
            );
        }
    }

    let sep_y = modal.y + 1 + body_h;
    let bar_y = sep_y + 1;
    let bot_y = bar_y + 1;
    render_peek_action_bar(
        buf, modal, ctrl, peek, accent, inner_w, sep_y, bar_y, hit_map,
    );

    if bar_y < modal.bottom() {
        T::render_spans(
            buf,
            modal.x,
            bar_y,
            1,
            vec![T::span_styled("│", Some(accent), bg, false)],
            bg,
            None,
        );
        if modal.width >= 2 {
            T::render_spans(
                buf,
                modal.right() - 1,
                bar_y,
                1,
                vec![T::span_styled("│", Some(accent), bg, false)],
                bg,
                None,
            );
        }
    }

    if bot_y < modal.bottom() {
        let note = if peek.closed && !peek.close_reason.is_empty() && !peek.finished {
            format!("stream closed: {}", peek.close_reason)
        } else {
            String::new()
        };
        render_peek_bottom_border(buf, modal, bot_y, accent, &note);
    }

    cursor_xy
}
