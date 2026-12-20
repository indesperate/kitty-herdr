use super::{
    FrameView, format_elapsed, is_unseen_attention, scroll_indicator_spans, summary_icon_span,
};
use crate::hub::model::{
    CLOSE_SLOT, CLOSE_SLOT_BLANK, DELETE_MIN_W, DELETE_RESERVE_W, DeleteTarget, FocusCol, Hit,
    HitMap, LeftRow, highest_status, other_left_pane, tucked_hidden_count,
};
use crate::protocol::HUB_VIEW_SESSIONS;
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::{Color, Style},
    text::Span,
};

fn icon_rule_spans(
    width: usize,
    icon: &'static str,
    icon_col: Color,
    icon_bold: bool,
    rule_col: Color,
) -> Vec<Span<'static>> {
    let extra = usize::from(!icon.ends_with(' '));
    let iw = T::display_width(icon);
    if width < 2 + iw + extra {
        return vec![T::span_fg("─".repeat(width), rule_col)];
    }
    let mut segs = vec![
        T::span_fg("─ ", rule_col),
        T::span_styled(icon, Some(icon_col), None, icon_bold),
    ];
    if extra > 0 {
        segs.push(Span::raw(" "));
    }
    let fill = width.saturating_sub(T::spans_width(&segs));
    segs.push(T::span_fg("─".repeat(fill), rule_col));
    segs
}

fn clamp_scroll(sel: Option<usize>, scroll: usize, total: usize, cap: usize) -> usize {
    if total <= cap || cap == 0 {
        return 0;
    }
    let max_s = total - cap;
    let mut s = scroll.min(max_s);
    if let Some(sel) = sel {
        if sel < s {
            s = sel;
        } else if sel >= s + cap {
            s = sel + 1 - cap;
        }
    }
    s.min(max_s)
}

fn card_layout(cap: usize, allow_caps: bool) -> (usize, usize) {
    if allow_caps && cap >= 3 {
        (3, cap / 3)
    } else {
        (1, cap.max(1))
    }
}

fn trim_trailing_space_span(spans: &mut Vec<Span<'static>>) {
    let Some(last) = spans.last_mut() else {
        return;
    };
    if let Some(trimmed) = last.content.strip_suffix(' ') {
        if trimmed
            .chars()
            .next_back()
            .is_some_and(|c| T::is_pua(c) || T::is_vg_wide_icon(c))
        {
            return;
        }
        if trimmed.is_empty() {
            spans.pop();
        } else {
            let owned = trimmed.to_owned();
            last.content = owned.into();
        }
    }
}

fn append_card_close_slot(
    badge: &mut Vec<Span<'static>>,
    cw: usize,
    row_hovered: bool,
    delete_hovered: bool,
    bg: Color,
) -> bool {
    if cw < DELETE_MIN_W {
        return false;
    }
    let reserve = cw >= DELETE_RESERVE_W;
    let show = row_hovered || delete_hovered;
    if !show && !reserve {
        return true;
    }
    if show && !reserve && cw < 16 {
        badge.clear();
    } else {
        trim_trailing_space_span(badge);
    }
    badge.push(if delete_hovered {
        T::span_styled(CLOSE_SLOT, Some(T::RED), Some(bg), true)
    } else if show {
        T::span_styled(CLOSE_SLOT, Some(T::OV1), Some(bg), false)
    } else {
        T::span_styled(CLOSE_SLOT_BLANK, None, Some(bg), false)
    });
    true
}

