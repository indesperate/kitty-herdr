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

struct Row1Spec<'a> {
    total_w: usize,
    accent: Color,
    ring_col: Color,
    icon_col: Color,
    icon: &'a str,
    countdown_frac: Option<f64>,
    close_hovered: bool,
    card_bg: Color,
}

fn build_row1_spans(
    state: &ToastMessage,
    spec: Row1Spec<'_>,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let Row1Spec {
        total_w,
        accent,
        ring_col,
        icon_col,
        icon,
        countdown_frac,
        close_hovered,
        card_bg,
    } = spec;
    let mut right = Vec::new();
    if state.extra_count > 0 && total_w >= 23 {
        right.extend(T::badge_pill_spans(
            format!("+{}", state.extra_count),
            accent,
            T::blend(accent, 0.24),
            Some(card_bg),
            true,
        ));
        right.push(T::span_styled(" ", None, Some(card_bg), false));
    }
    T::push_card_close_countdown(&mut right, countdown_frac, ring_col, close_hovered, card_bg);
    let right_w = T::spans_width(&right);
    let left_budget = total_w.saturating_sub(2 + right_w + 1);
    if left_budget == 0 {
        return (Vec::new(), right);
    }

    let mut left = Vec::new();
    let mut used = 0usize;

    let icon_prefix = format!("{icon}{}", T::icon_gap(icon));
    let icon_w = T::display_width(&icon_prefix);
    if icon_w <= left_budget {
        left.push(T::span_styled(
            icon_prefix,
            Some(icon_col),
            Some(card_bg),
            true,
        ));
        used += icon_w;
    }

    let title_clean = collapse_ws(&state.title);
    let (pi, pc) = T::program_icon_for(&state.app, &title_clean);
    let prog_prefix = format!("{pi}{}", T::icon_gap(pi));
    let prog_w = T::display_width(&prog_prefix);
    if used + prog_w + 4 <= left_budget {
        left.push(T::span_styled(prog_prefix, Some(pc), Some(card_bg), false));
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
        let sep = "  ";
        let sep_w = 2usize;

        if !session.is_empty() && text_budget > sep_w + 2 {
            let p_w = T::display_width(&primary);
            let s_w = T::display_width(&session);
            if p_w + sep_w + s_w <= text_budget {
                left.push(T::span_styled(
                    primary,
                    Some(primary_fg),
                    Some(card_bg),
                    true,
                ));
                left.push(T::span_styled(sep, None, Some(card_bg), false));
                left.extend(T::session_label_spans(&session, s_w, Some(card_bg)));
            } else {
                let p_max =
                    (text_budget.saturating_sub(sep_w + 3)).min(p_w.min((text_budget / 2).max(4)));
                let p_fit = T::truncate(&primary, p_max.max(1));
                let p_fit_w = T::display_width(&p_fit);
                let s_budget = text_budget.saturating_sub(p_fit_w + sep_w);
                left.push(T::span_styled(p_fit, Some(primary_fg), Some(card_bg), true));
                if s_budget >= 2 {
                    left.push(T::span_styled(sep, None, Some(card_bg), false));
                    left.extend(T::session_label_spans(&session, s_budget, Some(card_bg)));
                }
            }
        } else {
            left.push(T::span_styled(
                T::truncate(&primary, text_budget),
                Some(primary_fg),
                Some(card_bg),
                true,
            ));
        }
    }

    (left, right)
}

