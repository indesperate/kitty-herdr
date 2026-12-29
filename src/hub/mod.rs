mod activity;
mod ansi;
mod model;
mod pending;
mod search;
mod state;
mod tiles;
mod ui;

use crate::protocol::{BossMessage, HubAction};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme::ANIM_INTERVAL;
use model::FrameLayout;
use ratatui::{buffer::Buffer, layout::Rect};
use state::HubController;
use std::io;
use std::time::Instant;
use ui::{render_frame, render_loading_frame};

pub(crate) fn run(initial_view: &str) -> io::Result<()> {
    let mut host = TuiHost::enter(true)?;
    host.set_default_bg(crate::theme::BASE)?;
    host.set_pointer_hand(true)?;

    let mut ctrl = HubController::new(initial_view);
    let mut next_anim = None;
    let mut next_elapsed = None;
    let mut dirty = true;

    host.emit_action(&HubAction::Ready)?;

    loop {
        if dirty && !ctrl.hiding {
            let apc = ctrl.prepare_badged_icons(host.cell_aspect_ratio());
            host.write_raw(&apc)?;
            host.draw_frame(|f| {
                let area = f.area();
                let mut layout = render_into(f.buffer_mut(), area, &ctrl);
                if ctrl.has_snapshot && ctrl.clamp_after_render(&layout.hit_map) {
                    f.buffer_mut().reset();
                    layout = render_into(f.buffer_mut(), area, &ctrl);
                }
                ctrl.commit_render(layout)
            })?;
            dirty = false;
            // Keep an absolute deadline: unrelated mouse events shouldn't
            // postpone the elapsed-time refresh indefinitely.
            next_elapsed =
                ui::elapsed_refresh_interval(&ctrl).map(|interval| Instant::now() + interval);
        }

        flush_actions(&mut host, &mut ctrl)?;
        let now = Instant::now();
        if ctrl.needs_animation() {
            next_anim.get_or_insert(now + ANIM_INTERVAL);
        } else {
            next_anim = None;
        }
        if ctrl.hiding {
            next_elapsed = None;
        }
        let toast = ctrl.toast_next_deadline(now);
        let timeout = [next_anim, next_elapsed, toast]
            .into_iter()
            .flatten()
            .min()
            .map(|deadline| deadline.saturating_duration_since(now));
        let events = host.poll_events(timeout)?;
        let wake = Instant::now();
        if toast.is_some_and(|t| wake >= t) {
            ctrl.tick_toast(wake);
            dirty = true;
        }
        if next_anim.is_some_and(|t| wake >= t) {
            ctrl.advance_anim();
            next_anim = Some(wake + ANIM_INTERVAL);
            dirty = true;
        }
        if next_elapsed.is_some_and(|t| wake >= t) {
            dirty = true;
        }
        for event in events {
            dirty |= match event {
                TermEvent::Quit => return Ok(()),
                TermEvent::Boss(msg) => match *msg {
                    BossMessage::Snapshot(snap) => ctrl.apply_snapshot(*snap),
                    BossMessage::Preview(preview) => ctrl.apply_preview(preview),
                    BossMessage::Reply(reply) => ctrl.apply_reply(reply),
                    BossMessage::Hidden => {
                        ctrl.begin_hide();
                        false
                    }
                    BossMessage::Bar(_)
                    | BossMessage::Toast(_)
                    | BossMessage::Transfer(_)
                    | BossMessage::RemoteFile(_) => false,
                },
                _ if ctrl.hiding => false,
                TermEvent::Resize => true,
                TermEvent::Interrupt => ctrl.handle_interrupt(),
                TermEvent::Eot => ctrl.handle_eot(),
                TermEvent::Key(key) => ctrl.handle_key(key),
                TermEvent::Text {
                    text,
                    bracketed_paste,
                } => ctrl.handle_text(&text, bracketed_paste),
                TermEvent::MouseMove { x, y } => ctrl.handle_mouse_move(x, y),
                TermEvent::MouseLeave => ctrl.handle_mouse_leave(),
                TermEvent::MouseWheel { x, y, up } => ctrl.handle_mouse_wheel(x, y, up),
                TermEvent::MouseClick { x, y, btn } => {
                    matches!(btn, MouseBtn::Left | MouseBtn::Right)
                        && ctrl.handle_click(x, y, btn == MouseBtn::Right)
                }
                TermEvent::MouseDrag { .. } | TermEvent::MouseUp { .. } => false,
            };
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