/// Split vertical inner height `avail` between the top (primary) and bottom (secondary) left boxes:
/// - When Top is empty and Bottom has items (or holds focus when both are empty, e.g. `ctrl+.`
///   with an all-clear Inbox), Top hugs 1 compact slot and Bottom gets the remaining height.
/// - Otherwise, when everything fits, Bottom hugs its content (growing bottom-to-top) and Top
///   absorbs spare height so the primary focused box never looks cramped.
/// - On overflow, Top gets priority while Bottom keeps at least 2 cards (6 rows when `avail >= 12`),
///   or grows further upward if Top does not need all remaining height (snapped to 3-row cards).
pub(super) fn split_left_heights(
    avail: usize,
    top_count: usize,
    bot_count: usize,
    use_caps: bool,
    top_empty_yields: bool,
) -> (usize, usize) {
    if avail <= 1 {
        return (avail, 0);
    }
    let unit = if use_caps { 3 } else { 1 };
    if top_count == 0 && (bot_count > 0 || top_empty_yields) {
        let top_cap = unit.min(avail.saturating_sub(unit)).max(1);
        return (top_cap, avail.saturating_sub(top_cap));
    }
    let top_want = top_count.max(1) * unit;
    let bot_want = bot_count.max(1) * unit;
    if top_want + bot_want <= avail {
        return (avail - bot_want, bot_want);
    }
    let floor = if use_caps {
        if avail >= 12 { 6 } else { 3 }
    } else if avail >= 4 {
        2
    } else {
        1
    };
    let top_reserve = top_want.max(floor);
    let bot_room = avail.saturating_sub(top_reserve);
    let raw_bot = bot_want.min(bot_room.max(floor));
    let bot_cap = if use_caps {
        ((raw_bot / 3) * 3).clamp(3, avail.saturating_sub(3).max(3))
    } else {
        raw_bot.clamp(1, avail - 1)
    };
    (avail.saturating_sub(bot_cap), bot_cap)
}

struct Card<'a> {
    prefix: Vec<Span<'static>>,
    label: &'a str,
    fg: Color,
    bold: bool,
    badge: Vec<Span<'static>>,
    bg: Color,
    min_label: usize,
}

impl Card<'_> {
    fn draw(self, buf: &mut Buffer, area: Rect) {
        let width = area.width.saturating_sub(2);
        let inner_w = usize::from(width).max(4);
        let badge_w = T::spans_width(&self.badge);
        let budget = inner_w
            .saturating_sub(T::spans_width(&self.prefix) + badge_w + 1)
            .max(self.min_label);
        let mut content = self.prefix;
        content.push(T::span_styled(
            T::truncate(self.label, budget),
            Some(self.fg),
            Some(self.bg),
            self.bold,
        ));
        if !self.badge.is_empty() {
            let padding = inner_w.saturating_sub(T::spans_width(&content) + badge_w);
            if padding > 0 {
                content.push(T::span_styled(
                    " ".repeat(padding),
                    None,
                    Some(self.bg),
                    false,
                ));
            }
            content.extend(self.badge);
        }
        let y = area.y + area.height / 2;
        if width == 0 {
            T::render_spans(buf, area.x, y, area.width, content, Some(self.bg));
            return;
        }
        let x = area.x + 1;
        if area.height == 3 {
            T::render_spans(
                buf,
                x,
                area.y,
                width,
                vec![T::card_cap_top(width as usize, self.bg)],
                None,
            );
            T::render_spans(
                buf,
                x,
                y + 1,
                width,
                vec![T::card_cap_bot(width as usize, self.bg)],
                None,
            );
        }
        T::render_spans(buf, x, y, width, content, Some(self.bg));
    }
}

