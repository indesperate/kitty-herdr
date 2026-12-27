use crate::protocol::{BossMessage, encode_hub_osc};
use crossterm::terminal::{self, WindowSize};
use ratatui::{Terminal, backend::CrosstermBackend};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde::Serialize;
use signal_hook::consts::signal::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::low_level::pipe as signal_pipe;
use std::collections::VecDeque;
use std::io::{self, Read, Stdout, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use vte::{Params, Parser, Perform};

const POINTER_PUSH_HAND: &str = "\x1b]22;>pointer\x1b\\";
const POINTER_POP: &str = "\x1b]22;<\x1b\\";

const LEAVE_INDICATOR: u16 = 1 << 8;
const EXTRA_BTN_INDICATOR: u16 = 1 << 7;
const WHEEL_INDICATOR: u16 = 1 << 6;
const MOTION_INDICATOR: u16 = 1 << 5;
const ESC_FLUSH_TIMEOUT: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseBtn {
    Left,
    Middle,
    Right,
}

fn decode_mouse_btn(cb: u16) -> Option<MouseBtn> {
    match cb & 3 {
        0 => Some(MouseBtn::Left),
        1 => Some(MouseBtn::Middle),
        2 => Some(MouseBtn::Right),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Escape,
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Char(char),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub super_key: bool,
}

impl Modifiers {
    fn from_kitty_bits(bits: u16) -> Self {
        Self {
            shift: (bits & 1) != 0,
            alt: (bits & 2) != 0,
            ctrl: (bits & 4) != 0,
            super_key: (bits & 8) != 0,
        }
    }

    pub fn has_non_shift(self) -> bool {
        self.ctrl || self.alt || self.super_key
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub mods: Modifiers,
}

#[derive(Debug, Clone)]
pub enum TermEvent {
    Boss(Box<BossMessage>),
    Key(KeyEvent),
    Text { text: String, bracketed_paste: bool },
    Interrupt,
    Eot,
    MouseMove { x: u16, y: u16 },
    MouseDrag { x: u16, y: u16, btn: MouseBtn },
    MouseUp { x: u16, y: u16, btn: MouseBtn },
    MouseLeave,
    MouseClick { x: u16, y: u16, btn: MouseBtn },
    MouseWheel { x: u16, y: u16, up: bool },
    Resize,
    Quit,
}

#[derive(Debug, Clone, Copy)]
struct ScreenGeom {
    cols: u16,
    rows: u16,
    width_px: u16,
    height_px: u16,
}

impl ScreenGeom {
    fn query() -> Self {
        if let Ok(WindowSize {
            columns,
            rows,
            width,
            height,
        }) = terminal::window_size()
        {
            return Self {
                cols: columns.max(1),
                rows: rows.max(1),
                width_px: width,
                height_px: height,
            };
        }
        let (cols, rows) = terminal::size().unwrap_or((80, 24));
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            width_px: 0,
            height_px: 0,
        }
    }

    fn pixel_to_cell(self, px: u16, py: u16) -> (u16, u16) {
        let cx = if self.width_px >= self.cols && self.cols > 0 {
            let cell_w = (self.width_px / self.cols).max(1);
            (px.min(self.width_px.saturating_sub(1)) / cell_w).min(self.cols - 1)
        } else {
            px.saturating_sub(1).min(self.cols.saturating_sub(1))
        };
        let cy = if self.height_px >= self.rows && self.rows > 0 {
            let cell_h = (self.height_px / self.rows).max(1);
            (py.min(self.height_px.saturating_sub(1)) / cell_h).min(self.rows - 1)
        } else {
            py.saturating_sub(1).min(self.rows.saturating_sub(1))
        };
        (cx, cy)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SgrState {
    Idle,
    SawEsc,
    SawCsi,
    InSgrMouse,
}

fn parse_sgr_mouse_body(buf: &[u8]) -> Option<(u16, i32, i32)> {
    let s = std::str::from_utf8(buf).ok()?;
    let mut parts = s.split(';');
    let cb = parts.next()?.parse::<u16>().ok()?;
    let x = parts.next()?.parse::<i32>().ok()?;
    let y = parts.next()?.parse::<i32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((cb, x, y))
}

struct VtInput {
    parser: Parser,
    performer: InputPerformer,
    pending_esc_since: Option<Instant>,
    sgr_state: SgrState,
    sgr_buf: Vec<u8>,
}

impl VtInput {
    fn new(geom: ScreenGeom) -> Self {
        Self {
            parser: Parser::new(),
            performer: InputPerformer::new(geom),
            pending_esc_since: None,
            sgr_state: SgrState::Idle,
            sgr_buf: Vec::with_capacity(32),
        }
    }

    pub fn set_geom(&mut self, geom: ScreenGeom) {
        self.performer.geom = geom;
    }

    fn replay_sgr_buf(&mut self, tail: Option<u8>) {
        self.parser.advance(&mut self.performer, b"\x1b[<");
        self.parser.advance(&mut self.performer, &self.sgr_buf);
        if let Some(b) = tail {
            self.parser.advance(&mut self.performer, &[b]);
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending_esc_since = None;
        let mut i = 0;
        while i < bytes.len() {
            match self.sgr_state {
                SgrState::Idle => {
                    if let Some(rel) = bytes[i..].iter().position(|&b| b == 0x1b) {
                        if rel > 0 {
                            self.parser.advance(&mut self.performer, &bytes[i..i + rel]);
                            i += rel;
                        }
                        if self.performer.in_dcs || self.performer.in_bracketed_paste {
                            self.parser.advance(&mut self.performer, &bytes[i..i + 1]);
                        } else {
                            self.sgr_state = SgrState::SawEsc;
                        }
                        i += 1;
                    } else {
                        self.parser.advance(&mut self.performer, &bytes[i..]);
                        break;
                    }
                }
                SgrState::SawEsc => {
                    let b = bytes[i];
                    i += 1;
                    if b == b'[' {
                        self.sgr_state = SgrState::SawCsi;
                    } else if b == 0x1b {
                        self.parser.advance(&mut self.performer, &[0x1b]);
                    } else {
                        self.sgr_state = SgrState::Idle;
                        self.parser.advance(&mut self.performer, &[0x1b, b]);
                    }
                }
                SgrState::SawCsi => {
                    let b = bytes[i];
                    i += 1;
                    if b == b'<' {
                        self.sgr_buf.clear();
                        self.sgr_state = SgrState::InSgrMouse;
                    } else if b == 0x1b {
                        self.parser.advance(&mut self.performer, &[0x1b, b'[']);
                        self.sgr_state = SgrState::SawEsc;
                    } else {
                        self.sgr_state = SgrState::Idle;
                        self.parser.advance(&mut self.performer, &[0x1b, b'[', b]);
                    }
                }
                SgrState::InSgrMouse => {
                    let b = bytes[i];
                    i += 1;
                    if matches!(b, b'M' | b'm') {
                        if let Some((cb, x, y)) = parse_sgr_mouse_body(&self.sgr_buf) {
                            self.performer.handle_sgr_mouse_coords(cb, x, y, b as char);
                        } else {
                            self.replay_sgr_buf(Some(b));
                        }
                        self.sgr_buf.clear();
                        self.sgr_state = SgrState::Idle;
                    } else if matches!(b, b'0'..=b'9' | b';' | b'-') && self.sgr_buf.len() < 64 {
                        self.sgr_buf.push(b);
                    } else if b == 0x1b {
                        self.replay_sgr_buf(None);
                        self.sgr_buf.clear();
                        self.sgr_state = SgrState::SawEsc;
                    } else {
                        self.replay_sgr_buf(Some(b));
                        self.sgr_buf.clear();
                        self.sgr_state = SgrState::Idle;
                    }
                }
            }
        }
        self.performer.flush_text();
        // If input ended with a standalone ESC byte (legacy terminals without CSI u),
        // arm a short timeout so Escape still fires if no sequence byte follows.
        if self.sgr_state == SgrState::SawEsc
            && bytes.last() == Some(&0x1b)
            && !self.performer.in_dcs
        {
            self.pending_esc_since = Some(Instant::now());
        }
    }

    pub fn poll_esc_timeout(&mut self) -> Option<Duration> {
        let since = self.pending_esc_since?;
        let elapsed = since.elapsed();
        if elapsed >= ESC_FLUSH_TIMEOUT {
            self.pending_esc_since = None;
            self.sgr_state = SgrState::Idle;
            self.sgr_buf.clear();
            self.parser = Parser::new();
            self.performer.events.push_back(TermEvent::Key(KeyEvent {
                code: KeyCode::Escape,
                mods: Modifiers::default(),
            }));
            None
        } else {
            Some(ESC_FLUSH_TIMEOUT - elapsed)
        }
    }

    pub fn drain_events(&mut self) -> impl Iterator<Item = TermEvent> + '_ {
        self.performer.events.drain(..)
    }
}

struct InputPerformer {
    geom: ScreenGeom,
    events: VecDeque<TermEvent>,
    in_dcs: bool,
    dcs_buf: Vec<u8>,
    in_bracketed_paste: bool,
    text_buf: String,
}

impl InputPerformer {
    fn new(geom: ScreenGeom) -> Self {
        Self {
            geom,
            events: VecDeque::new(),
            in_dcs: false,
            dcs_buf: Vec::new(),
            in_bracketed_paste: false,
            text_buf: String::new(),
        }
    }

    fn flush_text(&mut self) {
        if !self.text_buf.is_empty() {
            let text = std::mem::take(&mut self.text_buf);
            self.events.push_back(TermEvent::Text {
                text,
                bracketed_paste: self.in_bracketed_paste,
            });
        }
    }

    fn push_event(&mut self, ev: TermEvent) {
        self.flush_text();
        self.events.push_back(ev);
    }

    fn handle_sgr_mouse(&mut self, params: &Params, action: char) {
        let mut iter = params.iter();
        let cb = iter.next().and_then(|s| s.first().copied()).unwrap_or(0);
        let raw_x = iter.next().and_then(|s| s.first().copied()).unwrap_or(0) as i32;
        let raw_y = iter.next().and_then(|s| s.first().copied()).unwrap_or(0) as i32;
        self.handle_sgr_mouse_coords(cb, raw_x, raw_y, action);
    }

    fn handle_sgr_mouse_coords(&mut self, cb: u16, raw_x: i32, raw_y: i32, action: char) {
        if (cb & LEAVE_INDICATOR) != 0 {
            self.push_event(TermEvent::MouseLeave);
            return;
        }
        if (cb & EXTRA_BTN_INDICATOR) != 0 {
            return;
        }

        let px = raw_x.clamp(0, u16::MAX as i32) as u16;
        let py = raw_y.clamp(0, u16::MAX as i32) as u16;
        let (cx, cy) = self.geom.pixel_to_cell(px, py);

        if action == 'm' {
            if (cb & WHEEL_INDICATOR) == 0
                && let Some(btn) = decode_mouse_btn(cb)
            {
                self.push_event(TermEvent::MouseUp { x: cx, y: cy, btn });
            }
            return;
        }

        if (cb & MOTION_INDICATOR) != 0 {
            if (cb & WHEEL_INDICATOR) != 0 {
                return;
            }
            if (cb & 3) == 3 {
                self.push_event(TermEvent::MouseMove { x: cx, y: cy });
            } else if let Some(btn) = decode_mouse_btn(cb) {
                self.push_event(TermEvent::MouseDrag { x: cx, y: cy, btn });
            }
            return;
        }

        if (cb & WHEEL_INDICATOR) != 0 {
            match cb & 3 {
                0 => self.push_event(TermEvent::MouseWheel {
                    x: cx,
                    y: cy,
                    up: true,
                }),
                1 => self.push_event(TermEvent::MouseWheel {
                    x: cx,
                    y: cy,
                    up: false,
                }),
                _ => {}
            }
            return;
        }

        if let Some(btn) = decode_mouse_btn(cb) {
            self.push_event(TermEvent::MouseClick { x: cx, y: cy, btn });
        }
    }

    fn handle_csi_key(&mut self, params: &Params, action: char) {
        let mut iter = params.iter();
        let p0 = iter.next().unwrap_or(&[]);
        let p1 = iter.next().unwrap_or(&[]);

        // Ignore Kitty key-release events (event type == 3).
        let event_type = p1.get(1).copied().unwrap_or(1);
        if event_type == 3 {
            return;
        }

        let mods = Modifiers::from_kitty_bits(p1.first().copied().unwrap_or(1).saturating_sub(1));

        let code = match action {
            'A' => KeyCode::Up,
            'B' => KeyCode::Down,
            'C' => KeyCode::Right,
            'D' => KeyCode::Left,
            'H' => KeyCode::Home,
            'F' => KeyCode::End,
            'Z' => KeyCode::BackTab,
            '~' => match p0.first().copied().unwrap_or(0) {
                1 | 7 => KeyCode::Home,
                3 => KeyCode::Delete,
                4 | 8 => KeyCode::End,
                5 => KeyCode::PageUp,
                6 => KeyCode::PageDown,
                marker @ (200 | 201) => {
                    self.flush_text();
                    self.in_bracketed_paste = marker == 200;
                    return;
                }
                _ => return,
            },
            'u' => {
                let cp = p0.first().copied().unwrap_or(0);
                let shifted = p0.get(1).copied().unwrap_or(0);
                match cp {
                    9 => {
                        if mods.shift {
                            KeyCode::BackTab
                        } else {
                            KeyCode::Tab
                        }
                    }
                    13 | 57414 => KeyCode::Enter,
                    27 => KeyCode::Escape,
                    127 => KeyCode::Backspace,
                    57348 => return,
                    57349 => KeyCode::Delete,
                    57350 => KeyCode::Left,
                    57351 => KeyCode::Right,
                    57352 => KeyCode::Up,
                    57353 => KeyCode::Down,
                    57354 => KeyCode::PageUp,
                    57355 => KeyCode::PageDown,
                    57356 => KeyCode::Home,
                    57357 => KeyCode::End,
                    c => {
                        let effective = if mods.shift && !mods.has_non_shift() && shifted > 0 {
                            shifted
                        } else {
                            c
                        };
                        let Some(ch) = char::from_u32(effective as u32) else {
                            return;
                        };
                        if mods.ctrl && !mods.alt && !mods.super_key {
                            if ch == 'c' || ch == 'C' {
                                self.push_event(TermEvent::Interrupt);
                                return;
                            }
                            if ch == 'd' || ch == 'D' {
                                self.push_event(TermEvent::Eot);
                                return;
                            }
                        }
                        KeyCode::Char(ch)
                    }
                }
            }
            _ => return,
        };

        self.push_event(TermEvent::Key(KeyEvent { code, mods }));
    }
}

impl Perform for InputPerformer {
    fn print(&mut self, c: char) {
        // `vte` dispatches DEL (0x7f) through `print` rather than `execute`; Kitty sends
        // raw 0x7f for unmodified Backspace even with `CSI > 5 u` enabled.
        if c == '\x7f' {
            if !self.in_bracketed_paste {
                self.push_event(TermEvent::Key(KeyEvent {
                    code: KeyCode::Backspace,
                    mods: Modifiers::default(),
                }));
            }
            return;
        }
        self.text_buf.push(c);
    }

    fn execute(&mut self, byte: u8) {
        if self.in_bracketed_paste {
            if byte == b'\n' || byte == b'\r' {
                self.text_buf.push(' ');
            }
            return;
        }
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let plain = Modifiers::default();
        match byte {
            0x03 => self.push_event(TermEvent::Interrupt),
            0x04 => self.push_event(TermEvent::Eot),
            0x08 | 0x7f => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Backspace,
                mods: plain,
            })),
            0x09 => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Tab,
                mods: plain,
            })),
            0x0a | 0x0d => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Enter,
                mods: plain,
            })),
            0x01..=0x1a => {
                let ch = (b'a' + (byte - 1)) as char;
                self.push_event(TermEvent::Key(KeyEvent {
                    code: KeyCode::Char(ch),
                    mods: ctrl,
                }));
            }
            0x1c => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Char('\\'),
                mods: ctrl,
            })),
            0x1d => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Char(']'),
                mods: ctrl,
            })),
            0x1f => self.push_event(TermEvent::Key(KeyEvent {
                code: KeyCode::Char('_'),
                mods: ctrl,
            })),
            _ => {}
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, action: char) {
        self.flush_text();
        self.in_dcs = action == '@';
        self.dcs_buf.clear();
    }

    fn put(&mut self, byte: u8) {
        if self.in_dcs {
            self.dcs_buf.push(byte);
        }
    }

    fn unhook(&mut self) {
        if !self.in_dcs {
            return;
        }
        self.in_dcs = false;
        const PREFIX: &[u8] = b"kitty-cmd";
        if let Some(json_bytes) = self.dcs_buf.strip_prefix(PREFIX)
            && let Ok(msg) = serde_json::from_slice::<BossMessage>(json_bytes)
        {
            self.events.push_back(TermEvent::Boss(Box::new(msg)));
        }
        self.dcs_buf.clear();
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if intermediates == b"<" && (action == 'm' || action == 'M') {
            self.handle_sgr_mouse(params, action);
        } else if intermediates.is_empty() {
            self.handle_csi_key(params, action);
        }
    }
}

