use crate::protocol::{BossMessage, ToastAction, ToastMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::io;

#[derive(Debug, Default)]
pub struct ToastController {
    pub state: ToastMessage,
    pub hovered: bool,
    pub pointer_hand: bool,
    pub dirty: bool,
    pressed: Option<MouseBtn>,
    outgoing: Vec<ToastAction>,
}

impl ToastController {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    pub fn take_actions(&mut self) -> Vec<ToastAction> {
        std::mem::take(&mut self.outgoing)
    }

    /// Process a single terminal event; returns `true` if the toast loop should exit.
    pub fn handle_event(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return true,
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => match *msg {
                BossMessage::Toast(new_state) => {
                    self.state = new_state;
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    if self.hovered {
                        self.hovered = false;
                        self.dirty = true;
                    }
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
            | TermEvent::MouseWheel { .. }
            | TermEvent::GlyphProtocolVg => {}
        }
        false
    }
}

fn toast_accent(state: &str) -> (&'static str, Color) {
    let color = match state {
        "blocked" | "error" | "done" => T::state_color(state),
        _ => T::BLUE,
    };
    let icon = match state {
        "blocked" => T::ICON_WARN,
        "error" => T::ICON_ERR,
        "done" => T::ICON_CHECK,
        _ => T::ICON_BELL,
    };
    (icon, color)
}

fn build_header_spans(
    state: &ToastMessage,
    inner_w: usize,
    accent: Color,
    icon: &str,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let badge_text = (state.extra_count > 0).then(|| format!("+{}", state.extra_count));
    let badge_spans = badge_text.as_ref().map_or_else(Vec::new, |b| {
        vec![T::span_styled(
            format!(" {b} "),
            Some(accent),
            Some(T::blend(accent, 0.24)),
            true,
        )]
    });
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
        left.push(T::span_styled(icon_prefix, Some(accent), None, true));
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
                left.push(T::span_fg(sep, T::OV1));
                left.push(T::span_fg(session, T::SUB0));
            } else {
                let p_max =
                    (text_budget.saturating_sub(sep_w + 3)).min(p_w.min((text_budget / 2).max(4)));
                let p_fit = T::truncate(&primary, p_max.max(1));
                let p_fit_w = T::display_width(&p_fit);
                let s_budget = text_budget.saturating_sub(p_fit_w + sep_w);
                left.push(T::span_styled(p_fit, Some(T::TEXT), None, true));
                if s_budget >= 2 {
                    left.push(T::span_fg(sep, T::OV1));
                    left.push(T::span_fg(T::truncate(&session, s_budget), T::SUB0));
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
    let prog_src = if !state.app.is_empty() {
        state.app.as_str()
    } else {
        title.as_str()
    };

    let mut spans = Vec::new();
    let mut used = 0usize;

    let (pi, pc) = T::program_icon(prog_src);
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

pub fn render_toast(buf: &mut Buffer, area: Rect, state: &ToastMessage, hovered: bool) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (icon, accent) = toast_accent(&state.state);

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
            None,
        );
        return;
    }

    let border_col = if hovered { T::CYAN } else { accent };
    let inner_bg = hovered.then(|| T::blend(accent, 0.14));
    let inner_w = area.width.saturating_sub(2) as usize;
    let (header_left, header_right) = build_header_spans(state, inner_w, accent, icon);

    T::draw_glass_frame(
        buf,
        area,
        border_col,
        header_left,
        header_right,
        inner_bg,
    );

    let content_x = area.x + 2;
    let content_w = area.width.saturating_sub(4);
    let body_y = area.y + 1;
    let body_spans = build_body_spans(state, content_w as usize, inner_bg);
    T::render_spans(
        buf, content_x, body_y, content_w, body_spans, inner_bg, None,
    );
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = ToastController::new();

    host.emit_action(&ToastAction::ToastReady)?;

    loop {
        if ctrl.dirty {
            host.draw_frame(|f| {
                let area = f.area();
                render_toast(f.buffer_mut(), area, &ctrl.state, ctrl.hovered);
                None
            })?;
            ctrl.dirty = false;
        }

        let events = host.poll_events(None)?;
        for ev in events {
            let quit = ctrl.handle_event(ev);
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
        }
    }

    #[test]
    fn renders_glass_rounded_card_matching_hub_canvas_and_hover_state() {
        let area = Rect::new(0, 0, 46, 3);
        let mut buf = Buffer::empty(area);
        let msg = sample_toast("blocked");
        render_toast(&mut buf, area, &msg, false);

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        let r2 = row_text(&buf, 2);

        assert!(r0.starts_with("╭─ ") && r0.ends_with('╮'), "row0: {r0:?}");
        assert!(r0.contains("claude"), "row0 missing app: {r0:?}");
        assert!(r0.contains("vps:dev"), "row0 missing session: {r0:?}");
        assert!(r0.contains("+2"), "row0 missing +2 badge: {r0:?}");

        assert!(r1.starts_with('│') && r1.ends_with('│'), "row1: {r1:?}");
        assert!(r1.contains("permission"), "row1 missing kind chip: {r1:?}");
        assert!(r1.contains("Run cargo"), "row1 missing msg: {r1:?}");

        assert!(r2.starts_with("╰─") && r2.ends_with('╯'), "row2: {r2:?}");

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
        render_toast(&mut hover_buf, area, &msg, true);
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
            render_toast(&mut buf, area, &msg, false);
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
            render_toast(&mut buf, small, &msg, false);
            render_toast(&mut buf, small, &msg, true);
        }
    }

    #[test]
    fn handles_toast_hover_clicks_and_hidden_cleanly() {
        let mut ctrl = ToastController::new();
        assert!(
            !ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Toast(sample_toast(
                "blocked"
            )))))
        );
        assert!(ctrl.dirty);
        ctrl.dirty = false;

        assert!(!ctrl.handle_event(TermEvent::MouseMove { x: 5, y: 1 }));
        assert!(ctrl.hovered);
        assert!(ctrl.pointer_hand);
        assert!(ctrl.dirty);

        assert!(!ctrl.handle_event(TermEvent::MouseClick {
            x: 5,
            y: 1,
            btn: MouseBtn::Left,
        }));
        assert!(
            ctrl.take_actions().is_empty(),
            "press alone must not jump while X11 pointer grab is active"
        );
        assert!(!ctrl.handle_event(TermEvent::MouseUp {
            x: 5,
            y: 1,
            btn: MouseBtn::Left,
        }));
        assert_eq!(
            ctrl.take_actions(),
            vec![ToastAction::JumpAttention {
                addr: "vps/t7".into()
            }]
        );

        // Press then leave cancels the click on subsequent release.
        assert!(!ctrl.handle_event(TermEvent::MouseClick {
            x: 5,
            y: 1,
            btn: MouseBtn::Left,
        }));
        assert!(!ctrl.handle_event(TermEvent::MouseLeave));
        assert!(!ctrl.handle_event(TermEvent::MouseUp {
            x: 5,
            y: 1,
            btn: MouseBtn::Left,
        }));
        assert!(ctrl.take_actions().is_empty());

        assert!(!ctrl.handle_event(TermEvent::MouseClick {
            x: 5,
            y: 1,
            btn: MouseBtn::Right,
        }));
        assert!(ctrl.take_actions().is_empty());
        assert!(!ctrl.handle_event(TermEvent::MouseUp {
            x: 5,
            y: 1,
            btn: MouseBtn::Right,
        }));
        assert_eq!(ctrl.take_actions(), vec![ToastAction::DismissToast]);

        assert!(!ctrl.handle_event(TermEvent::MouseMove { x: 5, y: 1 }));
        assert!(!ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Hidden))));
        assert!(!ctrl.hovered);
        assert!(!ctrl.pointer_hand);

        assert!(ctrl.handle_event(TermEvent::Quit));
    }
}
