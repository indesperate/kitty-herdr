pub mod ansi;
pub mod model;
pub mod state;
pub mod tiles;
pub mod ui;

use crate::hub::state::HubController;
use crate::hub::ui::{FrameLayout, render_frame, render_loading_frame};
use crate::protocol::{BossMessage, HubAction};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use ratatui::{buffer::Buffer, layout::Rect};
use std::io;
use std::time::{Duration, Instant};

const ANIM_INTERVAL: Duration = Duration::from_millis(100);

pub fn run(initial_view: &str) -> io::Result<()> {
    let mut host = TuiHost::enter(true)?;
    host.set_pointer_hand(true)?;
    host.probe_glyph_protocol()?;

    let mut ctrl = HubController::new(initial_view);
    let mut next_anim: Option<Instant> = None;
    let mut dirty = true;

    host.emit_action(&HubAction::Ready)?;

    loop {
        if dirty && !ctrl.hiding {
            host.draw_frame(|f| {
                let area = f.area();
                let mut layout = render_into(f.buffer_mut(), area, &ctrl);
                if ctrl.has_snapshot && ctrl.clamp_after_render(&layout.hit_map) {
                    f.buffer_mut().reset();
                    layout = render_into(f.buffer_mut(), area, &ctrl);
                }
                ctrl.commit_render(
                    layout.hit_map,
                    layout.tree_scroll,
                    layout.agent_scroll,
                    layout.inspected_window_id,
                );
                layout.cursor_xy
            })?;
            dirty = false;
        }

        let now = Instant::now();
        if ctrl.needs_animation() {
            if next_anim.is_none() {
                next_anim = Some(now + ANIM_INTERVAL);
            }
        } else {
            next_anim = None;
        }

        flush_actions(&mut host, &mut ctrl)?;

        let toast_deadline = (!ctrl.hiding).then(|| ctrl.toast_next_deadline(now)).flatten();
        let mut timeout = match (next_anim, toast_deadline) {
            (Some(a), Some(b)) => Some(a.min(b).saturating_duration_since(now)),
            (Some(a), None) => Some(a.saturating_duration_since(now)),
            (None, Some(b)) => Some(b.saturating_duration_since(now)),
            (None, None) => None,
        };
        let mut elapsed_tick = false;
        if !ctrl.hiding
            && !ctrl.closing
            && ctrl.has_snapshot
            && let Some(t) = ui::elapsed_refresh_interval(&ctrl.snapshot)
            && timeout.is_none_or(|cur| t < cur)
        {
            timeout = Some(t);
            elapsed_tick = true;
        }
        let events = host.poll_events(timeout)?;

        let wake = Instant::now();
        if let Some(td) = toast_deadline
            && wake >= td
        {
            let _ = ctrl.tick_toast(wake);
            if !ctrl.hiding {
                dirty = true;
            }
        }
        if let Some(deadline) = next_anim
            && wake >= deadline
        {
            if ctrl.needs_animation() {
                ctrl.advance_anim();
                next_anim = Some(wake + ANIM_INTERVAL);
                dirty = true;
            } else {
                next_anim = None;
            }
        } else if elapsed_tick && events.is_empty() && !ctrl.hiding {
            dirty = true;
        }

        for ev in events {
            match ev {
                TermEvent::Quit => {
                    ctrl.closing = true;
                    return Ok(());
                }
                TermEvent::Resize => {
                    if !ctrl.hiding {
                        dirty = true;
                    }
                }
                TermEvent::GlyphProtocolVg => {
                    if !crate::theme::vg_rounded_cards_enabled() {
                        host.register_rounded_card_glyphs()?;
                        crate::theme::set_vg_rounded_cards(true);
                        if !ctrl.hiding {
                            dirty = true;
                        }
                    }
                }
                TermEvent::Interrupt => {
                    if ctrl.handle_interrupt() {
                        dirty = true;
                    }
                }
                TermEvent::Eot => {
                    if ctrl.handle_eot() {
                        dirty = true;
                    }
                }
                TermEvent::Key(ke) => {
                    if ctrl.handle_key(ke) {
                        dirty = true;
                    }
                }
                TermEvent::Text {
                    text,
                    bracketed_paste,
                } => {
                    if ctrl.handle_text(&text, bracketed_paste) {
                        dirty = true;
                    }
                }
                TermEvent::MouseMove { x, y } => {
                    if ctrl.handle_mouse_move(x, y) {
                        dirty = true;
                    }
                }
                TermEvent::MouseDrag { .. } | TermEvent::MouseUp { .. } => {}
                TermEvent::MouseLeave => {
                    if ctrl.hover_host.is_some()
                        || !ctrl.hover_left.is_empty()
                        || !ctrl.hover_detail.is_empty()
                        || !ctrl.hover_btn.is_empty()
                        || ctrl.hover_delete.is_some()
                    {
                        ctrl.clear_hover();
                        dirty = true;
                    }
                }
                TermEvent::MouseWheel { x, y, up } => {
                    if ctrl.handle_mouse_wheel(x, y, up) {
                        dirty = true;
                    }
                }
                TermEvent::MouseClick { x, y, btn } => {
                    if matches!(btn, MouseBtn::Left | MouseBtn::Right)
                        && ctrl.handle_click(x, y, btn == MouseBtn::Right)
                    {
                        dirty = true;
                    }
                }
                TermEvent::Boss(msg) => match *msg {
                    BossMessage::Snapshot(snap) => {
                        if ctrl.apply_snapshot(*snap) {
                            dirty = true;
                        }
                    }
                    BossMessage::Preview(preview) => {
                        if ctrl.apply_preview(preview) {
                            dirty = true;
                        }
                    }
                    BossMessage::Reply(reply) => {
                        if ctrl.apply_reply(reply) {
                            dirty = true;
                        }
                    }
                    BossMessage::Hidden => {
                        ctrl.begin_hide();
                        next_anim = None;
                    }
                    BossMessage::Bar(_) | BossMessage::Toast(_) => {}
                },
            }
            flush_actions(&mut host, &mut ctrl)?;
        }
    }
}

fn render_into(buf: &mut Buffer, area: Rect, ctrl: &HubController) -> FrameLayout {
    if !ctrl.has_snapshot {
        render_loading_frame(buf, area, ctrl.anim_frame)
    } else {
        render_frame(buf, area, ctrl)
    }
}

fn flush_actions(host: &mut TuiHost, ctrl: &mut HubController) -> io::Result<()> {
    for act in ctrl.take_actions() {
        host.emit_action(&act)?;
    }
    Ok(())
}
