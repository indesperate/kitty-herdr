use crate::protocol::{BossMessage, ToastAction, ToastMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::{self as T, ANIM_CYCLE, ANIM_INTERVAL};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::io;
use std::time::{Duration, Instant};
const DEFAULT_URGENT_MS: u64 = 6000;
const DEFAULT_DONE_MS: u64 = 3500;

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
    pointer_hand: bool,
    dirty: bool,
    shown_at: Option<Instant>,
    duration: Duration,
    anim_frame: usize,
    pressed: Option<MouseBtn>,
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

    fn remaining_frac(&self, now: Instant) -> Option<f64> {
        let shown = self.shown_at?;
        let total = self.duration.as_secs_f64();
        if total <= 0.0 {
            return Some(0.0);
        }
        let elapsed = now.saturating_duration_since(shown).as_secs_f64();
        Some((1.0 - elapsed / total).clamp(0.0, 1.0))
    }

    fn is_animating(&self, now: Instant) -> bool {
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
                    self.state = new_state;
                    self.shown_at = Some(now);
                    self.duration = Duration::from_millis(ms);
                    self.anim_frame = 0;
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    if self.hovered || self.shown_at.is_some() {
                        self.dirty = true;
                    }
                    self.hovered = false;
                    self.shown_at = None;
                    self.pointer_hand = false;
                    self.pressed = None;
                }
                _ => {}
            },
            TermEvent::MouseMove { .. } => {
                if !self.hovered {
                    self.hovered = true;
                    self.dirty = true;
                }
                self.pointer_hand = true;
            }
            TermEvent::MouseLeave => {
                if self.hovered {
                    self.hovered = false;
                    self.dirty = true;
                }
                self.pointer_hand = false;
                self.pressed = None;
            }
            TermEvent::MouseClick { btn, .. } => match btn {
                MouseBtn::Left | MouseBtn::Right => {
                    self.pressed = Some(btn);
                }
                MouseBtn::Middle => {}
            },
            TermEvent::MouseUp { btn, .. } => {
                if self.pressed.take() == Some(btn) {
                    match btn {
                        MouseBtn::Left => {
                            if !self.state.addr.is_empty() {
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

fn build_header_spans(
    state: &ToastMessage,
    inner_w: usize,
    accent: Color,
    icon_col: Color,
    icon: &str,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let badge_spans = if state.extra_count > 0 {
        T::badge_pill_spans(
            format!("+{}", state.extra_count),
            accent,
            T::blend(accent, 0.24),
            None,
            true,
        )
    } else {
        Vec::new()
    };
    let badge_reserve = if badge_spans.is_empty() {
        0
    } else {
        T::spans_width(&badge_spans) + 4
    };
    let left_budget = inner_w.saturating_sub(3 + badge_reserve);
    if left_budget == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut left = Vec::new();
    let icon_prefix = format!("{icon}{}", T::icon_gap(icon));
    let icon_w = T::display_width(&icon_prefix);
    let mut used = 0usize;
    if icon_w <= left_budget {
        left.push(T::span_styled(icon_prefix, Some(icon_col), None, true));
        used += icon_w;
    }

    let text_budget = left_budget.saturating_sub(used);
    if text_budget > 0 {
        let primary = if !state.app.is_empty() {
            collapse_ws(&state.app)
        } else if !state.title.is_empty() {
            collapse_ws(&state.title)
        } else if !state.state.is_empty() {
            state.state.clone()
        } else {
            "attention".to_owned()
        };
        let session = collapse_ws(&state.session);
        let sep = " · ";
        let sep_w = T::display_width(sep);

        if !session.is_empty() && text_budget > sep_w + 2 {
            let p_w = T::display_width(&primary);
            let s_w = T::display_width(&session);
            if p_w + sep_w + s_w <= text_budget {
                left.push(T::span_styled(primary, Some(T::TEXT), None, true));
                left.push(T::span_fg(sep, T::SURFACE2));
                left.extend(T::session_label_spans(&session, s_w, None));
            } else {
                let p_max =
                    (text_budget.saturating_sub(sep_w + 3)).min(p_w.min((text_budget / 2).max(4)));
                let p_fit = T::truncate(&primary, p_max.max(1));
                let p_fit_w = T::display_width(&p_fit);
                let s_budget = text_budget.saturating_sub(p_fit_w + sep_w);
                left.push(T::span_styled(p_fit, Some(T::TEXT), None, true));
                if s_budget >= 2 {
                    left.push(T::span_fg(sep, T::SURFACE2));
                    left.extend(T::session_label_spans(&session, s_budget, None));
                }
            }
        } else {
            left.push(T::span_styled(
                T::truncate(&primary, text_budget),
                Some(T::TEXT),
                None,
                true,
            ));
        }
    }

    (left, badge_spans)
}

fn build_body_spans(
    state: &ToastMessage,
    content_w: usize,
    inner_bg: Option<Color>,
) -> Vec<Span<'static>> {
    if content_w == 0 {
        return Vec::new();
    }
    let kind = collapse_ws(&state.kind);
    let msg = collapse_ws(&state.msg);
    let title = collapse_ws(&state.title);

    let mut spans = Vec::new();
    let mut used = 0usize;

    let (pi, pc) = T::program_icon_for(&state.app, &title);
    let prog_prefix = format!("{pi}{}", T::icon_gap(pi));
    let prog_w = T::display_width(&prog_prefix);
    if prog_w + 2 <= content_w {
        spans.push(T::span_styled(prog_prefix, Some(pc), inner_bg, false));
        used += prog_w;
    }

    if !kind.is_empty() {
        let sep = if !msg.is_empty() || !title.is_empty() {
            " · "
        } else {
            ""
        };
        let kind_spans = T::kind_spans(&kind, inner_bg);
        let kind_w = T::spans_width(&kind_spans);
        let sep_w = T::display_width(sep);
        if used + kind_w + sep_w + usize::from(!sep.is_empty()) <= content_w {
            spans.extend(kind_spans);
            if !sep.is_empty() {
                spans.push(T::span_styled(sep, Some(T::OV1), inner_bg, false));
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
    } else if !kind.is_empty() && used == prog_w {
        kind
    } else {
        String::new()
    };
    if !body.is_empty() {
        let fg = if state.state == "blocked" {
            T::TEXT
        } else {
            T::SUB1
        };
        spans.push(T::span_styled(
            T::truncate(&body, rem),
            Some(fg),
            inner_bg,
            state.state == "blocked",
        ));
    }
    spans
}

fn render_toast(
    buf: &mut Buffer,
    area: Rect,
    state: &ToastMessage,
    hovered: bool,
    frame: usize,
    countdown_frac: Option<f64>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (icon, accent, icon_col) = toast_accent(&state.state, frame);

    if area.width < 6 || area.height < 3 {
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
        return;
    }

    let border_col = if hovered { T::CYAN } else { accent };
    let inner_bg = hovered.then(|| T::blend(accent, 0.14));
    let inner_w = area.width.saturating_sub(2) as usize;
    let (header_left, header_right) = build_header_spans(state, inner_w, accent, icon_col, &icon);

    T::draw_glass_frame_with_countdown(
        buf,
        area,
        border_col,
        header_left,
        header_right,
        inner_bg,
        countdown_frac,
    );

    let content_x = area.x + 2;
    let content_w = area.width.saturating_sub(4);
    let body_y = area.y + 1;
    let body_spans = build_body_spans(state, content_w as usize, inner_bg);
    T::render_spans(buf, content_x, body_y, content_w, body_spans, inner_bg);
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
                render_toast(
                    f.buffer_mut(),
                    area,
                    &ctrl.state,
                    ctrl.hovered,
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
            duration_ms: 6000,
        }
    }

    #[test]
    fn renders_glass_rounded_card_matching_hub_canvas_and_hover_state() {
        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        let msg = sample_toast("blocked");
        render_toast(&mut buf, area, &msg, false, 6, Some(0.5));

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        let r2 = row_text(&buf, 2);

        let top_prefix = format!("{}{} ", T::VG_FRAME_TL, T::VG_FRAME_H);
        assert!(
            r0.starts_with(&top_prefix) && r0.ends_with(T::VG_FRAME_TR),
            "row0: {r0:?}"
        );
        assert!(
            r0.contains(T::sonar_char("blocked", 6)),
            "row0 missing sonar: {r0:?}"
        );
        assert!(r0.contains("claude"), "row0 missing app: {r0:?}");
        assert!(r0.contains("vps:dev"), "row0 missing session: {r0:?}");
        assert!(r0.contains("+2"), "row0 missing +2 badge: {r0:?}");
        let vps_col = (0..area.width)
            .find(|&x| {
                buf[(x, 0)].symbol() == "v"
                    && x + 2 < area.width
                    && buf[(x + 1, 0)].symbol() == "p"
                    && buf[(x + 2, 0)].symbol() == "s"
            })
            .expect("vps host cell");
        assert_eq!(buf[(vps_col, 0)].fg, T::MAUVE);

        assert!(
            r1.starts_with(T::VG_FRAME_V) && r1.ends_with(T::VG_FRAME_V),
            "row1: {r1:?}"
        );
        assert!(r1.contains("permission"), "row1 missing kind chip: {r1:?}");
        assert!(r1.contains("Run cargo"), "row1 missing msg: {r1:?}");

        assert!(
            r2.starts_with(T::VG_FRAME_BL) && r2.ends_with(T::VG_FRAME_BR),
            "row2: {r2:?}"
        );
        assert_eq!(
            buf[(1, 2)].symbol(),
            char::from_u32(T::VG_TOAST_BAR_BASE + 8)
                .unwrap()
                .to_string(),
            "left half of 50% countdown bar should be full"
        );
        assert_eq!(
            buf[(area.width - 2, 2)].symbol(),
            char::from_u32(T::VG_TOAST_BAR_BASE).unwrap().to_string(),
            "right half of 50% countdown bar should be empty track"
        );

        // Translucent Kitty canvas (`Color::Reset`) when idle, including inline `kind` (no nested box).
        assert_eq!(buf[(0, 0)].fg, T::YELLOW);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
        assert_eq!(buf[(1, 1)].bg, Color::Reset);
        let kind_col = (0..area.width)
            .find(|&x| buf[(x, 1)].symbol() == "p")
            .expect("permission kind cell");
        assert_eq!(buf[(kind_col, 1)].bg, Color::Reset);

        // Hover highlights border in Hub Cyan + soft blended interior tint.
        let mut hover_buf = Buffer::empty(area);
        render_toast(&mut hover_buf, area, &msg, true, 6, Some(0.5));
        assert_eq!(hover_buf[(0, 0)].fg, T::CYAN);
        assert_eq!(hover_buf[(1, 1)].bg, T::blend(T::YELLOW, 0.14));
        assert_eq!(hover_buf[(kind_col, 1)].bg, T::blend(T::YELLOW, 0.14));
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
            render_toast(&mut buf, area, &msg, false, 0, None);
            assert_eq!(buf[(0, 0)].fg, expected);
            let r1 = row_text(&buf, 1);
            assert!(
                r1.contains("Need approval"),
                "fallback title missing: {r1:?}"
            );
            assert!(!row_text(&buf, 0).contains('+'));
        }

        let msg = sample_toast("blocked");
        for (w, h) in [(0, 0), (1, 1), (4, 2), (8, 3), (18, 3), (46, 4)] {
            let small = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(small);
            render_toast(&mut buf, small, &msg, false, 0, Some(0.75));
            render_toast(&mut buf, small, &msg, true, 0, None);
        }
    }

    #[test]
    fn handles_toast_hover_clicks_countdown_and_hidden_cleanly() {
        let t0 = Instant::now();
        let mut ctrl = ToastController::new();
        assert!(!ctrl.is_animating(t0), "hidden toast must idle at 0 FPS");

        assert!(!ctrl.handle_event_at(
            TermEvent::Boss(Box::new(BossMessage::Toast(sample_toast("blocked")))),
            t0,
        ));
        assert!(ctrl.dirty);
        assert!(ctrl.is_animating(t0));
        assert!((ctrl.remaining_frac(t0).unwrap() - 1.0).abs() < 1e-6);
        assert!((ctrl.remaining_frac(t0 + Duration::from_secs(3)).unwrap() - 0.5).abs() < 1e-6);
        assert!(!ctrl.is_animating(t0 + Duration::from_secs(6)));
        ctrl.dirty = false;

        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 5, y: 1 }, t0));
        assert!(ctrl.hovered);
        assert!(ctrl.pointer_hand);
        assert!(ctrl.dirty);

        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 5,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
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
            t0,
        ));
        assert_eq!(
            ctrl.take_actions(),
            vec![ToastAction::JumpAttention {
                addr: "vps/t7".into()
            }]
        );

        // Press then leave cancels the click on subsequent release.
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 5,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        ));
        assert!(!ctrl.handle_event_at(TermEvent::MouseLeave, t0));
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 5,
                y: 1,
                btn: MouseBtn::Left,
            },
            t0,
        ));
        assert!(ctrl.take_actions().is_empty());

        assert!(!ctrl.handle_event_at(
            TermEvent::MouseClick {
                x: 5,
                y: 1,
                btn: MouseBtn::Right,
            },
            t0,
        ));
        assert!(ctrl.take_actions().is_empty());
        assert!(!ctrl.handle_event_at(
            TermEvent::MouseUp {
                x: 5,
                y: 1,
                btn: MouseBtn::Right,
            },
            t0,
        ));
        assert_eq!(ctrl.take_actions(), vec![ToastAction::DismissToast]);

        assert!(!ctrl.handle_event_at(TermEvent::MouseMove { x: 5, y: 1 }, t0));
        assert!(!ctrl.handle_event_at(TermEvent::Boss(Box::new(BossMessage::Hidden)), t0));
        assert!(!ctrl.hovered);
        assert!(!ctrl.pointer_hand);
        assert!(
            !ctrl.is_animating(t0),
            "Hidden must immediately stop countdown animation"
        );

        assert!(ctrl.handle_event_at(TermEvent::Quit, t0));
    }
}
