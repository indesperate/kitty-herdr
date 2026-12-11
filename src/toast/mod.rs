use crate::protocol::{BossMessage, ToastMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use serde_json::{Value, json};
use std::io;

#[derive(Debug, Default)]
pub struct ToastController {
    pub state: ToastMessage,
    pub hovered: bool,
    pub pointer_hand: bool,
    pub dirty: bool,
    outgoing: Vec<Value>,
}

impl ToastController {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    pub fn take_actions(&mut self) -> Vec<Value> {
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
            }
            TermEvent::MouseClick { btn, .. } => match btn {
                MouseBtn::Left => {
                    if !self.state.addr.is_empty() {
                        self.outgoing.push(json!({
                            "action": "jump_attention",
                            "addr": self.state.addr,
                        }));
                    }
                }
                MouseBtn::Right => {
                    self.outgoing.push(json!({ "action": "dismiss_toast" }));
                }
                MouseBtn::Middle => {}
            },
            TermEvent::Key(_)
            | TermEvent::Text { .. }
            | TermEvent::MouseDrag { .. }
            | TermEvent::MouseUp { .. }
            | TermEvent::MouseWheel { .. } => {}
        }
        false
    }
}

fn toast_accent(state: &str) -> (&'static str, Color) {
    match state {
        "blocked" => (T::ICON_WARN, T::YELLOW),
        "error" => (T::ICON_ERR, T::RED),
        "done" => (T::ICON_CHECK, T::GREEN),
        _ => (T::ICON_BELL, T::BLUE),
    }
}

fn bar_prefix(accent: Color, bg: Color, pad: bool) -> Vec<Span<'static>> {
    if pad {
        vec![
            T::span_styled("┃", Some(accent), Some(bg), false),
            T::span_styled(" ", None, Some(bg), false),
        ]
    } else {
        vec![T::span_styled("┃", Some(accent), Some(bg), false)]
    }
}

fn build_row0_spans(
    state: &ToastMessage,
    inner_w: usize,
    accent: Color,
    icon: &str,
    bg: Color,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let badge_text = if state.extra_count > 0 {
        Some(format!("+{}", state.extra_count))
    } else {
        None
    };
    let badge_w = badge_text
        .as_deref()
        .map(|b| T::display_width(b) + 2)
        .unwrap_or(0);
    let show_badge = badge_w > 0 && inner_w > badge_w + 4;
    let left_budget = if show_badge {
        inner_w.saturating_sub(badge_w + 1)
    } else {
        inner_w
    };

    let icon_prefix = format!("{icon}{}", T::icon_gap(icon));
    let icon_w = T::display_width(&icon_prefix);
    let mut used = 0usize;
    if icon_w <= left_budget {
        spans.push(T::span_styled(icon_prefix, Some(accent), Some(bg), false));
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
                spans.push(T::span_styled(primary, Some(T::TEXT), Some(bg), true));
                spans.push(T::span_styled(sep, Some(T::OV1), Some(bg), false));
                spans.push(T::span_styled(session, Some(T::SUB0), Some(bg), false));
                used += p_w + sep_w + s_w;
            } else {
                let p_max =
                    (text_budget.saturating_sub(sep_w + 3)).min(p_w.min((text_budget / 2).max(4)));
                let p_fit = T::truncate(&primary, p_max.max(1));
                let p_fit_w = T::display_width(&p_fit);
                let s_budget = text_budget.saturating_sub(p_fit_w + sep_w);
                spans.push(T::span_styled(p_fit, Some(T::TEXT), Some(bg), true));
                used += p_fit_w;
                if s_budget >= 2 {
                    let s_fit = T::truncate(&session, s_budget);
                    let s_fit_w = T::display_width(&s_fit);
                    spans.push(T::span_styled(sep, Some(T::OV1), Some(bg), false));
                    spans.push(T::span_styled(s_fit, Some(T::SUB0), Some(bg), false));
                    used += sep_w + s_fit_w;
                }
            }
        } else {
            let p_fit = T::truncate(&primary, text_budget);
            used += T::display_width(&p_fit);
            spans.push(T::span_styled(p_fit, Some(T::TEXT), Some(bg), true));
        }
    }

    if show_badge && let Some(badge) = badge_text {
        let spacer = inner_w.saturating_sub(used + badge_w);
        if spacer > 0 {
            spans.push(T::span_styled(" ".repeat(spacer), None, Some(bg), false));
        }
        spans.push(T::span_styled(
            format!(" {badge} "),
            Some(accent),
            Some(T::blend(accent, 0.24)),
            true,
        ));
    }

    spans
}

