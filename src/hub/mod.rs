pub mod model;
pub mod peek;
pub mod state;
pub mod tiles;
pub mod ui;

use crate::hub::state::{HubController, HubFxEvent};
use crate::hub::ui::{FrameLayout, render_frame, render_loading_frame};
use crate::protocol::{BossMessage, HUB_VIEW_INBOX};
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect};
use serde_json::json;
use std::io;
use std::time::{Duration, Instant};
use tachyonfx::{
    EffectManager, Interpolation, fx,
    pattern::{RadialPattern, SweepPattern},
};

const ANIM_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum FxKey {
    #[default]
    Open,
    FocusSweep,
    HostSwap,
    Modal,
    Peek,
    Toast,
}

fn queue_fx_events(
    effects: &mut EffectManager<FxKey>,
    events: Vec<HubFxEvent>,
    area: Rect,
    ctrl: &HubController,
) {
    let hm = &ctrl.hit_map;
    for ev in events {
        match ev {
            HubFxEvent::Open => {
                if area.width > 0 && area.height > 0 {
                    let eff = fx::fade_from_fg(T::BASE, (200, Interpolation::CubicOut))
                        .with_pattern(SweepPattern::up_to_down(6))
                        .with_area(area);
                    effects.add_unique_effect(FxKey::Open, eff);
                }
            }
            HubFxEvent::FocusLeft => {
                let p = hm.left_panel;
                if p.width > 0 && p.height > 0 {
                    let rule_y = if ctrl.focused_pane == HUB_VIEW_INBOX {
                        hm.inbox_div_y.unwrap_or(p.y)
                    } else {
                        p.y
                    };
                    let line = Rect::new(p.x, rule_y, p.width, 1).intersection(area);
                    if line.width > 0 {
                        let eff = fx::fade_from_fg(T::SURFACE1, (190, Interpolation::CubicOut))
                            .with_pattern(SweepPattern::left_to_right(8))
                            .with_area(line);
                        effects.add_unique_effect(FxKey::FocusSweep, eff);
                    }
                }
            }
            HubFxEvent::FocusRight => {
                let p = hm.right_panel;
                if p.width > 0 && p.height > 0 {
                    let line = Rect::new(p.x, p.y, p.width, 1).intersection(area);
                    if line.width > 0 {
                        let eff = fx::fade_from_fg(T::SURFACE1, (190, Interpolation::CubicOut))
                            .with_pattern(SweepPattern::left_to_right(8))
                            .with_area(line);
                        effects.add_unique_effect(FxKey::FocusSweep, eff);
                    }
                }
            }
            HubFxEvent::HostSwitch => {
                let y0 = hm.body_y0.saturating_add(1);
                let h = hm.body_y1.saturating_sub(y0);
                let w = area.width.saturating_sub(2);
                if w > 0 && h > 0 {
                    let body = Rect::new(1, y0, w, h).intersection(area);
                    let eff = fx::fade_from_fg(T::BASE, (170, Interpolation::CubicOut))
                        .with_pattern(SweepPattern::left_to_right(10))
                        .with_area(body);
                    effects.add_unique_effect(FxKey::HostSwap, eff);
                }
            }
            HubFxEvent::ModalOpen => {
                if let Some(mr) = hm.modal_rect {
                    let clipped = mr.intersection(area);
                    if clipped.width > 0 && clipped.height > 0 {
                        let eff = fx::fade_from_fg(T::BASE, (180, Interpolation::CubicOut))
                            .with_pattern(RadialPattern::center().with_transition_width(12.0))
                            .with_area(clipped);
                        effects.add_unique_effect(FxKey::Modal, eff);
                    }
                }
            }
            HubFxEvent::ModalError => {
                if let Some(mr) = hm.modal_rect {
                    let clipped = mr.intersection(area);
                    if clipped.width > 0 && clipped.height > 0 {
                        let eff = fx::fade_from_fg(T::RED, (260, Interpolation::QuadOut))
                            .with_area(clipped);
                        effects.add_unique_effect(FxKey::Modal, eff);
                    }
                }
            }
            HubFxEvent::PeekEnter | HubFxEvent::PeekTyping => {
                if area.width > 0 && area.height > 0 {
                    let top = Rect::new(0, 0, area.width, 1);
                    let eff = fx::fade_from_fg(T::SURFACE1, (180, Interpolation::CubicOut))
                        .with_pattern(SweepPattern::left_to_right(12))
                        .with_area(top);
                    effects.add_unique_effect(FxKey::Peek, eff);
                }
            }
            HubFxEvent::Toast => {
                let toast_y = if ctrl.machines.len() > 1 { 1 } else { 0 };
                let tw = (area.width / 2).max(1);
                let tx = area.width.saturating_sub(tw);
                let rect = Rect::new(tx, toast_y, tw, 1).intersection(area);
                if rect.width > 0 && rect.height > 0 {
                    let eff = fx::fade_from_fg(T::BASE, (200, Interpolation::CubicOut))
                        .with_pattern(SweepPattern::right_to_left(10))
                        .with_area(rect);
                    effects.add_unique_effect(FxKey::Toast, eff);
                }
            }
        }
    }
}