pub const ENV_BG_OPACITY: &str = "KITTY_HERDR_BG_OPACITY";
const MAX_KITTY_TRANSPARENT_BGS: usize = 7;

pub fn opacity_to_byte(opacity: f64) -> u8 {
    if !opacity.is_finite() {
        return 255;
    }
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn parse_opacity_byte(raw: Option<&str>) -> u8 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 255;
    };
    s.parse::<f64>().map(opacity_to_byte).unwrap_or(255)
}

fn map_cap_to_inner(ch: char) -> Option<char> {
    use crate::theme as T;
    match ch {
        T::VG_CAP_TL => Some(T::VG_ICAP_TL),
        T::VG_CAP_TR => Some(T::VG_ICAP_TR),
        T::VG_CAP_TOP => Some(T::VG_ICAP_TOP),
        T::VG_CAP_BL => Some(T::VG_ICAP_BL),
        T::VG_CAP_BR => Some(T::VG_ICAP_BR),
        T::VG_CAP_BOT => Some(T::VG_ICAP_BOT),
        _ => None,
    }
}

fn map_cap_to_opaque(ch: char) -> Option<char> {
    use crate::theme as T;
    match ch {
        T::VG_CAP_TL => Some(T::VG_OCAP_TL),
        T::VG_CAP_TR => Some(T::VG_OCAP_TR),
        T::VG_CAP_TOP => Some(T::VG_OCAP_TOP),
        T::VG_CAP_BL => Some(T::VG_OCAP_BL),
        T::VG_CAP_BR => Some(T::VG_OCAP_BR),
        T::VG_CAP_BOT => Some(T::VG_OCAP_BOT),
        _ => None,
    }
}

