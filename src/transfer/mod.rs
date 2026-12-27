use crate::protocol::{BossMessage, TransferAction, TransferMessage, collapse_ws};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::{self as T, ANIM_CYCLE, ANIM_INTERVAL};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::io;
use std::time::Instant;

pub fn is_active_phase(phase: &str) -> bool {
    matches!(phase, "uploading" | "downloading" | "finalizing")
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
        "uploading" | "downloading" => {
            if state.bytes_total == 0 {
                return None;
            }
            let ratio = state.bytes_sent.min(state.bytes_total) as f64 / state.bytes_total as f64;
            Some(((ratio * 100.0).round() as i64).clamp(0, 99))
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
struct TransferController {
    state: TransferMessage,
    hovered: bool,
    cancel_hovered: bool,
    pointer_hand: bool,
    cancel_hit: Option<Rect>,
    dirty: bool,
    anim_frame: usize,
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

    pub fn is_animating(&self) -> bool {
        is_active_phase(&self.state.phase)
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % ANIM_CYCLE;
    }

    fn is_cancel_hit(&self, x: u16, y: u16) -> bool {
        self.cancel_hit.is_some_and(|r| r.contains((x, y).into()))
    }

    /// Process a single terminal event; returns `true` if the loop should exit.
    pub fn handle_event(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return true,
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => match *msg {
                BossMessage::Transfer(new_state) => {
                    let active = is_active_phase(&new_state.phase);
                    let was_active = is_active_phase(&self.state.phase);
                    self.state = new_state;
                    if active && !was_active {
                        self.anim_frame = 0;
                    }
                    if self.hovered {
                        self.pointer_hand = self.cancel_hovered || !active;
                    }
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    if self.hovered || !self.state.phase.is_empty() {
                        self.dirty = true;
                    }
                    self.state.phase.clear();
                    self.hovered = false;
                    self.cancel_hovered = false;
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
                            self.outgoing
                                .push(TransferAction::CancelTransfer { req_id });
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

fn transfer_card_bg(phase: &str, hovered: bool) -> Color {
    if hovered {
        T::mix_rgb(T::TILE_BG, T::CYAN, 0.08)
    } else if matches!(phase, "error" | "cancelled") {
        T::mix_rgb(T::TILE_BG, T::RED, 0.06)
    } else {
        T::TILE_BG
    }
}

fn build_row0_spans(
    state: &TransferMessage,
    total_w: usize,
    icon: &str,
    icon_col: Color,
    cancel_hovered: bool,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let mut right = Vec::new();
    if total_w >= 24
        && let Some(pill) = T::route_pill_spans_on(&state.route, None)
    {
        right.extend(pill);
    }
    T::push_card_close_glyph(&mut right, cancel_hovered);
    let right_w = T::spans_width(&right);
    let left_budget = total_w.saturating_sub(right_w + 1);
    if left_budget == 0 {
        return (Vec::new(), right);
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
            left.push(T::span_styled(suffix, Some(T::OV1), None, false));
        } else {
            left.push(T::span_styled(
                T::truncate(&label, text_budget),
                Some(T::TEXT),
                None,
                true,
            ));
        }
    }

    (left, right)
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

fn build_done_stats(state: &TransferMessage, max_w: usize) -> String {
    let total_bytes = state.bytes_total.max(state.bytes_sent);
    if state.files_total > 1 {
        let count = format!("{} items", state.files_total);
        if total_bytes > 0 {
            let full = format!("100% · {} · {count}", format_bytes(total_bytes));
            if T::display_width(&full) <= max_w {
                return full;
            }
        }
        let with_count = format!("100% · {count}");
        if T::display_width(&with_count) <= max_w {
            return with_count;
        }
    }
    if total_bytes > 0 {
        let sized = format!("100% · {}", format_bytes(total_bytes));
        if T::display_width(&sized) <= max_w {
            return sized;
        }
    }
    "100%".to_owned()
}

fn build_row1_spans(
    state: &TransferMessage,
    content_w: usize,
    frame: usize,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    if content_w == 0 {
        return (Vec::new(), Vec::new());
    }
    match state.phase.as_str() {
        "done" => {
            let stats_budget = content_w.saturating_sub(8);
            let stats = build_done_stats(state, stats_budget);
            let stats_w = T::display_width(&stats);
            let bar_w = content_w.saturating_sub(stats_w + 1);
            let left = if bar_w >= 4 {
                T::progress_bar_spans(100, bar_w.min(22), T::GREEN, Color::Reset, 0, false)
            } else {
                Vec::new()
            };
            let mut right = Vec::new();
            if let Some(rest) = stats.strip_prefix("100%") {
                right.push(T::span_styled("100%", Some(T::GREEN), None, true));
                if !rest.is_empty() {
                    right.push(T::span_styled(rest.to_owned(), Some(T::GREEN), None, false));
                }
            } else {
                right.push(T::span_styled(stats, Some(T::GREEN), None, false));
            }
            (left, right)
        }
        "cancelled" => {
            let msg = collapse_ws(&state.message);
            let text = if msg.is_empty() {
                "Cancelled · partial cleaned"
            } else {
                msg.as_str()
            };
            (
                vec![T::span_styled(
                    T::truncate(text, content_w),
                    Some(T::RED),
                    None,
                    false,
                )],
                Vec::new(),
            )
        }
        "error" => {
            let msg = collapse_ws(&state.message);
            let text = if msg.is_empty() {
                "Transfer failed"
            } else {
                msg.as_str()
            };
            (
                vec![T::span_styled(
                    T::truncate(text, content_w),
                    Some(T::RED),
                    None,
                    false,
                )],
                Vec::new(),
            )
        }
        _ => {
            if let Some(pct) = transfer_percent(state) {
                let stats_budget = content_w.saturating_sub(8);
                let stats = build_active_stats(state, stats_budget);
                let stats_w = T::display_width(&stats);
                let bar_w = content_w.saturating_sub(stats_w + 1);
                let left = if bar_w >= 4 {
                    T::progress_bar_spans(pct, bar_w.min(22), T::BLUE, Color::Reset, frame, true)
                } else {
                    Vec::new()
                };
                let pct_prefix = format!("{pct}%");
                let mut right = Vec::new();
                if let Some(rest) = stats.strip_prefix(&pct_prefix) {
                    right.push(T::span_styled(pct_prefix, Some(T::BLUE), None, true));
                    if !rest.is_empty() {
                        right.push(T::span_styled(rest.to_owned(), Some(T::SUB1), None, false));
                    }
                } else {
                    right.push(T::span_styled(stats, Some(T::SUB1), None, false));
                }
                (left, right)
            } else {
                let text = if state.bytes_sent > 0 {
                    if state.speed_bps > 0 {
                        format!(
                            "{} · {}/s",
                            format_bytes(state.bytes_sent),
                            format_bytes(state.speed_bps)
                        )
                    } else {
                        format_bytes(state.bytes_sent)
                    }
                } else {
                    let dest = collapse_ws(&state.dest);
                    if !dest.is_empty() {
                        format!(
                            "→ {}",
                            T::truncate_left_path(&dest, content_w.saturating_sub(2))
                        )
                    } else if state.phase == "downloading" {
                        "Downloading…".to_owned()
                    } else {
                        "Uploading…".to_owned()
                    }
                };
                (
                    vec![T::span_styled(
                        T::truncate(&text, content_w),
                        Some(T::SUB1),
                        None,
                        false,
                    )],
                    Vec::new(),
                )
            }
        }
    }
}

/// Render the 2-row floating transfer card (`46×2` inside Kitty's native 1pt rounded chrome,
/// painting all normal cells with `Color::Reset` over `OSC 11` `default_bg`) and return the clickable `×` `Rect`.
fn render_transfer(
    buf: &mut Buffer,
    area: Rect,
    state: &TransferMessage,
    cancel_hovered: bool,
    frame: usize,
) -> Option<Rect> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    T::clear_rect(buf, area);
    let (icon, accent, icon_col) = phase_visuals(&state.phase, frame);

    if area.width < 10 || area.height < 2 {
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

    let (r0_left, r0_right) = build_row0_spans(
        state,
        area.width as usize,
        &icon,
        icon_col,
        cancel_hovered,
    );
    let r0_right_w = T::spans_width(&r0_right).min(area.width as usize) as u16;
    let r0_left_max = area.width.saturating_sub(r0_right_w);
    T::render_spans(buf, area.x, area.y, r0_left_max, r0_left, None);
    if r0_right_w > 0 {
        T::render_spans(
            buf,
            area.right() - r0_right_w,
            area.y,
            r0_right_w,
            r0_right,
            None,
        );
    }

    let (r1_left, r1_right) = build_row1_spans(state, area.width as usize, frame);
    let r1_right_w = T::spans_width(&r1_right).min(area.width as usize) as u16;
    let r1_left_max = area.width.saturating_sub(r1_right_w);
    T::render_spans(buf, area.x, area.y + 1, r1_left_max, r1_left, None);
    if r1_right_w > 0 {
        T::render_spans(
            buf,
            area.right() - r1_right_w,
            area.y + 1,
            r1_right_w,
            r1_right,
            None,
        );
    }

    Some(Rect::new(area.right() - 3, area.y, 3, 1))
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut ctrl = TransferController::new();
    let mut next_anim: Option<Instant> = None;

    host.emit_action(&TransferAction::TransferReady)?;

    loop {
        if ctrl.dirty {
            host.set_default_bg(transfer_card_bg(&ctrl.state.phase, ctrl.hovered))?;
            host.draw_frame(|f| {
                let area = f.area();
                ctrl.cancel_hit = render_transfer(
                    f.buffer_mut(),
                    area,
                    &ctrl.state,
                    ctrl.cancel_hovered,
                    ctrl.anim_frame,
                );
                None
            })?;
            ctrl.dirty = false;
        }

        let now = Instant::now();
        if ctrl.is_animating() {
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
            if ctrl.is_animating() {
                next_anim = Some(wake + ANIM_INTERVAL);
            } else {
                next_anim = None;
            }
        }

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
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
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
        }
    }

    #[test]
    fn renders_uploading_done_error_and_narrow_widths_cleanly() {
        let area = Rect::new(0, 0, 46, 2);
        let mut buf = Buffer::empty(area);
        let msg = sample_uploading();
        let cancel = render_transfer(&mut buf, area, &msg, false, 4);
        assert_eq!(cancel, Some(Rect::new(43, 0, 3, 1)));

        let r0 = row_text(&buf, 0);
        let r1 = row_text(&buf, 1);
        assert!(
            !r0.contains(T::VG_CAP_TL) && !r1.contains(T::VG_CAP_BL),
            "native-chrome transfer must not draw self-drawn VG_CAP_* rows"
        );
        assert!(r0.contains("dataset.tar.gz"), "row0: {r0:?}");
        assert!(r0.contains("SSH"), "row0: {r0:?}");
        assert!(r0.ends_with(" ×"), "row0: {r0:?}");
        assert!(r1.contains("50%"), "row1: {r1:?}");
        assert!(r1.contains("48.0M/s"), "row1: {r1:?}");
        assert_eq!(buf[(0, 0)].fg, T::BLUE);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
        assert_eq!(buf[(0, 1)].bg, Color::Reset);

        // Done keeps the 100% progress bar turned static green on Color::Reset (no countdown).
        let mut done_msg = msg.clone();
        done_msg.phase = "done".into();
        done_msg.message = "/home/user/work/api/dataset.tar.gz".into();
        let mut done_buf = Buffer::empty(area);
        render_transfer(&mut done_buf, area, &done_msg, false, 0);
        assert_eq!(done_buf[(0, 0)].fg, T::GREEN);
        assert_eq!(done_buf[(0, 1)].fg, T::GREEN);
        assert_eq!(done_buf[(0, 1)].bg, Color::Reset);
        assert!(row_text(&done_buf, 1).contains("100%"));
        assert!(row_text(&done_buf, 1).contains("240M"));
        assert_eq!(transfer_card_bg("done", false), T::TILE_BG);
        assert_ne!(transfer_card_bg("error", false), T::TILE_BG);

        // Narrow widths never panic.
        for (w, h) in [(0, 0), (4, 1), (10, 2), (20, 2), (30, 2), (46, 2)] {
            let small = Rect::new(0, 0, w, h);
            let mut b = Buffer::empty(small);
            render_transfer(&mut b, small, &msg, true, 2);
        }
    }

    #[test]
    fn handles_cancel_dismiss_hover_and_zero_idle_fps() {
        let mut ctrl = TransferController::new();
        assert!(!ctrl.is_animating(), "empty transfer idles at 0 FPS");

        assert!(
            !ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Transfer(
                sample_uploading()
            ))))
        );
        assert!(ctrl.is_animating());

        let area = Rect::new(0, 0, 46, 2);
        let mut buf = Buffer::empty(area);
        ctrl.cancel_hit = render_transfer(&mut buf, area, &ctrl.state, false, 0);
        let cancel_rect = ctrl.cancel_hit.unwrap();

        // Clicking body while uploading does NOT cancel accidentally; clicking `×` DOES.
        ctrl.handle_event(TermEvent::MouseClick {
            x: 4,
            y: 1,
            btn: MouseBtn::Left,
        });
        ctrl.handle_event(TermEvent::MouseUp {
            x: 4,
            y: 1,
            btn: MouseBtn::Left,
        });
        assert!(ctrl.take_actions().is_empty());

        // Left-click `×` on Row 0 cancels.
        ctrl.handle_event(TermEvent::MouseClick {
            x: cancel_rect.x + 1,
            y: cancel_rect.y,
            btn: MouseBtn::Left,
        });
        ctrl.handle_event(TermEvent::MouseUp {
            x: cancel_rect.x + 1,
            y: cancel_rect.y,
            btn: MouseBtn::Left,
        });
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::CancelTransfer { req_id: 42 }]
        );

        // Right-click anywhere while uploading cancels.
        ctrl.handle_event(TermEvent::MouseClick {
            x: 10,
            y: 1,
            btn: MouseBtn::Right,
        });
        ctrl.handle_event(TermEvent::MouseUp {
            x: 10,
            y: 1,
            btn: MouseBtn::Right,
        });
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::CancelTransfer { req_id: 42 }]
        );

        // Transition to done -> static color change (0 FPS immediately) and left-click dismisses.
        let mut done = sample_uploading();
        done.phase = "done".into();
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Transfer(done))));
        assert!(!ctrl.is_animating(), "settled done state stays at 0 FPS");

        ctrl.handle_event(TermEvent::MouseClick {
            x: 10,
            y: 1,
            btn: MouseBtn::Left,
        });
        ctrl.handle_event(TermEvent::MouseUp {
            x: 10,
            y: 1,
            btn: MouseBtn::Left,
        });
        assert_eq!(
            ctrl.take_actions(),
            vec![TransferAction::DismissTransfer { req_id: 42 }]
        );

        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::Hidden)));
        assert!(!ctrl.is_animating());
    }
}