fn draw_row(buf: &mut Buffer, area: Rect, r: &LeftRow, view: &FrameView<'_>, hit_map: &mut HitMap) {
    let ctrl = view.ctrl;
    let cw = area.width.saturating_sub(2) as usize;
    let in_sessions = ctrl.focused_pane == HUB_VIEW_SESSIONS;
    let left_active = ctrl.focus_col == FocusCol::Left;
    let e = &r.entry;
    let is_sel = r.key == ctrl.selected_key;
    let row_hovered = r.key == ctrl.hover.left;
    let is_hov = row_hovered && !is_sel;
    let can_delete = r.is_session() || !e.hc_id.is_empty();
    let del_hovered = can_delete
        && matches!(
            ctrl.hover.delete.as_ref(),
            Some(DeleteTarget::LeftRow(k)) if k == &r.key
        );

    let mut card = if r.is_session() {
        let is_open = e.state == "open";
        let is_tucked = e.hidden && !is_open;
        let sess_st = highest_status(
            e.status_counts
                .iter()
                .filter(|(_, cnt)| *cnt > 0)
                .map(|(st, _)| st.as_str()),
        );
        let bg_st = if is_tucked && sess_st == "working" {
            ""
        } else {
            sess_st
        };
        let bg = T::surface_bg(bg_st, ctrl.anim_frame, is_sel, left_active, is_hov);
        let mut prefix = T::card_gutter_dim(
            r.digit,
            is_sel,
            is_hov,
            left_active && in_sessions,
            bg,
            T::VG_GUTTER_BAR,
            is_tucked,
        );
        let has_unseen = view.unseen_sessions.contains(e.session.as_str());
        let badge = summary_icon_span(sess_st, bg, ctrl.anim_frame)
            .map(|mut seg| {
                if is_tucked && sess_st == "working" {
                    seg.style = Style::default().fg(T::SURFACE2).bg(bg);
                }
                let mut b = Vec::new();
                if has_unseen && (area.width as usize) >= 22 {
                    b.push(T::span_styled(
                        " ●",
                        Some(T::pulse_color(sess_st, ctrl.anim_frame)),
                        Some(bg),
                        true,
                    ));
                }
                b.push(seg);
                b.push(T::span_styled(" ", None, Some(bg), false));
                b
            })
            .unwrap_or_default();
        let (_, short) = split_session_display(&e.session);
        let (att_icon, mut att_col) = T::session_icon(is_open, e.hidden);
        if is_tucked && is_sel {
            att_col = T::SUB1;
        }
        prefix.push(T::span_styled(
            format!("{att_icon}{}", T::icon_gap(att_icon)),
            Some(att_col),
            Some(bg),
            false,
        ));
        let fg = if is_open {
            T::TEXT
        } else if is_tucked {
            if is_sel { T::SUB1 } else { T::SURFACE2 }
        } else if is_sel {
            T::TEXT
        } else {
            T::OV1
        };

        Card {
            prefix,
            label: short,
            fg,
            bold: is_open || is_sel,
            badge,
            bg,
            min_label: 2,
        }
    } else {
        let bg = T::surface_bg(&e.state, ctrl.anim_frame, is_sel, left_active, is_hov);
        let gutter = T::card_gutter(
            r.digit,
            is_sel,
            is_hov,
            left_active && !in_sessions,
            bg,
            T::VG_GUTTER_BAR,
        );
        let (g, gc) = T::state_glyph(&e.state, ctrl.anim_frame);
        let unseen = is_unseen_attention(e);
        let elapsed = T::is_program_status(&e.state)
            .then(|| format_elapsed(e.status_since_ms, view.now_ms))
            .flatten();
        let prog_src = if !e.app.is_empty() {
            e.app.as_str()
        } else {
            e.title.as_str()
        };
        let (pi, pc) = T::program_icon(prog_src);
        let label = if !e.app.is_empty() {
            e.app.as_str()
        } else if !e.title.is_empty() {
            e.title.as_str()
        } else {
            e.hc_id.as_str()
        };
        let mut prefix = gutter;
        prefix.push(T::span_styled(
            format!("{g}{}", T::icon_gap(&g)),
            Some(gc),
            Some(bg),
            unseen,
        ));
        prefix.push(T::span_styled(
            format!("{pi}{}", T::icon_gap(pi)),
            Some(pc),
            Some(bg),
            false,
        ));

        let inner_w = cw.max(4);
        let close_extra = if can_delete && (cw >= DELETE_RESERVE_W || row_hovered) {
            2
        } else {
            0
        };
        let rem = inner_w.saturating_sub(T::spans_width(&prefix) + 1 + close_extra);
        let want_label = T::display_width(label).min(6);
        let dot_col = T::pulse_color(&e.state, ctrl.anim_frame);
        let mut badge = match (unseen, elapsed.as_deref()) {
            (true, Some(dur)) if rem >= want_label + 3 + dur.len() => vec![
                T::span_styled("● ", Some(dot_col), Some(bg), true),
                T::span_styled(format!("{dur} "), Some(T::SUB0), Some(bg), false),
            ],
            (true, _) if rem >= want_label.min(4) + 2 => {
                vec![T::span_styled("● ", Some(dot_col), Some(bg), true)]
            }
            (false, Some(dur)) if rem >= want_label + 1 + dur.len() => {
                vec![T::span_styled(
                    format!("{dur} "),
                    Some(T::OV1),
                    Some(bg),
                    false,
                )]
            }
            _ => Vec::new(),
        };
        if let Some(p) = e.progress
            && matches!(e.state.as_str(), "working" | "blocked")
            && rem >= want_label + 3 + T::spans_width(&badge)
        {
            badge.insert(
                0,
                T::span_styled(
                    format!("{} ", T::donut_glyph(p)),
                    Some(dot_col),
                    Some(bg),
                    false,
                ),
            );
        }

        let emph = is_sel || unseen || T::is_pulsing_state(&e.state);
        let label_fg = if emph {
            T::TEXT
        } else if e.is_open() {
            T::SUB1
        } else {
            T::OV1
        };

        Card {
            prefix,
            label,
            fg: label_fg,
            bold: emph,
            badge,
            bg,
            min_label: 1,
        }
    };
    if can_delete && append_card_close_slot(&mut card.badge, cw, row_hovered, del_hovered, card.bg)
    {
        hit_map.delete_hits.push(Hit {
            rect: Rect::new(area.right() - 4, area.y + area.height / 2, 3, 1),
            target: DeleteTarget::LeftRow(r.key.clone()),
        });
    }
    card.draw(buf, area);
    hit_map.left_rows.push(Hit {
        rect: area,
        target: r.key.clone(),
    });
}

