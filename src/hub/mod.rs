pub mod model;
pub mod peek;
pub mod state;
pub mod tiles;
pub mod ui;

use crate::hub::model::FocusCol;
use crate::hub::state::{HubController, HubFxEvent};
use crate::hub::ui::{FrameLayout, render_frame, render_loading_frame};
use crate::protocol::BossMessage;
use crate::terminal::{MouseBtn, TermEvent, TuiHost};
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Position, Rect},
    style::Color,
};
use serde_json::json;
use std::io;
use std::time::{Duration, Instant};
use tachyonfx::{CellFilter, Effect, EffectManager, Interpolation, fx};

const ANIM_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum FxKey {
    #[default]
    Open,
    FocusCol,
    SectionRule,
    MachineSwap,
    CardGlint,
    DetailSwap,
    Bar,
    StatusNote,
    Peek,
    ActionPulse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SweepAxis {
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
    Diagonal,
    RadialOut,
}

fn axis_coord(pos: Position, area: Rect, axis: SweepAxis) -> f64 {
    let w = area.width.saturating_sub(1).max(1) as f64;
    let h = area.height.saturating_sub(1).max(1) as f64;
    let nx = (pos.x.saturating_sub(area.x) as f64 / w).clamp(0.0, 1.0);
    let ny = (pos.y.saturating_sub(area.y) as f64 / h).clamp(0.0, 1.0);
    match axis {
        SweepAxis::LeftToRight => nx,
        SweepAxis::RightToLeft => 1.0 - nx,
        SweepAxis::TopToBottom => ny,
        SweepAxis::BottomToTop => 1.0 - ny,
        SweepAxis::Diagonal => (0.62 * nx + 0.38 * ny).clamp(0.0, 1.0),
        SweepAxis::RadialOut => {
            let dx = (nx - 0.5) * 2.0;
            let dy = (ny - 0.5) * 2.0;
            ((dx * dx + dy * dy).sqrt() / std::f64::consts::SQRT_2).clamp(0.0, 1.0)
        }
    }
}

/// Translucency-safe directional glass reveal.
/// Never modifies `Color::Reset` backgrounds so Kitty's glass transparency stays intact.
fn glass_reveal(
    area: Rect,
    from_color: Color,
    crest_color: Option<Color>,
    duration_ms: u32,
    axis: SweepAxis,
) -> Effect {
    fx::effect_fn((), (duration_ms, Interpolation::CubicOut), move |_, ctx, cells| {
        let t = ctx.alpha() as f64;
        let feather = 0.28;
        let head = t * (1.0 + feather);
        for (pos, cell) in cells {
            let u = axis_coord(pos, ctx.area, axis);
            let p = ((head - u) / feather).clamp(0.0, 1.0);
            if p >= 0.999 {
                continue;
            }
            let crest = (1.0 - ((p - 0.65).abs() / 0.35)).max(0.0);
            if cell.fg != Color::Reset {
                let mut fg = T::mix_rgb(from_color, cell.fg, p);
                if let Some(cc) = crest_color
                    && crest > 0.0
                {
                    fg = T::mix_rgb(fg, cc, crest * crest * 0.44);
                }
                cell.set_fg(fg);
            }
            if cell.bg != Color::Reset {
                cell.set_bg(T::mix_rgb(from_color, cell.bg, p));
            }
        }
    })
    .with_area(area)
}

/// Translucency-safe specular highlight sheen gliding smoothly across `area`.
fn glass_glint(
    area: Rect,
    tint: Color,
    fg_strength: f64,
    bg_strength: f64,
    duration_ms: u32,
    axis: SweepAxis,
) -> Effect {
    fx::effect_fn((), (duration_ms, Interpolation::QuadOut), move |_, ctx, cells| {
        let t = ctx.alpha() as f64;
        let band = 0.38;
        let center = t * (1.0 + band) - band * 0.5;
        let env = (1.0 - (2.0 * t - 1.0).powi(4)).max(0.0);
        if env <= 0.005 {
            return;
        }
        for (pos, cell) in cells {
            let u = axis_coord(pos, ctx.area, axis);
            let d = ((u - center).abs() / (band * 0.5)).min(1.0);
            let wave = 0.5 * (1.0 + (d * std::f64::consts::PI).cos()) * env;
            if wave <= 0.01 {
                continue;
            }
            if fg_strength > 0.0 && cell.fg != Color::Reset {
                cell.set_fg(T::mix_rgb(cell.fg, tint, wave * fg_strength));
            }
            if bg_strength > 0.0 && cell.bg != Color::Reset {
                cell.set_bg(T::mix_rgb(cell.bg, tint, wave * bg_strength));
            }
        }
    })
    .with_area(area)
}

/// Specular sheen constrained strictly to the 1-cell outer border perimeter of `area`.
fn border_glint(area: Rect, tint: Color, duration_ms: u32, axis: SweepAxis) -> Effect {
    glass_glint(area, tint, 0.85, 0.0, duration_ms, axis)
        .with_filter(CellFilter::Outer(Margin::new(1, 1)))
}

/// Translucency-safe multi-beat pulse flash (e.g. validation errors on the prompt bar).
fn glass_pulse(
    area: Rect,
    tint: Color,
    fg_strength: f64,
    bg_strength: f64,
    duration_ms: u32,
    pulses: u8,
) -> Effect {
    let beats = pulses.max(1) as f64;
    fx::effect_fn((), (duration_ms, Interpolation::Linear), move |_, ctx, cells| {
        let t = ctx.alpha() as f64;
        let wave = (t * std::f64::consts::PI * beats).sin().abs() * (1.0 - t * 0.35);
        if wave <= 0.01 {
            return;
        }
        for (_, cell) in cells {
            if fg_strength > 0.0 && cell.fg != Color::Reset {
                cell.set_fg(T::mix_rgb(cell.fg, tint, wave * fg_strength));
            }
            if bg_strength > 0.0 && cell.bg != Color::Reset {
                cell.set_bg(T::mix_rgb(cell.bg, tint, wave * bg_strength));
            }
        }
    })
    .with_area(area)
}

fn non_empty(rect: Rect, bounds: Rect) -> Option<Rect> {
    let r = rect.intersection(bounds);
    (r.width > 0 && r.height > 0).then_some(r)
}

fn column_frame_rect(col: FocusCol, ctrl: &HubController, area: Rect) -> Option<Rect> {
    let hm = &ctrl.hit_map;
    let frame_h = hm.body_y1.saturating_add(1).min(area.height);
    if frame_h == 0 {
        return None;
    }
    let (x0, x1) = match col {
        FocusCol::Rail if hm.rail_x1 > hm.rail_x0 => {
            (hm.rail_x0.saturating_sub(1), hm.rail_x1.saturating_add(1))
        }
        FocusCol::Right if hm.right_x1 > hm.right_x0 => {
            (hm.right_x0.saturating_sub(1), hm.right_x1.saturating_add(1))
        }
        _ if hm.left_x1 > hm.left_x0 => {
            (hm.left_x0.saturating_sub(1), hm.left_x1.saturating_add(1))
        }
        _ => return None,
    };
    non_empty(Rect::new(x0, 0, x1.saturating_sub(x0), frame_h), area)
}

fn queue_fx_events(
    effects: &mut EffectManager<FxKey>,
    events: Vec<HubFxEvent>,
    area: Rect,
    ctrl: &HubController,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let hm = &ctrl.hit_map;
    for ev in events {
        match ev {
            HubFxEvent::Open => {
                let eff = fx::parallel(&[
                    glass_reveal(area, T::BASE, Some(T::CYAN), 280, SweepAxis::Diagonal),
                    border_glint(area, T::TEXT, 320, SweepAxis::Diagonal),
                ]);
                effects.add_unique_effect(FxKey::Open, eff);
            }
            HubFxEvent::FocusCol { col, dir } => {
                if let Some(cr) = column_frame_rect(col, ctrl, area) {
                    let axis = if dir < 0 {
                        SweepAxis::RightToLeft
                    } else {
                        SweepAxis::LeftToRight
                    };
                    effects.add_unique_effect(
                        FxKey::FocusCol,
                        border_glint(cr, T::TEXT, 230, axis),
                    );
                }
            }
            HubFxEvent::SectionSwitch { to_inbox } => {
                if hm.left_x1 > hm.left_x0 {
                    let lw = hm.left_x1 - hm.left_x0;
                    let rule_y = if to_inbox {
                        hm.inbox_div_y.unwrap_or(0)
                    } else {
                        0
                    };
                    let mut list = Vec::new();
                    if let Some(rule) = non_empty(Rect::new(hm.left_x0, rule_y, lw, 1), area) {
                        list.push(glass_glint(
                            rule,
                            T::TEXT,
                            0.85,
                            0.0,
                            230,
                            SweepAxis::LeftToRight,
                        ));
                    }
                    let (sec_y0, sec_y1) = if to_inbox {
                        (
                            hm.inbox_div_y.map_or(1, |d| d.saturating_add(1)),
                            hm.body_y1,
                        )
                    } else {
                        (1, hm.inbox_div_y.unwrap_or(hm.body_y1))
                    };
                    if let Some(sec) = non_empty(
                        Rect::new(hm.left_x0, sec_y0, lw, sec_y1.saturating_sub(sec_y0)),
                        area,
                    ) {
                        list.push(glass_glint(
                            sec,
                            T::CYAN,
                            0.30,
                            0.18,
                            200,
                            SweepAxis::TopToBottom,
                        ));
                    }
                    if !list.is_empty() {
                        effects.add_unique_effect(FxKey::SectionRule, fx::parallel(&list));
                    }
                }
            }
            HubFxEvent::MachineSwitch { dir } => {
                let axis = if dir < 0 {
                    SweepAxis::LeftToRight
                } else {
                    SweepAxis::RightToLeft
                };
                let mut list = Vec::new();
                let x0 = hm.left_x0;
                let x1 = hm.right_x1.max(hm.left_x1);
                if let Some(body) = non_empty(
                    Rect::new(
                        x0,
                        1,
                        x1.saturating_sub(x0),
                        hm.body_y1.saturating_sub(1),
                    ),
                    area,
                ) {
                    list.push(glass_reveal(body, T::BASE, Some(T::MAUVE), 230, axis));
                }
                let rail_target = hm.selected_rail_rect.and_then(|r| non_empty(r, area)).or_else(
                    || {
                        (hm.left_x1 > hm.left_x0)
                            .then(|| Rect::new(hm.left_x0, 0, hm.left_x1 - hm.left_x0, 1))
                            .and_then(|r| non_empty(r, area))
                    },
                );
                if let Some(rt) = rail_target {
                    list.push(glass_glint(
                        rt,
                        T::TEXT,
                        0.68,
                        0.32,
                        240,
                        SweepAxis::LeftToRight,
                    ));
                }
                if !list.is_empty() {
                    effects.add_unique_effect(FxKey::MachineSwap, fx::parallel(&list));
                }
            }
            HubFxEvent::RowSelect { dir } => {
                if let Some(card) = hm.selected_left_rect.and_then(|r| non_empty(r, area)) {
                    effects.add_unique_effect(
                        FxKey::CardGlint,
                        glass_glint(card, T::TEXT, 0.56, 0.28, 190, SweepAxis::LeftToRight),
                    );
                }
                if hm.right_x1 > hm.right_x0
                    && let Some(detail) = non_empty(
                        Rect::new(
                            hm.right_x0,
                            1,
                            hm.right_x1 - hm.right_x0,
                            hm.body_y1.saturating_sub(1),
                        ),
                        area,
                    )
                {
                    let axis = if dir < 0 {
                        SweepAxis::BottomToTop
                    } else {
                        SweepAxis::TopToBottom
                    };
                    effects.add_unique_effect(
                        FxKey::DetailSwap,
                        glass_reveal(detail, T::BASE, None, 165, axis),
                    );
                }
            }
            HubFxEvent::TileSelect { dir } => {
                if let Some(tile) = hm.tiles.get(ctrl.detail_sel_idx)
                    && let Some(tr) = non_empty(tile.rect, area)
                {
                    let axis = if dir < 0 {
                        SweepAxis::RightToLeft
                    } else {
                        SweepAxis::LeftToRight
                    };
                    effects.add_unique_effect(
                        FxKey::CardGlint,
                        glass_glint(tr, T::TEXT, 0.62, 0.34, 190, axis),
                    );
                }
            }
            HubFxEvent::BarOpen { accent } => {
                if let Some(bar_rect) = non_empty(
                    Rect::new(
                        0,
                        hm.sep_y,
                        area.width,
                        hm.bar_y.saturating_sub(hm.sep_y).saturating_add(1),
                    ),
                    area,
                ) {
                    let eff = fx::parallel(&[
                        glass_reveal(bar_rect, T::BASE, Some(accent), 210, SweepAxis::LeftToRight),
                        glass_glint(bar_rect, accent, 0.52, 0.24, 240, SweepAxis::LeftToRight),
                    ]);
                    effects.add_unique_effect(FxKey::Bar, eff);
                }
            }
            HubFxEvent::BarError => {
                if let Some(bar_rect) = non_empty(
                    Rect::new(
                        0,
                        hm.sep_y,
                        area.width,
                        hm.bar_y.saturating_sub(hm.sep_y).saturating_add(1),
                    ),
                    area,
                ) {
                    effects.add_unique_effect(
                        FxKey::Bar,
                        glass_pulse(bar_rect, T::RED, 0.85, 0.45, 300, 2),
                    );
                }
            }
            HubFxEvent::BarClose => {
                if let Some(bar_rect) = non_empty(
                    Rect::new(
                        0,
                        hm.sep_y,
                        area.width,
                        hm.bar_y.saturating_sub(hm.sep_y).saturating_add(1),
                    ),
                    area,
                ) {
                    effects.add_unique_effect(
                        FxKey::Bar,
                        glass_glint(bar_rect, T::CYAN, 0.36, 0.16, 170, SweepAxis::LeftToRight),
                    );
                }
            }
            HubFxEvent::StatusNote { is_error } => {
                if let Some(bot_rect) = non_empty(Rect::new(0, hm.bot_y, area.width, 1), area) {
                    let eff = if is_error {
                        glass_pulse(bot_rect, T::RED, 0.90, 0.0, 280, 2)
                    } else {
                        glass_glint(bot_rect, T::CYAN, 0.82, 0.0, 240, SweepAxis::LeftToRight)
                    };
                    effects.add_unique_effect(FxKey::StatusNote, eff);
                }
            }
            HubFxEvent::PeekEnter => {
                let eff = fx::parallel(&[
                    glass_reveal(area, T::BASE, Some(T::CYAN), 240, SweepAxis::RadialOut),
                    border_glint(area, T::TEXT, 290, SweepAxis::Diagonal),
                ]);
                effects.add_unique_effect(FxKey::Peek, eff);
            }
            HubFxEvent::PeekTyping { entering } => {
                let col = if entering { T::GREEN } else { T::CYAN };
                let axis = if entering {
                    SweepAxis::LeftToRight
                } else {
                    SweepAxis::RightToLeft
                };
                let mut list = vec![border_glint(area, col, 260, axis)];
                if let Some(top) = non_empty(Rect::new(0, 0, area.width, 1), area) {
                    list.push(glass_glint(top, T::TEXT, 0.72, 0.0, 240, axis));
                }
                effects.add_unique_effect(FxKey::Peek, fx::parallel(&list));
            }
            HubFxEvent::PeekExit => {
                effects.add_unique_effect(
                    FxKey::Open,
                    glass_reveal(area, T::BASE, Some(T::CYAN), 190, SweepAxis::RadialOut),
                );
            }
            HubFxEvent::OptimisticAction { accent } => {
                let target = match ctrl.focus_col {
                    FocusCol::Rail => hm.selected_rail_rect,
                    FocusCol::Right => hm.tiles.get(ctrl.detail_sel_idx).map(|t| t.rect),
                    FocusCol::Middle => hm.selected_left_rect,
                }
                .and_then(|r| non_empty(r, area))
                .or_else(|| {
                    non_empty(
                        Rect::new(
                            hm.left_x0,
                            1,
                            hm.left_x1.saturating_sub(hm.left_x0),
                            hm.body_y1.saturating_sub(1),
                        ),
                        area,
                    )
                });
                if let Some(tr) = target {
                    effects.add_unique_effect(
                        FxKey::ActionPulse,
                        glass_glint(tr, accent, 0.65, 0.35, 240, SweepAxis::LeftToRight),
                    );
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
    let mut last_fx_tick = Instant::now();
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
            ctrl.commit_render(
                layout.hit_map,
                layout.rail_scroll,
                layout.tree_scroll,
                layout.agent_scroll,
            );

            let was_running = effects.is_running();
            let pending_fx = ctrl.take_fx_events();
            if !pending_fx.is_empty() {
                queue_fx_events(&mut effects, pending_fx, area, &ctrl);
            }
            let now = Instant::now();
            if effects.is_running() {
                let dt = if was_running {
                    now.saturating_duration_since(last_fx_tick)
                        .clamp(Duration::from_millis(1), Duration::from_millis(50))
                } else {
                    Duration::from_millis(16)
                };
                effects.process_effects(dt, &mut scratch, area);
            }
            last_fx_tick = now;

            let cursor_xy = layout.cursor_xy;
            host.draw_frame(cursor_xy, |f| {
                let dst = f.buffer_mut();
                let copy_area = dst.area.intersection(scratch.area);
                for y in copy_area.top()..copy_area.bottom() {
                    for x in copy_area.left()..copy_area.right() {
                        dst[(x, y)] = scratch[(x, y)].clone();
                    }
                }
            })?;
            dirty = false;
        }

        let active_anim = !ctrl.hiding && (ctrl.needs_animation() || effects.is_running());
        if active_anim {
            if next_anim.is_none() {
                next_anim = Some(Instant::now() + ANIM_INTERVAL);
            }
        } else {
            next_anim = None;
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
            if ctrl.needs_animation() {
                ctrl.advance_anim();
            }
            if !ctrl.hiding && (ctrl.needs_animation() || effects.is_running()) {
                next_anim = Some(Instant::now() + ANIM_INTERVAL);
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
                    if ctrl.hover_rail.is_some()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{SnapshotMessage, StatusEntry};

    #[test]
    fn glass_shaders_preserve_reset_backgrounds_and_complete() {
        let area = Rect::new(0, 0, 80, 20);
        let mut buf = Buffer::empty(area);
        // Set one transparent text cell (bg == Reset) and one opaque card cell (bg == TILE_BG).
        buf[(2, 2)]
            .set_symbol("╭")
            .set_fg(T::CYAN)
            .set_bg(Color::Reset);
        buf[(10, 5)]
            .set_symbol("A")
            .set_fg(T::TEXT)
            .set_bg(T::TILE_BG);

        let mut effects: EffectManager<FxKey> = EffectManager::default();
        effects.add_unique_effect(
            FxKey::Open,
            fx::parallel(&[
                glass_reveal(area, T::BASE, Some(T::CYAN), 200, SweepAxis::Diagonal),
                border_glint(area, T::TEXT, 220, SweepAxis::Diagonal),
            ]),
        );
        assert!(effects.is_running());

        for _ in 0..8 {
            let mut frame_buf = buf.clone();
            effects.process_effects(Duration::from_millis(33), &mut frame_buf, area);
            // Transparent cell MUST keep Color::Reset background on every single frame!
            assert_eq!(frame_buf[(2, 2)].bg, Color::Reset);
            assert_eq!(frame_buf[(0, 10)].bg, Color::Reset);
        }
        assert!(!effects.is_running());
    }

    #[test]
    fn bracket_machine_jump_emits_directional_machine_switch_fx() {
        use std::collections::HashMap;
        let mut ctrl = HubController::new("tree");
        let snap = SnapshotMessage {
            entries: vec![
                StatusEntry {
                    key: "session:dev".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "dev".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:prod".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:prod".into(),
                    ..Default::default()
                },
            ],
            session_panes: HashMap::new(),
            session_tabs: HashMap::new(),
            machines: vec![("vps".into(), "connected".into())],
            error: String::new(),
            shown: true,
            view: Some("tree".into()),
            current_session: "dev".into(),
        };
        assert!(ctrl.apply_snapshot(snap));
        assert_eq!(ctrl.take_fx_events(), vec![HubFxEvent::Open]);

        // Render once so HitMap has real column & card coordinates.
        let area = Rect::new(0, 0, 100, 24);
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, &ctrl);
        ctrl.commit_render(
            layout.hit_map,
            layout.rail_scroll,
            layout.tree_scroll,
            layout.agent_scroll,
        );
        assert!(ctrl.hit_map.selected_rail_rect.is_some());
        assert!(ctrl.hit_map.selected_left_rect.is_some());

        // `]` jumps from local -> vps with dir = +1 while keeping Middle focus.
        assert!(ctrl.handle_char(']'));
        assert_eq!(ctrl.active_machine, "vps");
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        assert_eq!(
            ctrl.take_fx_events(),
            vec![HubFxEvent::MachineSwitch { dir: 1 }]
        );

        // `[` jumps back vps -> local with dir = -1.
        assert!(ctrl.handle_char('['));
        assert_eq!(ctrl.active_machine, "");
        assert_eq!(ctrl.focus_col, FocusCol::Middle);
        let evs = ctrl.take_fx_events();
        assert_eq!(evs, vec![HubFxEvent::MachineSwitch { dir: -1 }]);

        // Focus Rail (`h`), open prompt (`a`), trigger validation error on duplicate name -> FX fire cleanly.
        assert!(ctrl.handle_char('h'));
        assert_eq!(
            ctrl.take_fx_events(),
            vec![HubFxEvent::FocusCol {
                col: FocusCol::Rail,
                dir: -1
            }]
        );
        assert!(ctrl.handle_char('l'));
        assert_eq!(
            ctrl.take_fx_events(),
            vec![HubFxEvent::FocusCol {
                col: FocusCol::Middle,
                dir: 1
            }]
        );
        assert!(ctrl.handle_char('a'));
        assert_eq!(
            ctrl.take_fx_events(),
            vec![HubFxEvent::BarOpen { accent: T::GREEN }]
        );
        assert!(ctrl.handle_text("dev", false));
        assert!(ctrl.submit_prompt());
        let err_evs = ctrl.take_fx_events();
        assert_eq!(err_evs, vec![HubFxEvent::BarError]);

        // Queueing FX events onto EffectManager runs without panicking and preserves transparency.
        let mut effects: EffectManager<FxKey> = EffectManager::default();
        queue_fx_events(&mut effects, evs, area, &ctrl);
        queue_fx_events(&mut effects, err_evs, area, &ctrl);
        assert!(effects.is_running());
        effects.process_effects(Duration::from_millis(33), &mut buf, area);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
    }
}