pub fn run(initial_view: &str) -> io::Result<()> {
    let mut host = TuiHost::enter(true)?;
    host.set_pointer_hand(true)?;

    let mut ctrl = HubController::new(initial_view);
    let mut effects: EffectManager<FxKey> = EffectManager::default();
    let mut last_fx_tick: Option<Instant> = None;
    let mut next_anim: Option<Instant> = None;
    let mut dirty = true;

    host.emit_action(&json!({ "action": "ready" }))?;

    loop {
        if dirty && !ctrl.hiding {
            let area = Rect::new(0, 0, host.geom.cols, host.geom.rows);
            let mut scratch = Buffer::empty(area);
            let mut layout = render_into(&mut scratch, area, &ctrl);
            if ctrl.has_snapshot && ctrl.clamp_after_render(&layout.hit_map) {
                scratch.reset();
                layout = render_into(&mut scratch, area, &ctrl);
            }
            ctrl.commit_render(layout.hit_map, layout.tree_scroll, layout.agent_scroll);

            let fx_events = ctrl.take_fx_events();
            let was_running = effects.is_running();
            if !fx_events.is_empty() {
                queue_fx_events(&mut effects, fx_events, area, &ctrl);
            }
            let now = Instant::now();
            let fx_dt = if was_running {
                last_fx_tick
                    .map(|t| now.saturating_duration_since(t).min(Duration::from_millis(66)))
                    .unwrap_or(Duration::ZERO)
            } else {
                Duration::ZERO
            };
            if effects.is_running() {
                last_fx_tick = Some(now);
            } else {
                last_fx_tick = None;
            }

            let cursor_xy = layout.cursor_xy;
            host.draw_frame(cursor_xy, |f| {
                let dst = f.buffer_mut();
                let copy_area = dst.area.intersection(scratch.area);
                for y in copy_area.top()..copy_area.bottom() {
                    for x in copy_area.left()..copy_area.right() {
                        dst[(x, y)] = scratch[(x, y)].clone();
                    }
                }
                if effects.is_running() {
                    effects.process_effects(fx_dt, dst, copy_area);
                }
            })?;
            dirty = false;
        }

        let animating = ctrl.needs_animation() || effects.is_running();
        if animating {
            if next_anim.is_none() {
                next_anim = Some(Instant::now() + ANIM_INTERVAL);
            }
        } else {
            next_anim = None;
            last_fx_tick = None;
        }

        flush_actions(&mut host, &mut ctrl)?;

        let mut elapsed_tick = false;
        let timeout = if let Some(deadline) = next_anim {
            Some(deadline.saturating_duration_since(Instant::now()))
        } else if !ctrl.hiding && !ctrl.closing && ctrl.has_snapshot {
            let t = ui::elapsed_refresh_interval(&ctrl.snapshot);
            elapsed_tick = t.is_some();
            t
        } else {
            None
        };
        let events = host.poll_events(timeout)?;

        if let Some(deadline) = next_anim
            && Instant::now() >= deadline
        {
            if ctrl.needs_animation() || effects.is_running() {
                if ctrl.needs_animation() {
                    ctrl.advance_anim();
                }
                next_anim = Some(Instant::now() + ANIM_INTERVAL);
                dirty = true;
            } else {
                next_anim = None;
                last_fx_tick = None;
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
                TermEvent::MouseWheel { x, up, .. } => {
                    if ctrl.handle_mouse_wheel(x, up) {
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
                    BossMessage::Reply(reply) => {
                        if ctrl.apply_reply(reply) {
                            dirty = true;
                        }
                    }
                    BossMessage::Peek(peek) => {
                        if ctrl.apply_peek(peek) {
                            dirty = true;
                        }
                    }
                    BossMessage::Hidden => {
                        ctrl.begin_hide();
                        effects = EffectManager::default();
                        last_fx_tick = None;
                        next_anim = None;
                    }
                    BossMessage::Bar(_) => {}
                },
            }
            flush_actions(&mut host, &mut ctrl)?;
        }
    }
}

fn render_into(buf: &mut Buffer, area: Rect, ctrl: &HubController) -> FrameLayout {
    if !ctrl.has_snapshot {
        render_loading_frame(buf, area, ctrl.focused_pane, ctrl.anim_frame)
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
