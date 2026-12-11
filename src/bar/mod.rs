pub mod ui;

use crate::bar::ui::{BarHit, BarHover, HitKind, is_animated, render_bar};
use crate::protocol::{BarState, BossMessage};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use serde_json::json;
use std::io;
use std::time::{Duration, Instant};

const ANIM_INTERVAL: Duration = Duration::from_millis(120);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(false)?;
    let mut state = BarState::default();
    let mut hover = BarHover::default();
    let mut hits: Vec<BarHit> = Vec::new();
    let mut frame: usize = 0;
    let mut last_empty_click: Option<Instant> = None;
    let mut next_anim: Option<Instant> = None;
    let mut dirty = true;

    host.emit_action(&json!({ "action": "bar_ready" }))?;

    loop {
        if dirty {
            host.draw_frame(None, |f| {
                let area = f.area();
                hits = render_bar(f.buffer_mut(), area, &state, hover, frame);
            })?;
            if is_animated(&state) {
                if next_anim.is_none() {
                    next_anim = Some(Instant::now() + ANIM_INTERVAL);
                }
            } else {
                next_anim = None;
            }
            dirty = false;
        }

        let timeout = next_anim.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let events = host.poll_events(timeout)?;

        if let Some(deadline) = next_anim
            && Instant::now() >= deadline
        {
            frame = (frame + 1) % 120;
            next_anim = Some(Instant::now() + ANIM_INTERVAL);
            dirty = true;
        }

        for ev in events {
            match ev {
                TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => return Ok(()),
                TermEvent::Resize => dirty = true,
                TermEvent::Boss(msg) => {
                    if let BossMessage::Bar(new_state) = *msg {
                        state = new_state;
                        if matches!(hover.kind, Some(HitKind::Tab | HitKind::Close)) {
                            if !state.tabs.iter().any(|t| t.tab_id == hover.tab_id) {
                                hover = BarHover::default();
                                host.set_pointer_hand(false)?;
                            } else if hover.kind == Some(HitKind::Close) && state.tabs.len() <= 1 {
                                hover.kind = Some(HitKind::Tab);
                            }
                        }
                        dirty = true;
                    }
                }
                TermEvent::MouseLeave => {
                    if hover.kind.is_some() {
                        hover = BarHover::default();
                        dirty = true;
                    }
                    host.set_pointer_hand(false)?;
                }
                TermEvent::MouseMove { x, y } => {
                    let hit = hit_at(&hits, x, y);
                    let next_hover = match hit {
                        Some(h) => BarHover {
                            kind: Some(h.kind),
                            tab_id: h.tab_id,
                        },
                        None => BarHover::default(),
                    };
                    host.set_pointer_hand(hit.is_some())?;
                    if next_hover != hover {
                        hover = next_hover;
                        dirty = true;
                    }
                }
                TermEvent::MouseWheel { up, .. } => {
                    host.emit_action(&json!({
                        "action": "cycle_tab",
                        "delta": if up { -1 } else { 1 },
                    }))?;
                }
                TermEvent::MouseClick { x, y, btn } => {
                    let hit = hit_at(&hits, x, y);
                    let Some(h) = hit else {
                        if btn == MouseBtn::Left {
                            let now = Instant::now();
                            if last_empty_click
                                .is_some_and(|t| now.duration_since(t) <= DOUBLE_CLICK_WINDOW)
                            {
                                last_empty_click = None;
                                host.emit_action(&json!({ "action": "new_tab" }))?;
                            } else {
                                last_empty_click = Some(now);
                            }
                        }
                        continue;
                    };
                    last_empty_click = None;
                    match h.kind {
                        HitKind::Session => match btn {
                            MouseBtn::Right => host
                                .emit_action(&json!({ "action": "toggle_hub", "view": "inbox" }))?,
                            MouseBtn::Left => host
                                .emit_action(&json!({ "action": "toggle_hub", "view": "tree" }))?,
                            _ => {}
                        },
                        HitKind::Alerts => {
                            if matches!(btn, MouseBtn::Left | MouseBtn::Right) {
                                host.emit_action(
                                    &json!({ "action": "toggle_hub", "view": "inbox" }),
                                )?;
                            }
                        }
                        HitKind::NewTab => {
                            if btn == MouseBtn::Left {
                                host.emit_action(&json!({ "action": "new_tab" }))?;
                            }
                        }
                        HitKind::Close => {
                            if matches!(btn, MouseBtn::Left | MouseBtn::Middle) {
                                host.emit_action(
                                    &json!({ "action": "close_tab", "tab_id": h.tab_id }),
                                )?;
                            }
                        }
                        HitKind::Tab => match btn {
                            MouseBtn::Middle => host.emit_action(
                                &json!({ "action": "close_tab", "tab_id": h.tab_id }),
                            )?,
                            MouseBtn::Left => host.emit_action(
                                &json!({ "action": "focus_tab", "tab_id": h.tab_id }),
                            )?,
                            _ => {}
                        },
                    }
                }
                _ => {}
            }
        }
    }
}

fn hit_at(hits: &[BarHit], x: u16, y: u16) -> Option<BarHit> {
    if y != 0 {
        return None;
    }
    hits.iter().copied().find(|h| x >= h.x0 && x < h.x1)
}