/// Extract up to 7 active float surface colors (`FRAME_BG` + card/tab body fills) for Kitty
/// `OSC 21` `transparent_background_color1..7` and rewrite `VG_CAP_*` cells inside glass frames
/// to disjoint `VG_ICAP_*` (or `VG_OCAP_*` on 8th+ overflow) so caps never double-blend over `FRAME_BG`.
pub fn prepare_float_frame_surfaces(
    buf: &mut ratatui::buffer::Buffer,
    bg_opacity_byte: u8,
) -> Vec<(u8, u8, u8, u8)> {
    use crate::theme as T;
    use ratatui::style::Color;
    use std::collections::{HashMap, HashSet};

    if bg_opacity_byte == 255 {
        return Vec::new();
    }

    let Color::Rgb(fr, fg_c, fb) = T::FRAME_BG else {
        return Vec::new();
    };
    let frame_rgb = (fr, fg_c, fb);

    let mut bg_counts: HashMap<(u8, u8, u8), usize> = HashMap::new();
    let mut cap_counts: HashMap<(u8, u8, u8), usize> = HashMap::new();
    let mut has_frame = false;

    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &buf[(x, y)];
            if let Color::Rgb(r, g, b) = cell.bg {
                if (r, g, b) == frame_rgb {
                    has_frame = true;
                }
                *bg_counts.entry((r, g, b)).or_insert(0) += 1;
            }
            if let Some(ch) = cell.symbol().chars().next() {
                if ch == T::VG_FRAME_TL {
                    has_frame = true;
                } else if T::is_surface_cap_glyph(ch)
                    && let Color::Rgb(r, g, b) = cell.fg
                {
                    *cap_counts.entry((r, g, b)).or_insert(0) += 1;
                }
            }
        }
    }

    let mut candidates: HashMap<(u8, u8, u8), usize> = HashMap::new();
    for (rgb, cap_n) in cap_counts {
        if rgb != frame_rgb {
            let bg_n = bg_counts.get(&rgb).copied().unwrap_or(0);
            candidates.insert(rgb, bg_n + cap_n);
        }
    }
    for std_col in [T::TILE_BG, T::SURFACE0] {
        if let Color::Rgb(r, g, b) = std_col
            && let Some(&bg_n) = bg_counts.get(&(r, g, b))
        {
            candidates.entry((r, g, b)).or_insert(bg_n);
        }
    }
    if candidates.is_empty() && !has_frame {
        for (&rgb, &bg_n) in &bg_counts {
            candidates.insert(rgb, bg_n);
        }
    }

    let mut ranked: Vec<((u8, u8, u8), usize)> = candidates.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut chosen: Vec<(u8, u8, u8)> = Vec::with_capacity(MAX_KITTY_TRANSPARENT_BGS);
    if has_frame {
        chosen.push(frame_rgb);
    }
    for (rgb, _) in ranked {
        if chosen.len() >= MAX_KITTY_TRANSPARENT_BGS {
            break;
        }
        chosen.push(rgb);
    }

    let chosen_set: HashSet<(u8, u8, u8)> = chosen.iter().copied().collect();
    let mut sym_buf = [0u8; 4];

    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            let Some(ch) = cell.symbol().chars().next() else {
                continue;
            };
            if !matches!(ch, T::VG_CAP_TL..=T::VG_CAP_BOT) {
                continue;
            }
            let Color::Rgb(r, g, b) = cell.fg else {
                continue;
            };
            if chosen_set.contains(&(r, g, b)) {
                if cell.bg == T::FRAME_BG
                    && let Some(icap) = map_cap_to_inner(ch)
                {
                    cell.set_symbol(icap.encode_utf8(&mut sym_buf));
                    cell.set_bg(Color::Reset);
                }
            } else if let Some(ocap) = map_cap_to_opaque(ch) {
                cell.set_symbol(ocap.encode_utf8(&mut sym_buf));
                if cell.bg == T::FRAME_BG {
                    cell.set_bg(Color::Reset);
                }
            }
        }
    }

    chosen
        .into_iter()
        .map(|(r, g, b)| (r, g, b, bg_opacity_byte))
        .collect()
}