struct Section<'a> {
    sessions: bool,
    rows: &'a [LeftRow],
    card_h: usize,
    visible: usize,
    scroll: usize,
    focused: bool,
    selected: bool,
    tucked_hidden: usize,
    show_hidden: bool,
}

impl<'a> Section<'a> {
    fn new(
        view: &FrameView<'a>,
        pane: &str,
        rows: &'a [LeftRow],
        height: usize,
        caps: bool,
    ) -> Self {
        let ctrl = view.ctrl;
        let sessions = pane == HUB_VIEW_SESSIONS;
        let (card_h, visible) = card_layout(height, caps);
        let selected = pane == ctrl.focused_pane;
        let reveal = if ctrl.reveal_selection && selected {
            rows.iter().position(|r| r.key == ctrl.selected_key)
        } else {
            None
        };
        let scroll = if sessions {
            ctrl.sessions_scroll
        } else {
            ctrl.inbox_scroll
        };
        let focused = if sessions {
            view.colors.f_sessions
        } else {
            view.colors.f_inbox
        };
        let (tucked_hidden, show_hidden) = if sessions {
            (
                tucked_hidden_count(&ctrl.snapshot, &ctrl.active_machine),
                ctrl.snapshot.show_hidden,
            )
        } else {
            (0, false)
        };
        Self {
            sessions,
            rows,
            card_h,
            visible,
            focused,
            selected,
            scroll: clamp_scroll(reveal, scroll, rows.len(), visible),
            tucked_hidden,
            show_hidden,
        }
    }

    fn icon(&self) -> &'static str {
        if self.sessions {
            T::ICON_SESSIONS
        } else {
            T::ICON_INBOX
        }
    }

    fn icon_color(&self) -> Color {
        if self.focused {
            T::CYAN
        } else if self.selected {
            T::TEXT
        } else {
            T::SURFACE2
        }
    }

    fn frame(&self, buf: &mut Buffer, area: Rect, focused: bool, hit_map: &mut HitMap) {
        let left_spans = vec![T::span_styled(
            self.icon(),
            Some(self.icon_color()),
            None,
            self.selected,
        )];
        let scroll_hint = scroll_indicator_spans(
            self.scroll > 0,
            self.scroll + self.visible < self.rows.len(),
            self.focused,
        );
        let mut right_spans = Vec::new();
        let mut ghost_w = 0usize;
        if self.sessions && (self.tucked_hidden > 0 || self.show_hidden) {
            let (col, bold) = if self.show_hidden {
                (T::CYAN, true)
            } else {
                (T::OV0, false)
            };
            let ghost = vec![T::span_styled(
                format!(
                    "{}{}{}",
                    T::ICON_GHOST,
                    T::icon_gap(T::ICON_GHOST),
                    self.tucked_hidden
                ),
                Some(col),
                None,
                bold,
            )];
            ghost_w = T::spans_width(&ghost);
            right_spans.extend(ghost);
        }
        if !scroll_hint.is_empty() {
            if !right_spans.is_empty() {
                right_spans.push(Span::raw(" "));
            }
            right_spans.extend(scroll_hint);
        }
        if ghost_w > 0 && area.width >= 2 && area.height >= 2 {
            let inner = (area.width - 2) as usize;
            let lw = T::spans_width(&left_spans);
            let rw = T::spans_width(&right_spans);
            let left_need = if lw > 0 && inner >= lw + 3 {
                2 + lw + 1
            } else {
                0
            };
            if rw > 0 && inner >= left_need + rw + 3 {
                let rx = area.right() - 3 - rw as u16;
                hit_map.hidden_toggle = Some(Rect::new(rx, area.y, ghost_w as u16, 1));
            }
        }
        T::draw_glass_frame(
            buf,
            area,
            if focused { T::CYAN } else { T::BORDER },
            left_spans,
            right_spans,
            None,
        );
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, view: &FrameView<'_>, hit_map: &mut HitMap) {
        let max_scroll = self.rows.len().saturating_sub(self.visible);
        if self.sessions {
            hit_map.sessions_max_scroll = max_scroll;
        } else {
            hit_map.inbox_max_scroll = max_scroll;
        }
        if area.is_empty() {
            return;
        }
        if self.rows.is_empty() {
            let hint = if self.sessions && self.tucked_hidden > 0 {
                vec![
                    T::span_styled("  a", Some(T::PEACH), None, true),
                    T::span_fg(" new · ", T::OV1),
                    T::span_styled(".", Some(T::CYAN), None, true),
                    T::span_fg(format!(" {} hidden", self.tucked_hidden), T::OV1),
                ]
            } else if self.sessions {
                vec![
                    T::span_styled("  a", Some(T::PEACH), None, true),
                    T::span_fg("  new session", T::OV1),
                ]
            } else {
                vec![
                    Span::raw("  "),
                    T::span_fg(T::ICON_CHECK, T::GREEN),
                    T::span_fg(" all clear", T::OV1),
                ]
            };
            let y = area.y + u16::from(self.card_h == 3);
            T::render_spans(buf, area.x, y, area.width, hint, None);
            return;
        }
        let height = self.card_h as u16;
        for (i, row) in self
            .rows
            .iter()
            .skip(self.scroll)
            .take(self.visible)
            .enumerate()
        {
            let y = area.y + i as u16 * height;
            if y + height > area.bottom() {
                break;
            }
            let card = Rect::new(area.x, y, area.width, height);
            draw_row(buf, card, row, view, hit_map);
        }
    }
}

