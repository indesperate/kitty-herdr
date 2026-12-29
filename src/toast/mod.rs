use crate::protocol::{BossMessage, ToastAction, ToastMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::{self as T, ANIM_CYCLE, ANIM_INTERVAL};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::io;
use std::time::{Duration, Instant};
const DEFAULT_URGENT_MS: u64 = 10_000;
const DEFAULT_DONE_MS: u64 = 6000;
const HOVER_RESUME_MIN_MS: u64 = 2000;

fn default_duration_ms(state: &str) -> u64 {
    if matches!(state, "blocked" | "error") {
        DEFAULT_URGENT_MS
    } else {
        DEFAULT_DONE_MS
    }
}

#[derive(Debug, Default)]
struct ToastController {
    state: ToastMessage,
    hovered: bool,
    close_hovered: bool,
    close_hit: Option<Rect>,
    pointer_hand: bool,
    dirty: bool,
    deadline: Option<Instant>,
    total_duration: Duration,
    paused_remaining: Option<Duration>,
    anim_frame: usize,
    pressed: Option<(MouseBtn, bool)>,
    outgoing: Vec<ToastAction>,
}

impl ToastController {
    fn new() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    fn take_actions(&mut self) -> Vec<ToastAction> {
        std::mem::take(&mut self.outgoing)
    }

    fn is_close_hit(&self, x: u16, y: u16) -> bool {
        self.close_hit.is_some_and(|r| r.contains((x, y).into()))
    }

    fn remaining_frac(&self, now: Instant) -> Option<f64> {
        let total = self.total_duration.as_secs_f64();
        if let Some(rem) = self.paused_remaining {
            if total <= 0.0 {
                return Some(0.0);
            }
            return Some((rem.as_secs_f64() / total).clamp(0.0, 1.0));
        }
        let dl = self.deadline?;
        if total <= 0.0 {
            return Some(0.0);
        }
        let rem = dl.saturating_duration_since(now).as_secs_f64();
        Some((rem / total).clamp(0.0, 1.0))
    }

    fn is_animating(&self, now: Instant) -> bool {
        if self.hovered {
            return self.paused_remaining.is_some() && T::is_pulsing_state(&self.state.state);
        }
        self.remaining_frac(now).is_some_and(|f| f > 0.0)
    }

    fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % ANIM_CYCLE;
    }

    /// Process a single terminal event at `now`; returns `true` if the toast loop should exit.
    fn handle_event_at(&mut self, ev: TermEvent, now: Instant) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return true,
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => match *msg {
                BossMessage::Toast(new_state) => {
                    let ms = if new_state.duration_ms > 0 {
                        new_state.duration_ms
                    } else {
                        default_duration_ms(&new_state.state)
                    };
                    let total = Duration::from_millis(ms);
                    self.state = new_state;
                    self.total_duration = total;
                    if self.hovered {
                        self.paused_remaining = Some(total);
                        self.deadline = None;
                        self.outgoing.push(ToastAction::ToastHover {
                            hovered: true,
                            remaining_ms: None,
                        });
                    } else {
                        self.deadline = Some(now + total);
                        self.paused_remaining = None;
                    }
                    self.anim_frame = 0;
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    if self.hovered
                        || self.close_hovered
                        || self.deadline.is_some()
                        || self.paused_remaining.is_some()
                    {
                        self.dirty = true;
                    }
                    self.hovered = false;
                    self.close_hovered = false;
                    self.deadline = None;
                    self.paused_remaining = None;
                    self.pointer_hand = false;
                    self.pressed = None;
                }
                _ => {}
            },
            TermEvent::MouseMove { x, y } => {
                let on_close = self.is_close_hit(x, y);
                if !self.hovered {
                    self.hovered = true;
                    self.paused_remaining = self
                        .deadline
                        .take()
                        .map(|dl| dl.saturating_duration_since(now));
                    if self.paused_remaining.is_some() {
                        self.outgoing.push(ToastAction::ToastHover {
                            hovered: true,
                            remaining_ms: None,
                        });
                    }
                    self.dirty = true;
                }
                if self.close_hovered != on_close {
                    self.close_hovered = on_close;
                    self.dirty = true;
                }
                self.pointer_hand = true;
            }
            TermEvent::MouseLeave => {
                if self.hovered || self.close_hovered {
                    self.hovered = false;
                    self.close_hovered = false;
                    self.dirty = true;
                }
                if let Some(rem) = self.paused_remaining.take() {
                    let min_grace = Duration::from_millis(HOVER_RESUME_MIN_MS);
                    let resumed = if self.total_duration > Duration::ZERO {
                        rem.max(min_grace).min(self.total_duration)
                    } else {
                        rem.max(min_grace)
                    };
                    self.deadline = Some(now + resumed);
                    self.outgoing.push(ToastAction::ToastHover {
                        hovered: false,
                        remaining_ms: Some((resumed.as_millis() as u64).max(1)),
                    });
                }
                self.pointer_hand = false;
                self.pressed = None;
            }
            TermEvent::MouseClick { x, y, btn } => match btn {
                MouseBtn::Left | MouseBtn::Right => {
                    self.pressed = Some((btn, self.is_close_hit(x, y)));
                }
                MouseBtn::Middle => {}
            },
            TermEvent::MouseUp { x, y, btn } => {
                if let Some((pressed_btn, pressed_close)) = self.pressed.take()
                    && pressed_btn == btn
                {
                    match btn {
                        MouseBtn::Left => {
                            if pressed_close && self.is_close_hit(x, y) {
                                self.outgoing.push(ToastAction::DismissToast);
                            } else if !self.state.addr.is_empty() {
                                self.outgoing.push(ToastAction::JumpAttention {
                                    addr: self.state.addr.clone(),
                                });
                            }
                        }
                        MouseBtn::Right => {
                            self.outgoing.push(ToastAction::DismissToast);
                        }
                        MouseBtn::Middle => {}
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

fn toast_accent(state: &str, frame: usize) -> (String, Color, Color) {
    let color = match state {
        "blocked" | "error" | "done" => T::state_color(state),
        _ => T::BLUE,
    };
    let (icon, icon_col) = match state {
        "blocked" | "error" => (T::sonar_glyph(state, frame), T::pulse_color(state, frame)),
        "done" => (T::ICON_CHECK.to_owned(), color),
        _ => (T::ICON_BELL.to_owned(), color),
    };
    (icon, color, icon_col)
}

fn toast_card_bg(state: &str, hovered: bool) -> Color {
    if hovered {
        T::mix_rgb(T::TILE_BG, T::CYAN, 0.08)
    } else if state == "blocked" {
        T::mix_rgb(T::TILE_BG, T::YELLOW, 0.05)
    } else if state == "error" {
        T::mix_rgb(T::TILE_BG, T::RED, 0.06)
    } else {
        T::TILE_BG
    }
}

fn build_header_spans(
    state: &ToastMessage,
    total_w: usize,
    accent: Color,
    icon_col: Color,
    icon: &str,
    close_hovered: bool,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    // Right side: status glyph (+ optional `+N` overflow badge) + flush-right `×`.
    let mut right = Vec::new();
    let status_seg = format!("{icon}{}", T::icon_gap(icon));
    if total_w >= 16 {
        right.push(T::span_styled(status_seg, Some(icon_col), None, true));
    }
    if state.extra_count > 0 && total_w >= 26 {
        right.extend(T::badge_pill_spans(
            format!("+{}", state.extra_count),
            accent,
            T::blend(accent, 0.24),
            None,
            true,
        ));
        right.push(Span::raw(" "));
    }
    T::push_card_close_glyph(&mut right, close_hovered);

    let right_w = T::spans_width(&right);
    let left_budget = total_w.saturating_sub(right_w + 1);
    if left_budget == 0 {
        return (Vec::new(), right);
    }

    // Left side: full-color Rex 5:4 capsule first (3 cols, matching Row 1 body indent = 3)
    // followed by `app · session`.
    let mut left = Vec::new();
    let mut used = 0usize;

    let title_clean = collapse_ws(&state.title);
    let (pi, pc) = T::program_icon_for(&state.app, &title_clean);
    let prog_prefix = format!("{pi}{}", T::icon_gap(pi));
    let prog_w = T::display_width(&prog_prefix);
    if prog_w <= left_budget {
        left.push(T::span_styled(prog_prefix, Some(pc), None, false));
        used += prog_w;
    }

    let text_budget = left_budget.saturating_sub(used);
    if text_budget > 0 {
        let (primary, primary_fg) = if !state.app.is_empty() {
            (collapse_ws(&state.app), T::PEACH)
        } else if !title_clean.is_empty() {
            (title_clean, T::TEXT)
        } else if !state.state.is_empty() {
            (state.state.clone(), T::TEXT)
        } else {
            ("attention".to_owned(), T::TEXT)
        };
        let session = collapse_ws(&state.session);
        let sep = " · ";
        let sep_w = 3usize;

        if !session.is_empty() && text_budget > sep_w + 2 {
            let p_w = T::display_width(&primary);
            let s_w = T::display_width(&session);
            if p_w + sep_w + s_w <= text_budget {
                left.push(T::span_styled(primary, Some(primary_fg), None, true));
                left.push(T::span_fg(sep, T::OV0));
                left.extend(T::session_label_spans(&session, s_w, None));
            } else {
                let p_max =
                    (text_budget.saturating_sub(sep_w + 3)).min(p_w.min((text_budget / 2).max(4)));
                let p_fit = T::truncate(&primary, p_max.max(1));
                let p_fit_w = T::display_width(&p_fit);
                let s_budget = text_budget.saturating_sub(p_fit_w + sep_w);
                left.push(T::span_styled(p_fit, Some(primary_fg), None, true));
                if s_budget >= 2 {
                    left.push(T::span_fg(sep, T::OV0));
                    left.extend(T::session_label_spans(&session, s_budget, None));
                }
            }
        } else {
            left.push(T::span_styled(
                T::truncate(&primary, text_budget),
                Some(primary_fg),
                None,
                true,
            ));
        }
    }

    (left, right)
}

fn build_body_spans(state: &ToastMessage, content_w: usize) -> Vec<Span<'static>> {
    if content_w == 0 {
        return Vec::new();
    }
    let kind = collapse_ws(&state.kind);
    let msg = collapse_ws(&state.msg);
    let title = collapse_ws(&state.title);

    let mut spans = Vec::new();
    let mut used = 0usize;

    if !kind.is_empty() {
        let sep = if !msg.is_empty() || !title.is_empty() {
            " · "
        } else {
            ""
        };
        let kind_spans = T::kind_spans(&kind, None);
        let kind_w = T::spans_width(&kind_spans);
        let sep_w = T::display_width(sep);
        if kind_w + sep_w + usize::from(!sep.is_empty()) <= content_w {
            spans.extend(kind_spans);
            if !sep.is_empty() {
                spans.push(T::span_fg(sep, T::SURFACE2));
            }
            used += kind_w + sep_w;
        }
    }

    let rem = content_w.saturating_sub(used);
    if rem == 0 {
        return spans;
    }
    let body = if !msg.is_empty() {
        msg
    } else if !title.is_empty() {
        title
    } else if !kind.is_empty() && used == 0 {
        kind
    } else {
        String::new()
    };
    if !body.is_empty() {
        let (fg, bold) = match state.state.as_str() {
            "blocked" => (T::TEXT, true),
            "error" => (T::RED, true),
            _ => (T::SUB1, false),
        };
        spans.push(T::span_styled(
            T::truncate(&body, rem),
            Some(fg),
            None,
            bold,
        ));
    }
    spans
}

/// Render Option B (native Kitty 1pt rounded float + aligned 2-line content + slim inset capsule footer),
/// painting all normal cells with `Color::Reset` so Kitty's OSC 11 default background seamlessly matches
/// the GPU-rounded padding ring.
fn render_toast(
    buf: &mut Buffer,
    area: Rect,
    state: &ToastMessage,
    hovered: bool,
    close_hovered: bool,
    frame: usize,
    countdown_frac: Option<f64>,
) -> Option<Rect> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    T::clear_rect(buf, area);
    let (icon, accent, icon_col) = toast_accent(&state.state, frame);

    if area.width < 10 || area.height < 2 {
        let fallback = if !state.msg.is_empty() {
            collapse_ws(&state.msg)
        } else if !state.app.is_empty() {
            collapse_ws(&state.app)
        } else {
            collapse_ws(&state.title)
        };
        let text = T::truncate(&fallback, area.width as usize);
        T::render_spans(
            buf,
            area.x,
            area.y,
            area.width,
            vec![T::span_fg(text, T::TEXT)],
            None,
        );
        return None;
    }

    let (r0_left, r0_right) = build_header_spans(
        state,
        area.width as usize,
        accent,
        icon_col,
        &icon,
        close_hovered,
    );
    let right_w = T::spans_width(&r0_right).min(area.width as usize) as u16;
    let left_max = area.width.saturating_sub(right_w);
    T::render_spans(buf, area.x, area.y, left_max, r0_left, None);
    if right_w > 0 {
        T::render_spans(buf, area.right() - right_w, area.y, right_w, r0_right, None);
    }

    let indent = if area.width >= 24 { 3u16 } else { 0u16 };
    let body_w = area.width.saturating_sub(indent);
    let r1_spans = build_body_spans(state, body_w as usize);
    T::render_spans(buf, area.x + indent, area.y + 1, body_w, r1_spans, None);

    if area.height >= 3 {
        let bar_col = if close_hovered {
            T::RED
        } else if hovered {
            T::CYAN
        } else {
            accent
        };
        let bar_spans = T::slim_progress_bar_spans(
            countdown_frac.unwrap_or(0.0),
            area.width as usize,
            bar_col,
            None,
        );
        T::render_spans(buf, area.x, area.y + 2, area.width, bar_spans, None);
    }

    Some(Rect::new(area.right() - 3, area.y, 3, 1))
}

fn next_anim_deadline(deadline: Instant, wake: Instant) -> Instant {
    let next = deadline + ANIM_INTERVAL;
    if next > wake {
        next
    } else {
        wake + ANIM_INTERVAL
    }
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = ToastController::new();
    let mut next_anim: Option<Instant> = None;

    host.emit_action(&ToastAction::ToastReady)?;

    loop {
        if ctrl.dirty {
            let now = Instant::now();
            let countdown = ctrl.remaining_frac(now);
            host.set_default_bg(toast_card_bg(&ctrl.state.state, ctrl.hovered))?;
            host.draw_frame(|f| {
                let area = f.area();
                ctrl.close_hit = render_toast(
                    f.buffer_mut(),
                    area,
                    &ctrl.state,
                    ctrl.hovered,
                    ctrl.close_hovered,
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
                next_anim = Some(next_anim_deadline(deadline, wake));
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
        let mut s = String::new();
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s
    }

    fn sample_toast(state: &str) -> ToastMessage {
        ToastMessage {
            addr: "vps/t7".into(),
            state: state.into(),
            kind: "permission".into(),
            app: "claude".into(),
            session: "vps:dev".into(),
            title: "Need approval".into(),
            msg: "Run cargo test --all-targets?".into(),
            extra_count: 2,
            duration_ms: 0,
        }
    }

    #[test]
    fn renders_option_b_native_border_card_with_aligned_body_and_slim_capsule_footer() {
        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        let msg = sample_toast("blocked");
        let close_hit = render_toast(&mut buf, area, &msg, false, false, 6, Some(0.5));
        assert_eq!(close_hit, Some(Rect::new(43, 0, 3, 1)));

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        let r2 = row_text(&buf, 2);

        // Row 0: Rex capsule leads (col 0..3), then `claude · vps:dev`, right status sonar + `+2` + flush right `×`.
        assert!(
            r0.starts_with(T::program_icon("claude").0.trim()),
            "row0 should lead with Rex program capsule: {r0:?}"
        );
        assert!(r0.contains("claude · vps:dev"), "row0 missing `app · session`: {r0:?}");
        let sonar_pos = r0
            .find(T::sonar_char("blocked", 6))
            .expect("row0 missing right-side sonar");
        let app_pos = r0.find("claude").expect("row0 missing app");
        let plus_pos = r0.find("+2").expect("row0 missing +2 badge");
        assert!(
            app_pos < sonar_pos && sonar_pos < plus_pos,
            "status glyph should sit on the right before +2: {r0:?}"
        );
        assert_eq!(buf[(3, 0)].symbol(), "c", "app must start at col 3 (matching Row 1 indent)");
        assert_eq!(buf[(45, 0)].symbol(), "×");
        assert_eq!(buf[(45, 0)].fg, T::OV1);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);

        let vps_col = (0..area.width)
            .find(|&x| {
                buf[(x, 0)].symbol() == "v"
                    && x + 2 < area.width
                    && buf[(x + 1, 0)].symbol() == "p"
                    && buf[(x + 2, 0)].symbol() == "s"
            })
            .expect("vps host cell");
        assert_eq!(buf[(vps_col, 0)].fg, T::MAUVE);

        // Row 1: aligned under col 3 (indented past 3-cell status icon slot) on Color::Reset.
        assert!(
            r1.starts_with("   "),
            "row1 should align under col 3: {r1:?}"
        );
        assert!(r1.contains("permission"), "row1 missing kind: {r1:?}");
        assert!(r1.contains("Run cargo"), "row1 missing msg: {r1:?}");
        assert_eq!(buf[(3, 1)].bg, Color::Reset);

        // Row 2: full-width slim inset capsule bar (50% filled) on Color::Reset.
        assert!(
            r2.starts_with(T::VG_SLIM_PROG_L_FULL) && r2.ends_with(T::VG_SLIM_PROG_R_EMPTY),
            "row2 slim capsule bar: {r2:?}"
        );
        assert_eq!(buf[(0, 2)].fg, T::YELLOW);
        assert_eq!(buf[(0, 2)].bg, Color::Reset);
        assert_eq!(
            buf[(1, 2)].symbol(),
            char::from_u32(T::VG_SLIM_PROG_MID_BASE + 8)
                .unwrap()
                .to_string(),
            "left half of 50% slim bar should be full"
        );
        assert_eq!(
            buf[(area.width - 2, 2)].symbol(),
            char::from_u32(T::VG_SLIM_PROG_MID_BASE)
                .unwrap()
                .to_string(),
            "right half of 50% slim bar should be empty track"
        );

        // Hover highlights slim bar in CYAN; close-hover highlights both × and slim bar in RED.
        let mut hover_buf = Buffer::empty(area);
        render_toast(&mut hover_buf, area, &msg, true, false, 6, Some(0.5));
        assert_eq!(hover_buf[(0, 2)].fg, T::CYAN);
        assert_eq!(hover_buf[(45, 0)].fg, T::OV1);

        let mut close_buf = Buffer::empty(area);
        render_toast(&mut close_buf, area, &msg, true, true, 6, Some(0.5));
        assert_eq!(close_buf[(0, 2)].fg, T::RED);
        assert_eq!(close_buf[(45, 0)].fg, T::RED);
    }

    #[test]
    fn renders_error_and_done_colors_title_fallback_and_narrow_widths_without_panicking() {
        let area = Rect::new(0, 0, 46, 3);
        for (state, expected) in [("error", T::RED), ("done", T::GREEN)] {
            let mut buf = Buffer::empty(area);
            let mut msg = sample_toast(state);
            msg.kind.clear();
            msg.msg.clear();
            msg.extra_count = 0;
            render_toast(&mut buf, area, &msg, false, false, 0, Some(1.0));
            assert_eq!(buf[(0, 2)].fg, expected);
            let r1 = row_text(&buf, 1);
            assert!(
                r1.contains("Need approval"),
                "fallback title missing: {r1:?}"
            );
            assert!(!row_text(&buf, 0).contains('+'));
        }

        // Verify calm card_bg tints stay distinct and grounded on TILE_BG.
        assert_eq!(toast_card_bg("done", false), T::TILE_BG);
        assert_ne!(toast_card_bg("done", true), T::TILE_BG);
        assert_ne!(toast_card_bg("blocked", false), T::TILE_BG);
        assert_ne!(toast_card_bg("error", false), T::TILE_BG);

        let msg = sample_toast("blocked");
        for (w, h) in [(0, 0), (1, 1), (4, 2), (8, 3), (18, 3), (24, 2), (46, 3)] {
            let small = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(small);
            render_toast(&mut buf, small, &msg, false, false, 0, Some(0.75));
            render_toast(&mut buf, small, &msg, true, true, 0, None);
        }
    }

    #[test]
    fn handles_toast_hover_pause_resume_grace_close_click_and_hidden() {
        let t0 = Instant::now();
        let mut ctrl = ToastController::new();
        assert!(!ctrl.is_animating(t0), "hidden toast must idle at 0 FPS");

        // Urgent blocked toast defaults to 10.0s (10_000 ms).
        assert!(!ctrl.handle_event_at(
            TermEvent::Boss(Box::new(BossMessage::Toast(sample_toast("blocked")))),
            t0,
        ));
        assert!(ctrl.dirty);
        assert!(ctrl.is_animating(t0));
        assert!((ctrl.remaining_frac(t0).unwrap() - 1.0).abs() < 1e-6);
        assert!((ctrl.remaining_frac(t0 + Duration::from_secs(5)).unwrap() - 0.5).abs() < 1e-6);
        assert!(!ctrl.is_animating(t0 + Duration::from_secs(10)));

        // Drift-free 30 FPS deadline advances from previous deadline on normal wakeup jitter,
        // and resets cleanly if wake stalled past a full tick.
        assert_eq!(
            next_anim_deadline(t0, t0 + Duration::from_millis(4)),
            t0 + ANIM_INTERVAL
        );
        assert_eq!(
            next_anim_deadline(t0, t0 + ANIM_INTERVAL + Duration::from_millis(5)),
            t0 + ANIM_INTERVAL + Duration::from_millis(5) + ANIM_INTERVAL
        );

        // Done toast defaults to 6.0s (6_000 ms) at the same unified 30 FPS cadence.
        assert!(!ctrl.handle_event_at(
            TermEvent::Boss(Box::new(BossMessage::Toast(sample_toast("done")))),
            t0,
        ));
        assert!(ctrl.is_animating(t0));
        assert!((ctrl.remaining_frac(t0 + Duration::from_secs(3)).unwrap() - 0.5).abs() < 1e-6);

        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        ctrl.close_hit = render_toast(&mut buf, area, &ctrl.state, false, false, 0, Some(1.0));
        ctrl.dirty = false;

        // Hovering near expiry (5.5s into 6.0s -> 500ms left) freezes countdown and notifies Python.
        let t_hover = t0 + Duration::from_millis(5500);
        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 5, y: 1 }, t_hover));
        assert!(ctrl.hovered);
        assert!(ctrl.pointer_hand);
        assert!(ctrl.dirty);
        assert_eq!(
            ctrl.take_actions(),
            vec![ToastAction::ToastHover {
                hovered: true,
                remaining_ms: None,
            }]
        );
        let frozen_frac = ctrl
            .remaining_frac(t_hover + Duration::from_secs(10))
            .unwrap();
        assert!(
            (frozen_frac - (0.5 / 6.0)).abs() < 1e-5,
            "countdown must stay frozen while hovered: {frozen_frac}"
        );
        assert!(
            !ctrl.is_animating(t_hover + Duration::from_secs(1)),
            "hovered done toast has frozen countdown and static icon -> 0 FPS"
        );

        // Leaving after long hover resumes with at least 2.0s (2000ms) grace.
        let t_leave = t_hover + Duration::from_secs(8);
        assert!(!ctrl.handle_event_at(TermEvent::MouseLeave, t_leave));
        assert_eq!(
            ctrl.take_actions(),
            vec![ToastAction::ToastHover {
                hovered: false,
                remaining_ms: Some(2000),
            }]
        );
        assert!(
            (ctrl.remaining_frac(t_leave).unwrap() - (2.0 / 6.0)).abs() < 1e-5,
            "resumed fraction should reflect 2.0s grace"
        );

        // Left-clicking card body jumps to attention pane on release.
        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 5, y: 1 }, t_leave));
        let _ = ctrl.take_actions();
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 5,
                y: 1,
                btn: MouseBtn::Left,
            },
            t_leave,
        ));
        assert!(
            ctrl.take_actions().is_empty(),
            "press alone must not jump while X11 pointer grab is active"
        );
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 5,
                y: 1,
                btn: MouseBtn::Left,
            },
            t_leave,
        ));
        assert_eq!(
            ctrl.take_actions(),
            vec![ToastAction::JumpAttention {
                addr: "vps/t7".into()
            }]
        );

        // Left-clicking top-right `×` (x=45, y=0) dismisses instead of jumping.
        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 45, y: 0 }, t_leave));
        assert!(ctrl.close_hovered);
        let _ = ctrl.take_actions();
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 45,
                y: 0,
                btn: MouseBtn::Left,
            },
            t_leave,
        ));
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 45,
                y: 0,
                btn: MouseBtn::Left,
            },
            t_leave,
        ));
        assert_eq!(ctrl.take_actions(), vec![ToastAction::DismissToast]);

        // Right-clicking anywhere dismisses.
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 5,
                y: 2,
                btn: MouseBtn::Right,
            },
            t_leave,
        ));
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 5,
                y: 2,
                btn: MouseBtn::Right,
            },
            t_leave,
        ));
        assert_eq!(ctrl.take_actions(), vec![ToastAction::DismissToast]);

        // Hidden clears hover, timer, and stops animation.
        assert!(!ctrl.handle_event_at(TermEvent::Boss(Box::new(BossMessage::Hidden)), t_leave));
        assert!(!ctrl.hovered);
        assert!(!ctrl.close_hovered);
        assert!(!ctrl.pointer_hand);
        assert!(!ctrl.is_animating(t_leave));

        assert!(ctrl.handle_event_at(TermEvent::Quit, t_leave));
    }
}