/// Format an `OSC 21` sequence updating Kitty's per-window `transparent_background_color1..7`
/// slots from `prev` to `next` (clearing any trailing slots that were previously populated).
pub fn format_osc21_transparent_bgs(
    prev: &[(u8, u8, u8, u8)],
    next: &[(u8, u8, u8, u8)],
) -> String {
    use std::fmt::Write as _;

    let max_len = prev.len().max(next.len()).min(MAX_KITTY_TRANSPARENT_BGS);
    if max_len == 0 || prev == next {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::with_capacity(max_len);
    for idx in 0..max_len {
        let slot = idx + 1;
        match (prev.get(idx), next.get(idx)) {
            (p, Some(&(r, g, b, aa))) if p != Some(&(r, g, b, aa)) => {
                let alpha = aa as f64 / 255.0;
                parts.push(format!(
                    "transparent_background_color{slot}=#{r:02x}{g:02x}{b:02x}@{alpha:.4}"
                ));
            }
            (Some(_), None) => {
                parts.push(format!("transparent_background_color{slot}"));
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(parts.len() * 48 + 8);
    let _ = write!(out, "\x1b]21;{}\x1b\\", parts.join(";"));
    out
}

/// Manages raw TTY lifecycle, Kitty mouse/keyboard/OSC modes, signals, and Ratatui terminal.
pub struct TuiHost {
    pub terminal: Terminal<CrosstermBackend<Stdout>>,
    geom: ScreenGeom,
    input: VtInput,
    winch_rx: UnixStream,
    term_rx: UnixStream,
    int_rx: UnixStream,
    kitty_keyboard: bool,
    pointer_pushed: bool,
    default_bg: Option<(u8, u8, u8)>,
    is_float: bool,
    bg_opacity_byte: u8,
    atlas_dirty: bool,
    active_tbc: Vec<(u8, u8, u8, u8)>,
}

impl TuiHost {
    pub fn enter(kitty_keyboard: bool) -> io::Result<Self> {
        Self::enter_inner(kitty_keyboard, false)
    }

    pub fn enter_float(kitty_keyboard: bool) -> io::Result<Self> {
        Self::enter_inner(kitty_keyboard, true)
    }

    fn enter_inner(kitty_keyboard: bool, is_float: bool) -> io::Result<Self> {
        let bg_opacity_byte = if is_float {
            parse_opacity_byte(std::env::var(ENV_BG_OPACITY).ok().as_deref())
        } else {
            255
        };

        terminal::enable_raw_mode()?;
        let mut out = io::stdout();
        // Alternate screen, disable autowrap, hide cursor, bracketed paste, SGR pixel + full mouse.
        out.write_all(b"\x1b[?1049h\x1b[?7l\x1b[?25l\x1b[?2004h\x1b[?1016h\x1b[?1003h\x1b[2J")?;
        if kitty_keyboard {
            // Disambiguate escape codes (1) + report alternate keys (4).
            out.write_all(b"\x1b[>5u")?;
        }
        let regs = if is_float {
            crate::theme::vg_ui_glyph_registrations_for_opacity(
                bg_opacity_byte as f64 / 255.0,
                true,
            )
        } else {
            crate::theme::vg_ui_glyph_registrations()
        };
        out.write_all(regs.as_bytes())?;
        out.flush()?;

        let backend = CrosstermBackend::new(out);
        let terminal = Terminal::new(backend)?;
        let geom = ScreenGeom::query();

        let (winch_rx, winch_tx) = UnixStream::pair()?;
        winch_rx.set_nonblocking(true)?;
        signal_pipe::register(SIGWINCH, winch_tx)?;

        let (term_rx, term_tx) = UnixStream::pair()?;
        term_rx.set_nonblocking(true)?;
        signal_pipe::register(SIGTERM, term_tx.try_clone()?)?;
        signal_pipe::register(SIGHUP, term_tx)?;

        let (int_rx, int_tx) = UnixStream::pair()?;
        int_rx.set_nonblocking(true)?;
        signal_pipe::register(SIGINT, int_tx)?;

        Ok(Self {
            terminal,
            geom,
            input: VtInput::new(geom),
            winch_rx,
            term_rx,
            int_rx,
            kitty_keyboard,
            pointer_pushed: false,
            default_bg: None,
            is_float,
            bg_opacity_byte,
            atlas_dirty: false,
            active_tbc: Vec::new(),
        })
    }

    /// Update the float surface opacity (`0.0..=1.0`), marking the vector glyph atlas dirty
    /// for atomic re-registration on the next `draw_frame`. Returns `true` when changed.
    pub fn set_bg_opacity(&mut self, opacity: f64) -> bool {
        if !self.is_float {
            return false;
        }
        let next = opacity_to_byte(opacity);
        if next == self.bg_opacity_byte {
            return false;
        }
        self.bg_opacity_byte = next;
        self.atlas_dirty = true;
        true
    }

    pub fn emit_action<T: Serialize>(&mut self, payload: &T) -> io::Result<()> {
        let osc = encode_hub_osc(payload);
        let mut out = io::stdout().lock();
        out.write_all(osc.as_bytes())?;
        out.flush()
    }

    pub fn set_pointer_hand(&mut self, hand: bool) -> io::Result<()> {
        if hand == self.pointer_pushed {
            return Ok(());
        }
        self.pointer_pushed = hand;
        let seq = if hand { POINTER_PUSH_HAND } else { POINTER_POP };
        let mut out = io::stdout().lock();
        out.write_all(seq.as_bytes())?;
        out.flush()
    }

    /// Update the terminal window's default background via OSC 11 so Kitty's native
    /// rounded float padding seamlessly matches `Color::Reset` cells.
    pub fn set_default_bg(&mut self, color: ratatui::style::Color) -> io::Result<()> {
        let ratatui::style::Color::Rgb(r, g, b) = color else {
            return Ok(());
        };
        if self.default_bg == Some((r, g, b)) {
            return Ok(());
        }
        self.default_bg = Some((r, g, b));
        let seq = format!("\x1b]11;#{r:02x}{g:02x}{b:02x}\x1b\\");
        let mut out = io::stdout().lock();
        out.write_all(seq.as_bytes())?;
        out.flush()
    }

    pub fn draw_frame<F>(&mut self, f: F) -> io::Result<()>
    where
        F: FnOnce(&mut ratatui::Frame) -> Option<(u16, u16)>,
    {
        let mut has_cursor = false;
        let mut desired_tbc: Option<Vec<(u8, u8, u8, u8)>> = None;
        self.terminal.backend_mut().write_all(b"\x1b[?2026h")?;
        if self.is_float && self.atlas_dirty {
            let alpha = self.bg_opacity_byte as f64 / 255.0;
            let regs = crate::theme::vg_ui_glyph_registrations_for_opacity(alpha, true);
            {
                let backend = self.terminal.backend_mut();
                backend.write_all(crate::theme::GLYPH_PROTOCOL_CLEAR.as_bytes())?;
                backend.write_all(regs.as_bytes())?;
                backend.write_all(b"\x1b[2J")?;
            }
            self.terminal.swap_buffers();
            self.terminal.current_buffer_mut().reset();
            self.atlas_dirty = false;
        }
        let is_float = self.is_float;
        let bg_opacity_byte = self.bg_opacity_byte;
        self.terminal.draw(|frame| {
            if let Some((cx, cy)) = f(frame) {
                has_cursor = true;
                frame.set_cursor_position((cx, cy));
            }
            if is_float {
                desired_tbc = Some(prepare_float_frame_surfaces(
                    frame.buffer_mut(),
                    bg_opacity_byte,
                ));
            }
        })?;
        let backend = self.terminal.backend_mut();
        if let Some(next_tbc) = desired_tbc
            && next_tbc != self.active_tbc
        {
            let osc = format_osc21_transparent_bgs(&self.active_tbc, &next_tbc);
            if !osc.is_empty() {
                backend.write_all(osc.as_bytes())?;
            }
            self.active_tbc = next_tbc;
        }
        if has_cursor {
            backend.write_all(b"\x1b[5 q")?;
        }
        backend.write_all(b"\x1b[?2026l")?;
        backend.flush()
    }

    /// Block until stdin data, signal, or timeout elapses, then return parsed events.
    pub fn poll_events(&mut self, timeout: Option<Duration>) -> io::Result<Vec<TermEvent>> {
        let esc_rem = self.input.poll_esc_timeout();
        let eff_timeout = match (timeout, esc_rem) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let timeout_ts = eff_timeout.and_then(|d| Timespec::try_from(d).ok());

        let stdin = io::stdin();
        let mut fds = [
            PollFd::new(&stdin, PollFlags::IN),
            PollFd::new(&self.winch_rx, PollFlags::IN),
            PollFd::new(&self.term_rx, PollFlags::IN),
            PollFd::new(&self.int_rx, PollFlags::IN),
        ];

        if let Err(err) = poll(&mut fds, timeout_ts.as_ref()) {
            let io_err = io::Error::from(err);
            if io_err.kind() != io::ErrorKind::Interrupted {
                return Err(io_err);
            }
        }

        let revents = [
            fds[0].revents(),
            fds[1].revents(),
            fds[2].revents(),
            fds[3].revents(),
        ];

        let mut out: Vec<TermEvent> = self.input.drain_events().collect();

        if revents[2].contains(PollFlags::IN) {
            drain_nonblocking(&mut self.term_rx);
            out.push(TermEvent::Quit);
            return Ok(out);
        }

        if revents[3].contains(PollFlags::IN) {
            drain_nonblocking(&mut self.int_rx);
            out.push(TermEvent::Interrupt);
        }

        if revents[1].contains(PollFlags::IN) {
            drain_nonblocking(&mut self.winch_rx);
            self.geom = ScreenGeom::query();
            self.input.set_geom(self.geom);
            out.push(TermEvent::Resize);
        }

        if revents[0].intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR) {
            let mut buf = [0u8; 16384];
            match rustix::io::read(stdin.as_fd(), &mut buf) {
                Ok(0) => out.push(TermEvent::Quit),
                Ok(n) => {
                    self.input.feed(&buf[..n]);
                    out.extend(self.input.drain_events());
                }
                Err(err) => {
                    let io_err = io::Error::from(err);
                    if io_err.kind() != io::ErrorKind::Interrupted
                        && io_err.kind() != io::ErrorKind::WouldBlock
                    {
                        out.push(TermEvent::Quit);
                    }
                }
            }
        } else {
            let _ = self.input.poll_esc_timeout();
            out.extend(self.input.drain_events());
        }

        if self.is_float {
            for ev in &out {
                if let TermEvent::Boss(msg) = ev
                    && let BossMessage::BgOpacity(bg) = **msg
                {
                    self.set_bg_opacity(bg.clamped_opacity());
                }
            }
        }

        Ok(out)
    }
}

impl Drop for TuiHost {
    fn drop(&mut self) {
        let mut w = io::stdout().lock();
        if !self.active_tbc.is_empty() {
            let osc = format_osc21_transparent_bgs(&self.active_tbc, &[]);
            let _ = w.write_all(osc.as_bytes());
        }
        let _ = w.write_all(crate::theme::GLYPH_PROTOCOL_CLEAR.as_bytes());
        if self.default_bg.is_some() {
            let _ = w.write_all(b"\x1b]111\x1b\\");
        }
        if self.pointer_pushed {
            let _ = w.write_all(POINTER_POP.as_bytes());
        }
        if self.kitty_keyboard {
            let _ = w.write_all(b"\x1b[<u");
        }
        let _ =
            w.write_all(b"\x1b[0 q\x1b[?1003l\x1b[?1016l\x1b[?2004l\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = w.flush();
        let _ = terminal::disable_raw_mode();
    }
}

fn drain_nonblocking(stream: &mut UnixStream) {
    let mut buf = [0u8; 64];
    while matches!(stream.read(&mut buf), Ok(n) if n > 0) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_geom() -> ScreenGeom {
        ScreenGeom {
            cols: 80,
            rows: 24,
            width_px: 800,
            height_px: 480,
        }
    }

    #[test]
    fn parses_dcs_kitty_cmd_streamed_in_chunks() {
        let mut vt = VtInput::new(test_geom());
        vt.feed(b"\x1bP@kitty-cmd{\"herdr\":");
        assert_eq!(vt.drain_events().count(), 0);
        vt.feed(b"\"hidden\"}\x1b\\");
        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], TermEvent::Boss(ref b) if matches!(**b, BossMessage::Hidden)));
    }

    #[test]
    fn parses_sgr_pixel_mouse_click_move_wheel_and_leave() {
        let mut vt = VtInput::new(test_geom());
        // Move to pixel (105, 45) -> cell (10, 2)
        vt.feed(b"\x1b[<35;105;45M");
        // Left press then release at cell (10, 2) -> click + up
        vt.feed(b"\x1b[<0;105;45M\x1b[<0;105;45m");
        // Wheel up & down
        vt.feed(b"\x1b[<64;105;45M\x1b[<65;105;45M");
        // Kitty leave indicator (256 | 32 = 288)
        vt.feed(b"\x1b[<288;0;0M");

        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 6);
        assert!(matches!(events[0], TermEvent::MouseMove { x: 10, y: 2 }));
        assert!(matches!(
            events[1],
            TermEvent::MouseClick {
                x: 10,
                y: 2,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[2],
            TermEvent::MouseUp {
                x: 10,
                y: 2,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[3],
            TermEvent::MouseWheel {
                x: 10,
                y: _,
                up: true
            }
        ));
        assert!(matches!(
            events[4],
            TermEvent::MouseWheel {
                x: 10,
                y: _,
                up: false
            }
        ));
        assert!(matches!(events[5], TermEvent::MouseLeave));
    }

    #[test]
    fn parses_sgr_mouse_drag_and_release_buttons_and_modifiers() {
        let mut vt = VtInput::new(test_geom());
        // Left press (0), left drag (32), middle drag (33), right drag (34),
        // hover move with Shift (4 | 32 | 3 = 39), left drag with Ctrl (16 | 32 | 0 = 48),
        // middle release (1m), right release with Alt (8 | 2 = 10m),
        // ignored extra button press (128M), extra button drag (160M), wheel release (64m), no-btn release (3m).
        vt.feed(
            b"\x1b[<0;55;25M\
              \x1b[<32;155;25M\
              \x1b[<33;205;25M\
              \x1b[<34;255;25M\
              \x1b[<39;305;25M\
              \x1b[<48;355;25M\
              \x1b[<1;205;25m\
              \x1b[<10;255;25m\
              \x1b[<128;55;25M\
              \x1b[<160;55;25M\
              \x1b[<64;55;25m\
              \x1b[<3;55;25m",
        );

        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 8);
        assert!(matches!(
            events[0],
            TermEvent::MouseClick {
                x: 5,
                y: 1,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[1],
            TermEvent::MouseDrag {
                x: 15,
                y: 1,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[2],
            TermEvent::MouseDrag {
                x: 20,
                y: 1,
                btn: MouseBtn::Middle
            }
        ));
        assert!(matches!(
            events[3],
            TermEvent::MouseDrag {
                x: 25,
                y: 1,
                btn: MouseBtn::Right
            }
        ));
        assert!(matches!(events[4], TermEvent::MouseMove { x: 30, y: 1 }));
        assert!(matches!(
            events[5],
            TermEvent::MouseDrag {
                x: 35,
                y: 1,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[6],
            TermEvent::MouseUp {
                x: 20,
                y: 1,
                btn: MouseBtn::Middle
            }
        ));
        assert!(matches!(
            events[7],
            TermEvent::MouseUp {
                x: 25,
                y: 1,
                btn: MouseBtn::Right
            }
        ));
    }

    #[test]
    fn parses_kitty_keys_and_ignores_releases() {
        let mut vt = VtInput::new(test_geom());
        // Escape press, BackTab, Shift+X press, 'x' release (ignored), Ctrl+C via CSI u
        vt.feed(b"\x1b[27u\x1b[9;2u\x1b[120:88;2u\x1b[120;1:3u\x1b[99;5u");
        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 4);
        assert!(matches!(
            events[0],
            TermEvent::Key(KeyEvent {
                code: KeyCode::Escape,
                ..
            })
        ));
        assert!(matches!(
            events[1],
            TermEvent::Key(KeyEvent {
                code: KeyCode::BackTab,
                ..
            })
        ));
        assert!(matches!(
            events[2],
            TermEvent::Key(KeyEvent {
                code: KeyCode::Char('X'),
                ..
            })
        ));
        assert!(matches!(events[3], TermEvent::Interrupt));
    }

    #[test]
    fn handles_bracketed_paste() {
        let mut vt = VtInput::new(test_geom());
        vt.feed(b"\x1b[20");
        vt.feed(b"0~hello world\x1b[20");
        vt.feed(b"1~");
        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            TermEvent::Text {
                text,
                bracketed_paste: true
            } if text == "hello world"
        ));
    }

    #[test]
    fn parses_raw_del_backspace_and_preserves_order() {
        let mut vt = VtInput::new(test_geom());
        // Kitty sends raw 0x7f for unmodified Backspace even with CSI > 5 u active.
        vt.feed(b"abc\x7fd\x1b[127;5u\x1b[200~x\x7fy\x1b[201~");
        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 5, "unexpected events: {events:?}");
        assert!(matches!(
            &events[0],
            TermEvent::Text { text, bracketed_paste: false } if text == "abc"
        ));
        assert!(matches!(
            events[1],
            TermEvent::Key(KeyEvent {
                code: KeyCode::Backspace,
                mods,
            }) if !mods.ctrl && !mods.alt && !mods.shift
        ));
        assert!(matches!(
            &events[2],
            TermEvent::Text { text, bracketed_paste: false } if text == "d"
        ));
        assert!(matches!(
            events[3],
            TermEvent::Key(KeyEvent {
                code: KeyCode::Backspace,
                mods,
            }) if mods.ctrl
        ));
        assert!(matches!(
            &events[4],
            TermEvent::Text { text, bracketed_paste: true } if text == "xy"
        ));
    }

    #[test]
    fn parses_negative_sgr_pixel_mouse_and_split_chunks() {
        let mut vt = VtInput::new(test_geom());
        // Dragging into top padding (y < 0), releasing in top padding, leaving via top padding,
        // and split reads right across ESC / CSI / negative sign, plus DCS immediately before leave.
        vt.feed(b"\x1b[<32;405;-3M");
        vt.feed(b"\x1b[");
        vt.feed(b"<0;405;-");
        vt.feed(b"3m");
        vt.feed(b"\x1bP@kitty-cmd{\"herdr\":\"bar\",\"session\":\"dev\",\"tabs\":[]}\x1b\\\x1b[<288;35;-4M");
        vt.feed(b"\x1b[<32;-12;-5M");

        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 5, "unexpected events: {events:?}");
        assert!(matches!(
            events[0],
            TermEvent::MouseDrag {
                x: 40,
                y: 0,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(
            events[1],
            TermEvent::MouseUp {
                x: 40,
                y: 0,
                btn: MouseBtn::Left
            }
        ));
        assert!(matches!(events[2], TermEvent::Boss(_)));
        assert!(matches!(events[3], TermEvent::MouseLeave));
        assert!(matches!(
            events[4],
            TermEvent::MouseDrag {
                x: 0,
                y: 0,
                btn: MouseBtn::Left
            }
        ));
    }

    #[test]
    fn float_surface_opacity_osc21_and_inner_cap_rewrites() {
        use crate::theme as T;
        use ratatui::{buffer::Buffer, layout::Rect, style::Color};

        // 1. DCS BgOpacity parses and clamps cleanly.
        let mut vt = VtInput::new(test_geom());
        vt.feed(b"\x1bP@kitty-cmd{\"herdr\":\"bg_opacity\",\"opacity\":0.8}\x1b\\");
        let events: Vec<_> = vt.drain_events().collect();
        assert_eq!(events.len(), 1);
        match &events[0] {
            TermEvent::Boss(b) => match **b {
                BossMessage::BgOpacity(m) => assert!((m.clamped_opacity() - 0.8).abs() < 1e-6),
                ref other => panic!("expected BgOpacity, got {other:?}"),
            },
            other => panic!("expected Boss event, got {other:?}"),
        }
        assert_eq!(parse_opacity_byte(Some("0.8000")), 204);
        assert_eq!(parse_opacity_byte(Some("1.0")), 255);
        assert_eq!(parse_opacity_byte(None), 255);

        // 2. Float glyph atlas at 0.8 + float_frame_fill=true embeds fg@0.8000 and #11111bcc without stray ';'.
        let regs_08 = T::vg_ui_glyph_registrations_for_opacity(0.8, true);
        assert!(regs_08.contains("fg@0.8000"));
        assert!(regs_08.contains("#11111bcc"));
        let msgs: Vec<&str> = regs_08.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert_eq!(
            msgs.len(),
            (T::VG_LAST_REGISTERED_CP - 0x100000 + 1) as usize
        );
        for msg in msgs {
            let body = msg.strip_prefix("\x1b_25a1;r;").unwrap();
            assert_eq!(body.split(';').count(), 6);
        }

        // 3. Standalone card (Transfer/RemoteFile on Color::Reset): keeps VG_CAP_* and programs 1 OSC 21 slot.
        let mut toast_buf = Buffer::empty(Rect::new(0, 0, 14, 4));
        T::draw_glass_toast_card(
            &mut toast_buf,
            Rect::new(0, 0, 14, 4),
            T::BLUE,
            T::TILE_BG,
            vec![(
                vec![T::span_styled(
                    "bundle",
                    Some(T::TEXT),
                    Some(T::TILE_BG),
                    true,
                )],
                Vec::new(),
            )],
        );
        let tbc_standalone = prepare_float_frame_surfaces(&mut toast_buf, 204);
        assert_eq!(tbc_standalone, vec![(0x18, 0x18, 0x25, 204)]);
        assert_eq!(toast_buf[(0, 0)].symbol(), T::VG_CAP_TL.to_string());
        assert_eq!(toast_buf[(0, 0)].bg, Color::Reset);

        // 4. Inner cards inside draw_glass_frame: FRAME_BG takes slot 1, matched caps become VG_ICAP_*
        //    with Color::Reset bg (zero double-blend), and an 8th overflow card cap becomes VG_OCAP_*.
        let mut hub_buf = Buffer::empty(Rect::new(0, 0, 30, 30));
        T::draw_glass_frame(
            &mut hub_buf,
            Rect::new(0, 0, 30, 30),
            T::CYAN,
            vec![T::span_fg("sessions", T::CYAN)],
            Vec::new(),
            None,
        );
        for idx in 0..7u8 {
            let col = Color::Rgb(0x20 + idx * 10, 0x30, 0x40);
            let mid_y = 2 + (idx as u16) * 3;
            let w = if idx < 6 { 12 } else { 4 }; // idx=6 has fewest cells -> overflows 7 slots (1 frame + 6 cards)
            T::draw_card_caps(&mut hub_buf, 2, mid_y, w, col);
            T::render_spans(&mut hub_buf, 2, mid_y, w, Vec::new(), Some(col));
        }

        // At 1.0 opacity (255), no OSC 21 slots are used and VG_CAP_* stays untouched.
        let mut opaque_buf = hub_buf.clone();
        assert!(prepare_float_frame_surfaces(&mut opaque_buf, 255).is_empty());
        assert_eq!(opaque_buf[(2, 1)].symbol(), T::VG_CAP_TL.to_string());

        // At 0.8 opacity (204), 7 slots are chosen (FRAME_BG + 6 widest cards), inner caps -> VG_ICAP_*, overflow -> VG_OCAP_*.
        let tbc_hub = prepare_float_frame_surfaces(&mut hub_buf, 204);
        assert_eq!(tbc_hub.len(), 7);
        assert_eq!(tbc_hub[0], (0x11, 0x11, 0x1b, 204));
        assert_eq!(hub_buf[(2, 1)].symbol(), T::VG_ICAP_TL.to_string());
        assert_eq!(hub_buf[(3, 1)].symbol(), T::VG_ICAP_TOP.to_string());
        assert_eq!(hub_buf[(2, 3)].symbol(), T::VG_ICAP_BL.to_string());
        assert_eq!(hub_buf[(2, 1)].bg, Color::Reset);
        // 7th card (idx=6 at mid_y = 20, cap y = 19 & 21) overflowed -> VG_OCAP_*.
        assert_eq!(hub_buf[(2, 19)].symbol(), T::VG_OCAP_TL.to_string());
        assert_eq!(hub_buf[(2, 21)].symbol(), T::VG_OCAP_BL.to_string());
        assert_eq!(hub_buf[(2, 19)].bg, Color::Reset);

        // 5. OSC 21 formatter sets active slots and clears trailing slots when transitioning to opaque.
        let osc_set = format_osc21_transparent_bgs(&[], &tbc_standalone);
        assert_eq!(
            osc_set,
            "\x1b]21;transparent_background_color1=#181825@0.8000\x1b\\"
        );
        let osc_clear = format_osc21_transparent_bgs(&tbc_standalone, &[]);
        assert_eq!(osc_clear, "\x1b]21;transparent_background_color1\x1b\\");
    }
}