fn build_row2_spans(state: &ToastMessage, content_w: usize, card_bg: Color) -> Vec<Span<'static>> {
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
        let kind_spans = T::kind_spans(&kind, Some(card_bg));
        let kind_w = T::spans_width(&kind_spans);
        let sep_w = T::display_width(sep);
        if kind_w + sep_w + usize::from(!sep.is_empty()) <= content_w {
            spans.extend(kind_spans);
            if !sep.is_empty() {
                spans.push(T::span_styled(sep, Some(T::SURFACE2), Some(card_bg), false));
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
            Some(card_bg),
            bold,
        ));
    }
    spans
}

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
    let (icon, accent, icon_col) = toast_accent(&state.state, frame);

    if area.width < 10 || area.height < 3 {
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

    let rail_col = if close_hovered {
        T::RED
    } else if hovered {
        T::CYAN
    } else {
        accent
    };
    let card_bg = if hovered {
        T::blend(T::CYAN, 0.12)
    } else {
        T::surface_bg(&state.state, frame, false, false, false)
    };
    let (r1_left, r1_right) = build_row1_spans(
        state,
        Row1Spec {
            total_w: area.width as usize,
            accent,
            ring_col: rail_col,
            icon_col,
            icon: &icon,
            countdown_frac,
            close_hovered,
            card_bg,
        },
    );
    let r2_left = build_row2_spans(state, (area.width as usize).saturating_sub(3), card_bg);

    T::draw_glass_toast_card(
        buf,
        area,
        rail_col,
        card_bg,
        vec![(r1_left, r1_right), (r2_left, Vec::new())],
    )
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
    fn renders_style_a_glass_rim_card_with_circular_close_ring_and_clean_bot_cap() {
        let area = Rect::new(0, 0, 48, 4);
        let mut buf = Buffer::empty(area);
        let msg = sample_toast("blocked");
        let close_hit = render_toast(&mut buf, area, &msg, false, false, 6, Some(0.5));
        assert_eq!(close_hit, Some(Rect::new(45, 1, 3, 1)));

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        let r2 = row_text(&buf, 2);
        let r3 = row_text(&buf, 3);

        assert!(
            r0.starts_with(T::VG_CAP_TL) && r0.ends_with(T::VG_CAP_TR),
            "row0 cap: {r0:?}"
        );
        assert_eq!(buf[(0, 0)].bg, Color::Reset);

        assert!(r1.starts_with(T::VG_RAIL_TOP), "row1 rail: {r1:?}");
        assert_eq!(buf[(0, 1)].fg, T::YELLOW);
        assert!(
            r1.contains(T::sonar_char("blocked", 6)),
            "row1 missing sonar: {r1:?}"
        );
        assert!(r1.contains("claude"), "row1 missing app: {r1:?}");
        assert!(r1.contains("vps:dev"), "row1 missing session: {r1:?}");
        assert!(r1.contains("+2"), "row1 missing +2 badge: {r1:?}");
        assert_eq!(
            buf[(45, 1)].symbol(),
            T::close_ring_char(0.5).to_string(),
            "row1 top-right should render 50% circular countdown close ring"
        );
        assert_eq!(buf[(45, 1)].fg, T::YELLOW);

        let vps_col = (0..area.width)
            .find(|&x| {
                buf[(x, 1)].symbol() == "v"
                    && x + 2 < area.width
                    && buf[(x + 1, 1)].symbol() == "p"
                    && buf[(x + 2, 1)].symbol() == "s"
            })
            .expect("vps host cell");
        assert_eq!(buf[(vps_col, 1)].fg, T::MAUVE);

        assert!(r2.starts_with(T::VG_RAIL_BOT), "row2 rail: {r2:?}");
        assert!(r2.contains("permission"), "row2 missing kind: {r2:?}");
        assert!(r2.contains("Run cargo"), "row2 missing msg: {r2:?}");

        let idle_bg = T::surface_bg("blocked", 6, false, false, false);
        assert!(
            r3.starts_with(T::VG_CAP_BL) && r3.ends_with(T::VG_CAP_BR),
            "row3 plain bottom cap: {r3:?}"
        );
        for x in 1..area.width - 1 {
            assert_eq!(
                buf[(x, 3)].symbol(),
                T::VG_CAP_BOT.to_string(),
                "row3 col {x} must be clean VG_CAP_BOT without bottom underline"
            );
            assert_eq!(buf[(x, 3)].fg, idle_bg);
        }

        assert_eq!(buf[(1, 1)].bg, idle_bg);
        let kind_col = (0..area.width)
            .find(|&x| buf[(x, 2)].symbol() == "p")
            .expect("permission kind cell");
        assert_eq!(buf[(kind_col, 2)].bg, idle_bg);

        // Hover highlights rail + circular countdown ring in Hub CYAN with calm cyan card tint; close-hover turns RED.
        let mut hover_buf = Buffer::empty(area);
        render_toast(&mut hover_buf, area, &msg, true, false, 6, Some(0.5));
        assert_eq!(hover_buf[(0, 1)].fg, T::CYAN);
        assert_eq!(hover_buf[(45, 1)].fg, T::CYAN);
        assert_eq!(hover_buf[(1, 1)].bg, T::blend(T::CYAN, 0.12));

        let mut close_buf = Buffer::empty(area);
        render_toast(&mut close_buf, area, &msg, true, true, 6, Some(0.5));
        assert_eq!(close_buf[(0, 1)].fg, T::RED);
        assert_eq!(close_buf[(45, 1)].fg, T::RED);
    }

    #[test]
    fn renders_error_and_done_colors_title_fallback_and_narrow_widths_without_panicking() {
        let area = Rect::new(0, 0, 48, 4);
        for (state, expected) in [("error", T::RED), ("done", T::GREEN)] {
            let mut buf = Buffer::empty(area);
            let mut msg = sample_toast(state);
            msg.kind.clear();
            msg.msg.clear();
            msg.extra_count = 0;
            render_toast(&mut buf, area, &msg, false, false, 0, None);
            assert_eq!(buf[(0, 1)].fg, expected);
            let r2 = row_text(&buf, 2);
            assert!(
                r2.contains("Need approval"),
                "fallback title missing: {r2:?}"
            );
            assert!(!row_text(&buf, 1).contains('+'));
        }

        let msg = sample_toast("blocked");
        for (w, h) in [(0, 0), (1, 1), (4, 2), (8, 3), (18, 3), (48, 4)] {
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

        // Done toast defaults to 6.0s (6_000 ms).
        assert!(!ctrl.handle_event_at(
            TermEvent::Boss(Box::new(BossMessage::Toast(sample_toast("done")))),
            t0,
        ));
        assert!((ctrl.remaining_frac(t0 + Duration::from_secs(3)).unwrap() - 0.5).abs() < 1e-6);

        let area = Rect::new(0, 0, 48, 4);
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

        // Left-clicking top-right `×` (x=46, y=1) dismisses instead of jumping.
        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 46, y: 1 }, t_leave));
        assert!(ctrl.close_hovered);
        let _ = ctrl.take_actions();
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 46,
                y: 1,
                btn: MouseBtn::Left,
            },
            t_leave,
        ));
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 46,
                y: 1,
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