pub(super) fn render_left_pane(
    buf: &mut Buffer,
    area: Rect,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, usize) {
    let ctrl = view.ctrl;
    // build_left_rows keeps each section contiguous in entry order.
    let split = ctrl.rows.partition_point(|r| r.pane == ctrl.top_pane);
    let (top_rows, bottom_rows) = ctrl.rows.split_at(split);
    let stacked = area.height >= 6;
    let available = area
        .height
        .saturating_sub(if stacked { 4 } else { 3 })
        .max(1) as usize;
    let caps = stacked && available >= 6;
    let (top_h, bottom_h) = split_left_heights(
        available,
        top_rows.len(),
        bottom_rows.len(),
        caps,
        ctrl.focused_pane != ctrl.top_pane,
    );
    let top = Section::new(view, ctrl.top_pane, top_rows, top_h, caps);
    let bottom = Section::new(
        view,
        other_left_pane(ctrl.top_pane),
        bottom_rows,
        bottom_h,
        caps,
    );
    let margin = Margin::new(1, 1);
    let (top_area, bottom_area) = if stacked {
        let top_box = Rect {
            height: top_h as u16 + 2,
            ..area
        };
        let bottom_box = Rect {
            y: top_box.bottom(),
            height: area.height - top_box.height,
            ..area
        };
        top.frame(buf, top_box, top.focused, hit_map);
        bottom.frame(buf, bottom_box, bottom.focused, hit_map);
        hit_map.left_div_y = Some(bottom_box.y);
        (top_box.inner(margin), bottom_box.inner(margin))
    } else {
        top.frame(buf, area, top.focused || bottom.focused, hit_map);
        let body = area.inner(margin);
        let top_area = Rect {
            height: (top_h as u16).min(body.height),
            ..body
        };
        let div = top_area.bottom();
        if div < body.bottom() {
            hit_map.left_div_y = Some(div);
            let rule = icon_rule_spans(
                body.width as usize,
                bottom.icon(),
                bottom.icon_color(),
                bottom.selected,
                T::DIVIDER,
            );
            T::render_spans(buf, body.x, div, body.width, rule, None);
        }
        let bottom_area = Rect {
            y: div + 1,
            height: body.bottom().saturating_sub(div + 1),
            ..body
        };
        (top_area, bottom_area)
    };
    top.draw(buf, top_area, view, hit_map);
    bottom.draw(buf, bottom_area, view, hit_map);
    if top.sessions {
        (top.scroll, bottom.scroll)
    } else {
        (bottom.scroll, top.scroll)
    }
}
