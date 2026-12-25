use crate::protocol::{BossMessage, TransferAction, TransferMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::{self as T, ANIM_CYCLE, ANIM_INTERVAL};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::io;
use std::time::{Duration, Instant};

const DEFAULT_DONE_MS: u64 = 1200;
const DEFAULT_CANCELLED_MS: u64 = 1000;
const DEFAULT_ERROR_MS: u64 = 4000;

pub fn is_active_phase(phase: &str) -> bool {
    matches!(phase, "uploading" | "finalizing")
}

fn default_duration_ms(phase: &str) -> u64 {
    match phase {
        "error" => DEFAULT_ERROR_MS,
        "cancelled" => DEFAULT_CANCELLED_MS,
        _ => DEFAULT_DONE_MS,
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1}G", b / GIB)
    } else if b >= 100.0 * MIB {
        format!("{:.0}M", b / MIB)
    } else if b >= MIB {
        format!("{:.1}M", b / MIB)
    } else if b >= 10.0 * KIB {
        format!("{:.0}K", b / KIB)
    } else if b >= KIB {
        format!("{:.1}K", b / KIB)
    } else {
        format!("{bytes}B")
    }
}

fn format_eta(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn transfer_percent(state: &TransferMessage) -> Option<i64> {
    match state.phase.as_str() {
        "done" => Some(100),
        "finalizing" => Some(99),
        "uploading" => {
            if state.bytes_total == 0 {
                return None;
            }
            let ratio = state.bytes_sent.min(state.bytes_total) as f64 / state.bytes_total as f64;
            Some(((ratio * 100.0).round() as i64).clamp(0, 99))
        }
        _ => None,
    }
}

fn truncate_left_path(path: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if T::display_width(path) <= max_w {
        return path.to_owned();
    }
    if max_w <= 1 {
        return "…".to_owned();
    }
    let budget = max_w - 1;
    let mut kept = Vec::new();
    let mut used = 0usize;
    for ch in path.chars().rev() {
        let w = T::display_width(&ch.to_string());
        if used + w > budget {
            break;
        }
        used += w;
        kept.push(ch);
    }
    kept.reverse();
    let mut out = String::with_capacity(kept.len() + 3);
    out.push('…');
    for ch in kept {
        out.push(ch);
    }
    out
}

#[derive(Debug, Default)]
pub struct TransferController {
    pub state: TransferMessage,
    pub hovered: bool,
    pub cancel_hovered: bool,
    pub pointer_hand: bool,
    pub cancel_range: Option<(u16, u16)>,
    pub dirty: bool,
    pub settled_at: Option<Instant>,
    pub duration: Duration,
    pub anim_frame: usize,
    pressed: Option<(MouseBtn, bool)>,
    outgoing: Vec<TransferAction>,
}

impl TransferController {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    pub fn take_actions(&mut self) -> Vec<TransferAction> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn remaining_frac(&self, now: Instant) -> Option<f64> {
        let settled = self.settled_at?;
        let total = self.duration.as_secs_f64();
        if total <= 0.0 {
            return Some(0.0);
        }
        let elapsed = now.saturating_duration_since(settled).as_secs_f64();
        Some((1.0 - elapsed / total).clamp(0.0, 1.0))
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        is_active_phase(&self.state.phase) || self.remaining_frac(now).is_some_and(|f| f > 0.0)
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % ANIM_CYCLE;
    }

    fn is_cancel_hit(&self, x: u16, y: u16) -> bool {
        y == 0
            && self
                .cancel_range
                .is_some_and(|(x0, x1)| x >= x0 && x < x1)
    }

    /// Process a single terminal event at `now`; returns `true` if the loop should exit.
    pub fn handle_event_at(&mut self, ev: TermEvent, now: Instant) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return true,
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => match *msg {
                BossMessage::Transfer(new_state) => {
                    let active = is_active_phase(&new_state.phase);
                    let was_active = is_active_phase(&self.state.phase);
                    let ms = if new_state.duration_ms > 0 {
                        new_state.duration_ms
                    } else {
                        default_duration_ms(&new_state.phase)
                    };
                    self.state = new_state;
                    if active {
                        self.settled_at = None;
                        self.duration = Duration::ZERO;
                        if !was_active {
                            self.anim_frame = 0;
                        }
                    } else if !self.state.phase.is_empty() {
                        self.settled_at = Some(now);
                        self.duration = Duration::from_millis(ms);
                    } else {
                        self.settled_at = None;
                        self.duration = Duration::ZERO;
                    }
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    if self.hovered || self.settled_at.is_some() || !self.state.phase.is_empty() {
                        self.dirty = true;
                    }
                    self.state.phase.clear();
                    self.hovered = false;
                    self.cancel_hovered = false;
                    self.settled_at = None;
                    self.pointer_hand = false;
                    self.pressed = None;
                }
                _ => {}
            },
            TermEvent::MouseMove { x, y } => {
                let on_cancel = self.is_cancel_hit(x, y);
                if !self.hovered || self.cancel_hovered != on_cancel {
                    self.hovered = true;
                    self.cancel_hovered = on_cancel;
                    self.dirty = true;
                }
                self.pointer_hand = on_cancel || !is_active_phase(&self.state.phase);
            }
            TermEvent::MouseLeave => {
                if self.hovered || self.cancel_hovered {
                    self.hovered = false;
                    self.cancel_hovered = false;
                    self.dirty = true;
                }
                self.pointer_hand = false;
                self.pressed = None;
            }
            TermEvent::MouseClick { x, y, btn } => match btn {
                MouseBtn::Left | MouseBtn::Right => {
                    self.pressed = Some((btn, self.is_cancel_hit(x, y)));
                }
                MouseBtn::Middle => {}
            },
            TermEvent::MouseUp { x, y, btn } => {
                if let Some((pressed_btn, pressed_cancel)) = self.pressed.take()
                    && pressed_btn == btn
                {
                    let req_id = self.state.req_id;
                    let on_cancel = pressed_cancel && self.is_cancel_hit(x, y);
                    let trigger = match btn {
                        MouseBtn::Right => true,
                        MouseBtn::Left => on_cancel || !is_active_phase(&self.state.phase),
                        MouseBtn::Middle => false,
                    };
                    if trigger && req_id != 0 {
                        if is_active_phase(&self.state.phase) {
                            self.outgoing.push(TransferAction::CancelTransfer { req_id });
                        } else {
                            self.outgoing
                                .push(TransferAction::DismissTransfer { req_id });
                        }
                    }
                }
            }
            TermEvent::Key(_)
            | TermEvent::Text { .. }
            | TermEvent::MouseDrag { .. }
            | TermEvent::MouseWheel { .. } => {}
        }
        false
    }
}

