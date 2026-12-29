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

    fn cell_aspect_ratio(self) -> f64 {
        if self.width_px >= self.cols
            && self.height_px >= self.rows
            && self.cols > 0
            && self.rows > 0
        {
            let cw = f64::from(self.width_px) / f64::from(self.cols);
            let ch = f64::from(self.height_px) / f64::from(self.rows);
            (cw / ch).clamp(0.34, 0.72)
        } else {
            0.50
        }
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

    fn set_geom(&mut self, geom: ScreenGeom) {
        self.performer.geom = geom;
    }

    fn replay_sgr_buf(&mut self, tail: Option<u8>) {
        self.parser.advance(&mut self.performer, b"\x1b[<");
        self.parser.advance(&mut self.performer, &self.sgr_buf);
        if let Some(b) = tail {
            self.parser.advance(&mut self.performer, &[b]);
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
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

    fn poll_esc_timeout(&mut self) -> Option<Duration> {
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

    fn drain_events(&mut self) -> impl Iterator<Item = TermEvent> + '_ {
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
    registered_rex_vb_w: u32,
}

impl TuiHost {
    pub fn enter(kitty_keyboard: bool) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let geom = ScreenGeom::query();
        let aspect = geom.cell_aspect_ratio();
        let mut out = io::stdout();
        // Alternate screen, disable autowrap, hide cursor, bracketed paste, SGR pixel + full mouse.
        out.write_all(b"\x1b[?1049h\x1b[?7l\x1b[?25l\x1b[?2004h\x1b[?1016h\x1b[?1003h\x1b[2J")?;
        if kitty_keyboard {
            // Disambiguate escape codes (1) + report alternate keys (4).
            out.write_all(b"\x1b[>5u")?;
        }
        out.write_all(crate::theme::vg_ui_glyph_registrations_for_aspect(aspect).as_bytes())?;
        out.flush()?;

        let backend = CrosstermBackend::new(out);
        let terminal = Terminal::new(backend)?;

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
            registered_rex_vb_w: crate::icons::rex_static_vb_w(aspect),
        })
    }

    pub fn emit_action<T: Serialize>(&mut self, payload: &T) -> io::Result<()> {
        let osc = encode_hub_osc(payload);
        let mut out = io::stdout().lock();
        out.write_all(osc.as_bytes())?;
        out.flush()
    }

    pub fn cell_aspect_ratio(&self) -> f64 {
        self.geom.cell_aspect_ratio()
    }

    /// Write raw terminal control sequences (e.g. dynamic `25a1` glyph registrations)
    /// ahead of the next frame draw.
    pub fn write_raw(&mut self, data: &str) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let backend = self.terminal.backend_mut();
        backend.write_all(data.as_bytes())?;
        backend.flush()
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
        self.terminal.backend_mut().write_all(b"\x1b[?2026h")?;
        self.terminal.draw(|frame| {
            if let Some((cx, cy)) = f(frame) {
                has_cursor = true;
                frame.set_cursor_position((cx, cy));
            }
        })?;
        let backend = self.terminal.backend_mut();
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
            let aspect = self.geom.cell_aspect_ratio();
            let next_vb_w = crate::icons::rex_static_vb_w(aspect);
            if next_vb_w != self.registered_rex_vb_w {
                self.registered_rex_vb_w = next_vb_w;
                let apc = crate::icons::vg_rex_capsule_registrations_for_aspect(aspect);
                let _ = self.write_raw(&apc);
            }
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

        Ok(out)
    }
}

impl Drop for TuiHost {
    fn drop(&mut self) {
        let mut w = io::stdout().lock();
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
}