fn build_row1_spans(state: &ToastMessage, inner_w: usize, bg: Color) -> Vec<Span<'static>> {
    if inner_w == 0 {
        return Vec::new();
    }
    let kind = collapse_ws(&state.kind);
    let msg = collapse_ws(&state.msg);
    let title = collapse_ws(&state.title);

    if !kind.is_empty() && !msg.is_empty() {
        let full = format!("{kind}: {msg}");
        let fitted = T::truncate(&full, inner_w);
        let prefix = format!("{kind}: ");
        if let Some(rest) = fitted.strip_prefix(&prefix) {
            return vec![
                T::span_styled(prefix, Some(T::SUB1), Some(bg), false),
                T::span_styled(rest.to_owned(), Some(T::TEXT), Some(bg), false),
            ];
        }
        return vec![T::span_styled(fitted, Some(T::TEXT), Some(bg), false)];
    }

    let body = if !msg.is_empty() {
        msg
    } else if !kind.is_empty() && !title.is_empty() {
        format!("{kind}: {title}")
    } else if !title.is_empty() {
        title
    } else {
        kind
    };
    if body.is_empty() {
        return Vec::new();
    }
    vec![T::span_styled(
        T::truncate(&body, inner_w),
        Some(T::SUB1),
        Some(bg),
        false,
    )]
}

fn build_row2_spans(inner_w: usize, hovered: bool, bg: Color) -> Vec<Span<'static>> {
    if inner_w == 0 {
        return Vec::new();
    }
    let left = "ctrl+; · click jump";
    let right = "rmb hide";
    let left_w = T::display_width(left);
    let right_w = T::display_width(right);
    let hint_fg = if hovered { T::SUB0 } else { T::OV0 };
    let key_fg = if hovered { T::SUB1 } else { T::OV1 };

    if inner_w >= left_w + 2 + right_w {
        let spacer = inner_w - left_w - right_w;
        vec![
            T::span_styled("ctrl+;", Some(key_fg), Some(bg), false),
            T::span_styled(" · click jump", Some(hint_fg), Some(bg), false),
            T::span_styled(" ".repeat(spacer), None, Some(bg), false),
            T::span_styled(right, Some(hint_fg), Some(bg), false),
        ]
    } else {
        vec![T::span_styled(
            T::truncate(left, inner_w),
            Some(hint_fg),
            Some(bg),
            false,
        )]
    }
}