fn phase_visuals(phase: &str, frame: usize) -> (String, Color, Color) {
    match phase {
        "done" => (T::ICON_CHECK.to_owned(), T::GREEN, T::GREEN),
        "error" | "cancelled" => (T::ICON_ERR.to_owned(), T::RED, T::RED),
        _ => (T::spinner_glyph(frame), T::BLUE, T::BLUE),
    }
}

fn build_header_spans(
    state: &TransferMessage,
    inner_w: usize,
    icon: &str,
    icon_col: Color,
    cancel_hovered: bool,
) -> (Vec<Span<'static>>, Vec<Span<'static>>, bool) {
    let route_tag = match state.route.as_str() {
        "ssh" => Some(("SSH", T::CYAN)),
        "hc" => Some(("hc", T::MAUVE)),
        _ => None,
    };

    let mut right = Vec::new();
    if let Some((tag, col)) = route_tag
        && inner_w >= 28
    {
        right.push(T::span_styled(tag.to_owned(), Some(col), None, false));
        right.push(Span::raw(" "));
    }
    let x_col = if cancel_hovered { T::RED } else { T::SUB0 };
    right.push(T::span_styled("×".to_owned(), Some(x_col), None, cancel_hovered));
    let right_w = T::spans_width(&right);
    let right_reserve = right_w + 4;
    let left_budget = inner_w.saturating_sub(3 + right_reserve);
    if left_budget == 0 {
        return (Vec::new(), right, true);
    }

    let mut left = Vec::new();
    let icon_prefix = format!("{icon}{}", T::icon_gap(icon));
    let icon_w = T::display_width(&icon_prefix);
    let mut used = 0usize;
    if icon_w <= left_budget {
        left.push(T::span_styled(icon_prefix, Some(icon_col), None, true));
        used += icon_w;
    }

    let suffix = if state.files_total > 1 && is_active_phase(&state.phase) {
        let cur = state.files_done.saturating_add(1).min(state.files_total);
        format!(" ({cur}/{})", state.files_total)
    } else {
        String::new()
    };
    let suffix_w = T::display_width(&suffix);

    let text_budget = left_budget.saturating_sub(used);
    if text_budget > 0 {
        let raw_label = collapse_ws(&state.label);
        let label = if raw_label.is_empty() {
            "transfer".to_owned()
        } else {
            raw_label
        };
        if !suffix.is_empty() && text_budget > suffix_w + 4 {
            let name_budget = text_budget - suffix_w;
            left.push(T::span_styled(
                T::truncate(&label, name_budget),
                Some(T::TEXT),
                None,
                true,
            ));
            left.push(T::span_fg(suffix, T::SUB0));
        } else {
            left.push(T::span_styled(
                T::truncate(&label, text_budget),
                Some(T::TEXT),
                None,
                true,
            ));
        }
    }

    let has_right = inner_w >= (2 + T::spans_width(&left) + 1) + right_w + 3;
    (left, right, has_right)
}

fn build_active_stats(state: &TransferMessage, max_w: usize) -> String {
    if state.phase == "finalizing" {
        return if max_w >= 15 {
            "99% · finalizing".to_owned()
        } else if max_w >= 10 {
            "finalizing".to_owned()
        } else {
            "99%".to_owned()
        };
    }
    let Some(pct) = transfer_percent(state) else {
        return if state.bytes_sent > 0 {
            format_bytes(state.bytes_sent)
        } else {
            "sending…".to_owned()
        };
    };
    let mut parts = vec![format!("{pct}%")];
    if state.speed_bps > 0 {
        let speed = format!("{}/s", format_bytes(state.speed_bps));
        let rem = state.bytes_total.saturating_sub(state.bytes_sent);
        let eta_secs = rem.div_ceil(state.speed_bps);
        let full = format!("{pct}% · {speed} · {}", format_eta(eta_secs));
        if T::display_width(&full) <= max_w {
            return full;
        }
        let mid = format!("{pct}% · {speed}");
        if T::display_width(&mid) <= max_w {
            return mid;
        }
    } else if state.bytes_total > 0 {
        let sized = format!(
            "{}/{} · {pct}%",
            format_bytes(state.bytes_sent.min(state.bytes_total)),
            format_bytes(state.bytes_total)
        );
        if T::display_width(&sized) <= max_w {
            return sized;
        }
    }
    parts.pop().unwrap_or_default()
}

fn build_body_spans(
    state: &TransferMessage,
    content_w: usize,
    inner_bg: Option<Color>,
    frame: usize,
) -> Vec<Span<'static>> {
    if content_w == 0 {
        return Vec::new();
    }
    match state.phase.as_str() {
        "done" => {
            let msg = collapse_ws(&state.message);
            let mut spans = vec![T::span_styled("→ ".to_owned(), Some(T::GREEN), inner_bg, true)];
            let rem = content_w.saturating_sub(2);
            let body = if !msg.is_empty() {
                truncate_left_path(&msg, rem)
            } else if state.bytes_total > 0 {
                T::truncate(&format!("{} · pasted", format_bytes(state.bytes_total)), rem)
            } else {
                T::truncate("pasted", rem)
            };
            spans.push(T::span_styled(body, Some(T::TEXT), inner_bg, false));
            spans
        }
        "cancelled" => {
            let msg = collapse_ws(&state.message);
            let text = if msg.is_empty() {
                "Cancelled · partial cleaned"
            } else {
                msg.as_str()
            };
            vec![T::span_styled(
                T::truncate(text, content_w),
                Some(T::RED),
                inner_bg,
                false,
            )]
        }
        "error" => {
            let msg = collapse_ws(&state.message);
            let text = if msg.is_empty() {
                "Upload failed"
            } else {
                msg.as_str()
            };
            vec![T::span_styled(
                T::truncate(text, content_w),
                Some(T::RED),
                inner_bg,
                false,
            )]
        }
        _ => {
            let bar_bg = inner_bg.unwrap_or(Color::Reset);
            if let Some(pct) = transfer_percent(state) {
                let stats_budget = content_w.saturating_sub(8);
                let stats = build_active_stats(state, stats_budget);
                let stats_w = T::display_width(&stats);
                let bar_w = content_w.saturating_sub(stats_w + 1);
                let mut spans = Vec::new();
                if bar_w >= 4 {
                    spans.extend(T::progress_bar_spans(
                        pct,
                        bar_w.min(20),
                        T::BLUE,
                        bar_bg,
                        frame,
                        true,
                    ));
                    let pad = content_w.saturating_sub(T::spans_width(&spans) + stats_w);
                    if pad > 0 {
                        spans.push(T::span_styled(" ".repeat(pad), None, inner_bg, false));
                    }
                }
                spans.push(T::span_styled(stats, Some(T::SUB1), inner_bg, false));
                spans
            } else {
                let dest = collapse_ws(&state.dest);
                let text = if !dest.is_empty() {
                    format!("→ {}", truncate_left_path(&dest, content_w.saturating_sub(2)))
                } else {
                    "Uploading…".to_owned()
                };
                vec![T::span_styled(
                    T::truncate(&text, content_w),
                    Some(T::SUB1),
                    inner_bg,
                    false,
                )]
            }
        }
    }
}