pub fn render_toast(buf: &mut Buffer, area: Rect, state: &ToastMessage, hovered: bool) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (icon, accent) = toast_accent(&state.state);
    let bg = if hovered {
        T::blend(accent, 0.16)
    } else {
        T::TILE_BG
    };
    let w = area.width as usize;
    let has_pad = w >= 3;
    let inner_w = if has_pad { w.saturating_sub(3) } else { 0 };

    for row_idx in 0..area.height {
        let y = area.y + row_idx;
        let mut spans = bar_prefix(accent, bg, has_pad);
        match row_idx {
            0 if inner_w > 0 => spans.extend(build_row0_spans(state, inner_w, accent, icon, bg)),
            1 if inner_w > 0 => spans.extend(build_row1_spans(state, inner_w, bg)),
            2 if inner_w > 0 => spans.extend(build_row2_spans(inner_w, hovered, bg)),
            _ => {}
        }
        T::render_spans(buf, area.x, y, area.width, spans, Some(bg), None);
    }
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = ToastController::new();

    host.emit_action(&json!({ "action": "toast_ready" }))?;

    loop {
        if ctrl.dirty {
            host.draw_frame(None, |f| {
                let area = f.area();
                render_toast(f.buffer_mut(), area, &ctrl.state, ctrl.hovered);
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
    fn handles_toast_hover_clicks_and_hidden_cleanly() {
        let mut ctrl = ToastController::new();
        ctrl.dirty = false;

        // Left-click with empty addr emits nothing.
        ctrl.handle_event(TermEvent::MouseClick {
            x: 5,
            y: 1,
            btn: MouseBtn::Left,
        });
        assert!(ctrl.take_actions().is_empty());

        // Receiving BossMessage::Toast updates state and marks dirty.
        let msg = sample_toast("blocked");
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Toast(msg.clone()))));
        assert_eq!(ctrl.state, msg);
        assert!(ctrl.dirty);
        ctrl.dirty = false;

        // MouseMove sets hovered + pointer hand.
        ctrl.handle_event(TermEvent::MouseMove { x: 10, y: 1 });
        assert!(ctrl.hovered);
        assert!(ctrl.pointer_hand);
        assert!(ctrl.dirty);
        ctrl.dirty = false;

        // Left-click jumps to attention addr; right-click dismisses toast.
        ctrl.handle_event(TermEvent::MouseClick {
            x: 10,
            y: 1,
            btn: MouseBtn::Left,
        });
        assert_eq!(
            ctrl.take_actions(),
            vec![json!({ "action": "jump_attention", "addr": "vps/t7" })]
        );
        ctrl.handle_event(TermEvent::MouseClick {
            x: 10,
            y: 1,
            btn: MouseBtn::Right,
        });
        assert_eq!(
            ctrl.take_actions(),
            vec![json!({ "action": "dismiss_toast" })]
        );

        // Hidden clears hover + pointer hand.
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Hidden)));
        assert!(!ctrl.hovered);
        assert!(!ctrl.pointer_hand);
        assert!(ctrl.dirty);
        ctrl.dirty = false;

        // MouseMove then MouseLeave clears hover + pointer hand.
        ctrl.handle_event(TermEvent::MouseMove { x: 2, y: 0 });
        assert!(ctrl.hovered && ctrl.pointer_hand);
        ctrl.handle_event(TermEvent::MouseLeave);
        assert!(!ctrl.hovered && !ctrl.pointer_hand);

        // Quit returns true.
        assert!(ctrl.handle_event(TermEvent::Quit));
    }

    #[test]
    fn renders_three_row_card_with_priority_bar_badge_body_and_hints() {
        let area = Rect::new(0, 0, 44, 3);
        let mut buf = Buffer::empty(area);
        let msg = sample_toast("blocked");
        render_toast(&mut buf, area, &msg, false);

        // Left accent bar in YELLOW for blocked.
        for y in 0..3 {
            assert_eq!(buf[(0, y)].symbol(), "┃");
            assert_eq!(buf[(0, y)].fg, T::YELLOW);
        }

        let r0 = row_text(&buf, 0);
        assert!(r0.contains("claude"), "row 0 should contain app: {r0:?}");
        assert!(
            r0.contains("vps:dev"),
            "row 0 should contain session: {r0:?}"
        );
        assert!(
            r0.contains("+2"),
            "row 0 should contain +extra badge: {r0:?}"
        );

        let r1 = row_text(&buf, 1);
        assert!(
            r1.contains("permission: Run cargo test --all-targets?"),
            "row 1 should contain kind: msg: {r1:?}"
        );

        let r2 = row_text(&buf, 2);
        assert!(
            r2.contains("ctrl+; · click jump"),
            "row 2 should contain jump hint: {r2:?}"
        );
        assert!(
            r2.contains("rmb hide"),
            "row 2 should contain right-aligned rmb hide: {r2:?}"
        );
    }

    #[test]
    fn renders_error_and_done_colors_title_fallback_and_narrow_widths_without_panicking() {
        // Error state with empty kind/msg falls back to title.
        let area = Rect::new(0, 0, 44, 3);
        let mut buf = Buffer::empty(area);
        let err_msg = ToastMessage {
            addr: "t2".into(),
            state: "error".into(),
            kind: String::new(),
            app: "task".into(),
            session: "local".into(),
            title: "cargo test failed".into(),
            msg: String::new(),
            extra_count: 0,
        };
        render_toast(&mut buf, area, &err_msg, true);
        assert_eq!(buf[(0, 0)].fg, T::RED);
        assert_eq!(buf[(0, 0)].bg, T::blend(T::RED, 0.16));
        assert!(!row_text(&buf, 0).contains('+'));
        assert!(row_text(&buf, 1).contains("cargo test failed"));

        // Done state uses GREEN accent bar.
        let mut done_buf = Buffer::empty(area);
        let done_msg = ToastMessage {
            addr: "t3".into(),
            state: "done".into(),
            app: "codex".into(),
            session: "dev".into(),
            msg: "Refactored daemon".into(),
            ..Default::default()
        };
        render_toast(&mut done_buf, area, &done_msg, false);
        assert_eq!(done_buf[(0, 0)].fg, T::GREEN);
        assert!(row_text(&done_buf, 1).contains("Refactored daemon"));

        // Very narrow and zero-sized viewports render cleanly without panic.
        for (w, h) in [(0, 0), (1, 1), (2, 2), (16, 3)] {
            let small = Rect::new(0, 0, w, h);
            let mut sbuf = Buffer::empty(small);
            render_toast(&mut sbuf, small, &done_msg, false);
        }
    }
}