/// Render the 3-row floating transfer glass card and return the Row-0 clickable `×` range.
pub fn render_transfer(
    buf: &mut Buffer,
    area: Rect,
    state: &TransferMessage,
    hovered: bool,
    cancel_hovered: bool,
    frame: usize,
    countdown_frac: Option<f64>,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let (icon, accent, icon_col) = phase_visuals(&state.phase, frame);

    if area.width < 10 || area.height < 3 {
        let pct = transfer_percent(state)
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| collapse_ws(&state.label));
        let text = T::truncate(&pct, area.width as usize);
        T::render_spans(
            buf,
            area.x,
            area.y,
            area.width,
            vec![T::span_fg(text, accent)],
            None,
        );
        return None;
    }

    let border_col = if cancel_hovered {
        T::RED
    } else if hovered {
        T::CYAN
    } else {
        accent
    };
    let inner_bg = hovered.then(|| T::blend(accent, 0.14));
    let inner_w = area.width.saturating_sub(2) as usize;
    let (header_left, header_right, has_right) =
        build_header_spans(state, inner_w, &icon, icon_col, cancel_hovered);

    let bar_frac = if is_active_phase(&state.phase) {
        None
    } else {
        countdown_frac
    };
    T::draw_glass_frame_with_countdown(
        buf,
        area,
        border_col,
        header_left,
        header_right,
        inner_bg,
        bar_frac,
    );

    let content_x = area.x + 2;
    let content_w = area.width.saturating_sub(4);
    let body_y = area.y + 1;
    let body_spans = build_body_spans(state, content_w as usize, inner_bg, frame);
    T::render_spans(buf, content_x, body_y, content_w, body_spans, inner_bg);

    has_right.then(|| {
        // `×` is the last cell of `header_right`, placed at `area.right() - 4`.
        let x0 = area.right().saturating_sub(5);
        let x1 = area.right().saturating_sub(2);
        (x0, x1)
    })
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = TransferController::new();
    let mut next_anim: Option<Instant> = None;

    host.emit_action(&TransferAction::TransferReady)?;

    loop {
        if ctrl.dirty {
            let now = Instant::now();
            let countdown = ctrl.remaining_frac(now);
            host.draw_frame(|f| {
                let area = f.area();
                ctrl.cancel_range = render_transfer(
                    f.buffer_mut(),
                    area,
                    &ctrl.state,
                    ctrl.hovered,
                    ctrl.cancel_hovered,
                    ctrl.anim_frame,
                    countdown,
                );
                None
            })?;
            ctrl.dirty = false;
        }

        let now = Instant::now();
        if ctrl.is_animating(now) {
            if next_anim.is_none() {
                next_anim = Some(now + ANIM_INTERVAL);
            }
        } else {
            next_anim = None;
        }
        let timeout = next_anim.map(|deadline| deadline.saturating_duration_since(now));
        let events = host.poll_events(timeout)?;

        let wake = Instant::now();
        if let Some(deadline) = next_anim
            && wake >= deadline
        {
            ctrl.advance_anim();
            ctrl.dirty = true;
            if ctrl.is_animating(wake) {
                next_anim = Some(wake + ANIM_INTERVAL);
            } else {
                next_anim = None;
            }
        }

        for ev in events {
            let quit = ctrl.handle_event_at(ev, wake);
            host.set_pointer_hand(ctrl.pointer_hand)?;
            for act in ctrl.take_actions() {
                host.emit_action(&act)?;
            }
            if quit {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect()
    }

    fn sample_uploading() -> TransferMessage {
        TransferMessage {
            req_id: 42,
            phase: "uploading".into(),
            label: "dataset.tar.gz".into(),
            route: "ssh".into(),
            dest: "/home/user/work/api".into(),
            bytes_sent: 120 * 1024 * 1024,
            bytes_total: 240 * 1024 * 1024,
            speed_bps: 48 * 1024 * 1024,
            files_done: 0,
            files_total: 1,
            message: String::new(),
            duration_ms: 0,
        }
    }

    #[test]
    fn renders_uploading_done_error_and_narrow_widths_cleanly() {
        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        let msg = sample_uploading();
        let cancel = render_transfer(&mut buf, area, &msg, false, false, 4, None);
        assert!(cancel.is_some());

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        assert!(r0.contains("dataset.tar.gz"), "row0: {r0:?}");
        assert!(r0.contains("SSH"), "row0: {r0:?}");
        assert!(r0.contains('×'), "row0: {r0:?}");
        assert!(r1.contains("50%"), "row1: {r1:?}");
        assert!(r1.contains("48.0M/s"), "row1: {r1:?}");
        assert_eq!(buf[(0, 0)].fg, T::BLUE);
        assert_eq!(buf[(1, 1)].bg, Color::Reset);

        // Done renders green check, destination path, and bottom hairline countdown.
        let mut done_msg = msg.clone();
        done_msg.phase = "done".into();
        done_msg.message = "/home/user/work/api/dataset.tar.gz".into();
        let mut done_buf = Buffer::empty(area);
        render_transfer(&mut done_buf, area, &done_msg, false, false, 0, Some(0.5));
        assert_eq!(done_buf[(0, 0)].fg, T::GREEN);
        assert!(row_text(&done_buf, 1).contains("dataset.tar.gz"));
        assert_eq!(
            done_buf[(1, 2)].symbol(),
            char::from_u32(T::VG_TOAST_BAR_BASE + 8)
                .unwrap()
                .to_string()
        );

        // Narrow widths never panic.
        for (w, h) in [(0, 0), (4, 1), (10, 3), (20, 3), (30, 3), (46, 3)] {
            let small = Rect::new(0, 0, w, h);
            let mut b = Buffer::empty(small);
            render_transfer(&mut b, small, &msg, true, true, 2, Some(0.5));
        }
    }

    #[test]
    fn handles_cancel_dismiss_hover_and_zero_idle_fps() {
        let t0 = Instant::now();
        let mut ctrl = TransferController::new();
        assert!(!ctrl.is_animating(t0), "empty transfer idles at 0 FPS");

        assert!(!ctrl.handle_event_at(
            TermEvent::Boss(Box::new(BossMessage::Transfer(sample_uploading()))),
            t0,
        ));
        assert!(ctrl.is_animating(t0));

        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        ctrl.cancel_range = render_transfer(&mut buf, area, &ctrl.state, false, false, 0, None);
        let (cx0, _cx1) = ctrl.cancel_range.unwrap();

        // Clicking body while uploading does NOT cancel accidentally; clicking `×` DOES.
        ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 4,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 4,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert!(ctrl.take_actions().is_empty());

        // Left-click `×` cancels.
        ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: cx0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: cx0 + 1,
                y: 0,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::CancelTransfer { req_id: 42 }]
        );

        // Right-click anywhere while uploading cancels.
        ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 10,
                y: 1,
                btn: MouseBtn::Right,
            },
            t0,
        );
        ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 10,
                y: 1,
                btn: MouseBtn::Right,
            },
            t0,
        );
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::CancelTransfer { req_id: 42 }]
        );

        // Transition to done -> left-click anywhere dismisses, and animation stops after duration.
        let mut done = sample_uploading();
        done.phase = "done".into();
        done.duration_ms = 1200;
        ctrl.handle_event_at(TermEvent::Boss(Box::new(BossMessage::Transfer(done))), t0);
        assert!(ctrl.is_animating(t0));
        assert!(!ctrl.is_animating(t0 + Duration::from_millis(1300)));

        ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 10,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        );
        ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 10,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        );
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::DismissTransfer { req_id: 42 }]
        );

        ctrl.handle_event_at(TermEvent::Boss(Box::new(BossMessage::Hidden)), t0);
        assert!(!ctrl.is_animating(t0));
    }
}
