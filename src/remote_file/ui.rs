use super::path::{graphemes, preview_collision_name};
use super::{BtnKind, HitMap, PromptMode, RemoteFileController};
use crate::protocol::collapse_ws;
use crate::theme as T;
use crate::transfer::format_bytes;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

fn build_header(
    ctrl: &RemoteFileController,
    total_w: usize,
    card_bg: Color,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let state = &ctrl.state;
    let mut right = Vec::new();
    if total_w >= 26
        && let Some(route_pill) = T::route_pill_spans_on(&state.route, Some(card_bg))
    {
        if !state.machine.is_empty() && total_w >= 40 {
            right.push(T::span_styled(
                T::truncate(&collapse_ws(&state.machine), 12),
                Some(T::MAUVE),
                Some(card_bg),
                false,
            ));
            right.push(T::span_styled(" ", None, Some(card_bg), false));
        }
        right.extend(route_pill);
    }
    T::push_card_close_glyph(&mut right, ctrl.cancel_hovered, card_bg);
    let right_w = T::spans_width(&right);
    let left_budget = total_w.saturating_sub(2 + right_w + 1);
    if left_budget == 0 {
        return (Vec::new(), right);
    }

    let mut left = Vec::new();
    let mut used = 0usize;
    let (icon, icon_col, prefix_word) = match ctrl.mode {
        PromptMode::SavePath => (T::ICON_FOLDER.to_owned(), T::GREEN, "save "),
        PromptMode::Menu => match state.kind.as_str() {
            "probing" => (T::spinner_glyph(ctrl.anim_frame), T::BLUE, ""),
            "dir" => (T::ICON_FOLDER.to_owned(), T::PEACH, ""),
            "error" | "missing" => (T::ICON_ERR.to_owned(), T::RED, ""),
            _ => (T::ICON_REMOTE.to_owned(), T::CYAN, ""),
        },
    };
    let icon_prefix = format!("{icon}{}", T::icon_gap(&icon));
    let icon_w = T::display_width(&icon_prefix);
    if icon_w <= left_budget {
        left.push(T::span_styled(
            icon_prefix,
            Some(icon_col),
            Some(card_bg),
            true,
        ));
        used += icon_w;
    }
    if !prefix_word.is_empty() && used + T::display_width(prefix_word) + 3 <= left_budget {
        left.push(T::span_styled(
            prefix_word.to_owned(),
            Some(T::GREEN),
            Some(card_bg),
            true,
        ));
        used += T::display_width(prefix_word);
    }
    let text_budget = left_budget.saturating_sub(used);
    if text_budget > 0 {
        let raw_name = collapse_ws(&state.name);
        let name = if raw_name.is_empty() {
            "remote file".to_owned()
        } else {
            raw_name
        };
        left.push(T::span_styled(
            T::truncate(&name, text_budget),
            Some(T::TEXT),
            Some(card_bg),
            true,
        ));
    }

    (left, right)
}

fn render_input_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    input: &str,
    cursor_g: usize,
    card_bg: Color,
) -> Option<(u16, u16)> {
    if width < 5 {
        return None;
    }
    let bg = T::SURFACE0;
    let prefix_w = 2u16; // pill_left_rail_on + leading space
    let field_w = width.saturating_sub(prefix_w + 1) as usize;
    let gs = graphemes(input);
    let cursor = cursor_g.min(gs.len());

    let widths: Vec<usize> = gs.iter().map(|g| T::display_width(g)).collect();
    let cursor_col: usize = widths[..cursor].iter().sum();

    let mut scroll_col = 0usize;
    if cursor_col >= field_w {
        scroll_col = cursor_col + 1 - field_w;
    }
    let mut visible = String::new();
    let mut col = 0usize;
    let mut vis_w = 0usize;
    let mut cursor_x_offset = 0usize;
    for (idx, (g, &w)) in gs.iter().zip(widths.iter()).enumerate() {
        if idx == cursor {
            cursor_x_offset = vis_w;
        }
        if col + w <= scroll_col {
            col += w;
            continue;
        }
        if vis_w + w > field_w {
            break;
        }
        visible.push_str(g);
        vis_w += w;
        col += w;
    }
    if cursor == gs.len() {
        cursor_x_offset = vis_w.min(field_w.saturating_sub(1));
    }

    let pad_w = field_w.saturating_sub(vis_w);
    let mut spans = vec![
        T::pill_left_rail_on(bg, Some(card_bg)),
        T::span_styled(" ", None, Some(bg), false),
        T::span_styled(visible, Some(T::TEXT), Some(bg), true),
    ];
    if pad_w > 0 {
        spans.push(T::span_styled(" ".repeat(pad_w), None, Some(bg), false));
    }
    spans.push(T::pill_right_on(bg, Some(card_bg)));
    T::render_spans(buf, x, y, width, spans, Some(card_bg));
    Some((
        x + prefix_w + (cursor_x_offset as u16).min(field_w.saturating_sub(1) as u16),
        y,
    ))
}

fn render_menu_rows(
    buf: &mut Buffer,
    body: Rect,
    card_bg: Color,
    ctrl: &RemoteFileController,
    hit_map: &mut HitMap,
) {
    let content_x = body.x;
    let content_w = body.width;
    let row1 = body.y;
    let row2 = body.y + 1;
    let state = &ctrl.state;
    let cw = content_w as usize;
    let compact_btns = cw < 38;

    // Row 1: left-truncated remote path + right-aligned size / kind badge.
    let right_meta = match state.kind.as_str() {
        "probing" => ("probing…".to_owned(), T::BLUE),
        "dir" => {
            if state.size > 0 {
                (format!("folder · {}", format_bytes(state.size)), T::PEACH)
            } else {
                ("folder".to_owned(), T::PEACH)
            }
        }
        "file" => (format_bytes(state.size), T::SUB0),
        "missing" => ("not found".to_owned(), T::RED),
        _ => (String::new(), T::RED),
    };
    let meta_w = T::display_width(&right_meta.0);
    let mut r1 = Vec::new();
    let path_budget = if meta_w > 0 && cw > meta_w + 4 {
        cw - meta_w - 2
    } else {
        cw
    };
    let path_text = T::truncate_left_path(&collapse_ws(&state.remote_path), path_budget);
    let path_w = T::display_width(&path_text);
    r1.push(T::span_styled(
        path_text,
        Some(T::SUB1),
        Some(card_bg),
        false,
    ));
    if meta_w > 0 && cw > path_w + meta_w {
        let pad = cw - path_w - meta_w;
        r1.push(T::span_styled(" ".repeat(pad), None, Some(card_bg), false));
        r1.push(T::span_styled(
            right_meta.0,
            Some(right_meta.1),
            Some(card_bg),
            false,
        ));
    }
    T::render_spans(buf, content_x, row1, content_w, r1, Some(card_bg));

    // Row 2: rounded SVG pill actions (File: open + save; Folder: save only).
    if state.kind == "probing" {
        let spans = vec![T::span_styled(
            "checking remote path…",
            Some(T::OV1),
            Some(card_bg),
            false,
        )];
        T::render_spans(buf, content_x, row2, content_w, spans, Some(card_bg));
        return;
    }

    if !state.can_download || matches!(state.kind.as_str(), "error" | "missing") {
        let err_msg = collapse_ws(&state.error);
        let msg = if err_msg.is_empty() {
            "cannot download remote path".to_owned()
        } else {
            err_msg
        };
        let close_pill = T::button_spans_on(
            T::ActionBtn {
                key: "esc",
                icon: T::ICON_CLOSE,
                label: "close",
                color: T::RED,
                primary: true,
            },
            ctrl.hovered_btn == Some(BtnKind::Close),
            compact_btns,
            Some(card_bg),
        );
        let pill_w = T::spans_width(&close_pill);
        let mut r2 = Vec::new();
        if cw > pill_w + 6 {
            let msg_w = cw - pill_w - 2;
            let trunc = T::truncate(&msg, msg_w);
            let used = T::display_width(&trunc);
            r2.push(T::span_styled(trunc, Some(T::RED), Some(card_bg), false));
            let pad = cw.saturating_sub(used + pill_w);
            if pad > 0 {
                r2.push(T::span_styled(" ".repeat(pad), None, Some(card_bg), false));
            }
            let bx = content_x + (used + pad) as u16;
            hit_map
                .buttons
                .push((BtnKind::Close, row2, bx, bx + pill_w as u16));
            r2.extend(close_pill);
        } else {
            r2.push(T::span_styled(
                T::truncate(&msg, cw),
                Some(T::RED),
                Some(card_bg),
                false,
            ));
        }
        T::render_spans(buf, content_x, row2, content_w, r2, Some(card_bg));
        return;
    }

    let buttons = ctrl.available_menu_buttons();
    let mut r2 = Vec::new();
    let mut cur_x = content_x;
    for (idx, kind) in buttons.iter().copied().enumerate() {
        if idx > 0 {
            r2.push(T::span_styled(" ", None, Some(card_bg), false));
            cur_x += 1;
        }
        let is_sel = idx == ctrl.selected.min(buttons.len().saturating_sub(1));
        let is_hov = ctrl.hovered_btn == Some(kind);
        let (key, icon, label, col) = match kind {
            BtnKind::Open => ("o", T::ICON_TAB, "open", T::CYAN),
            BtnKind::Save => ("s", T::ICON_FOLDER, "save", T::GREEN),
            _ => ("", "", "", T::SUB0),
        };
        let spans = T::button_spans_on(
            T::ActionBtn {
                key,
                icon,
                label,
                color: col,
                primary: is_sel,
            },
            is_hov,
            compact_btns,
            Some(card_bg),
        );
        let w = T::spans_width(&spans) as u16;
        hit_map.buttons.push((kind, row2, cur_x, cur_x + w));
        cur_x += w;
        r2.extend(spans);
    }
    let hint = "esc cancel";
    let hint_w = T::display_width(hint);
    let used = (cur_x - content_x) as usize;
    if cw >= used + hint_w + 2 {
        r2.push(T::span_styled(
            " ".repeat(cw - used - hint_w),
            None,
            Some(card_bg),
            false,
        ));
        r2.push(T::span_styled(hint, Some(T::OV1), Some(card_bg), false));
    }
    T::render_spans(buf, content_x, row2, content_w, r2, Some(card_bg));
}

fn render_save_rows(
    buf: &mut Buffer,
    body: Rect,
    card_bg: Color,
    ctrl: &RemoteFileController,
    hit_map: &mut HitMap,
) -> Option<(u16, u16)> {
    let content_x = body.x;
    let content_w = body.width;
    let row1 = body.y;
    let row2 = body.y + 1;
    let state = &ctrl.state;
    let cw = content_w as usize;

    // Row 1: editable local destination path inside a rounded SURFACE0 input pill.
    let cursor_pos = render_input_row(
        buf,
        content_x,
        row1,
        content_w,
        &ctrl.input,
        ctrl.cursor,
        card_bg,
    );

    // Row 2: live tab/collision hint + clickable save pill.
    let save_pill = T::button_spans_on(
        T::ActionBtn {
            key: "↵",
            icon: T::ICON_CHECK,
            label: "save",
            color: T::GREEN,
            primary: true,
        },
        ctrl.hovered_btn == Some(BtnKind::ConfirmSave),
        cw < 38,
        Some(card_bg),
    );
    let pill_w = T::spans_width(&save_pill);
    let hint_budget = cw.saturating_sub(pill_w + 2);

    let (hint_text, hint_col) = if let Some(tab) = &ctrl.tab_state
        && tab.candidates.len() > 1
    {
        let preview = tab
            .candidates
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join("  ");
        (format!("tab: {preview}"), T::SUB1)
    } else if let Some(renamed) =
        preview_collision_name(&ctrl.input, &state.name, state.kind == "dir")
    {
        (format!("exists → {renamed}"), T::YELLOW)
    } else {
        ("tab complete · esc back".to_owned(), T::OV1)
    };

    let mut r2 = Vec::new();
    if hint_budget >= 6 {
        let trunc = T::truncate(&hint_text, hint_budget);
        let used = T::display_width(&trunc);
        r2.push(T::span_styled(trunc, Some(hint_col), Some(card_bg), false));
        let pad = cw.saturating_sub(used + pill_w);
        if pad > 0 {
            r2.push(T::span_styled(" ".repeat(pad), None, Some(card_bg), false));
        }
        let bx = content_x + (used + pad) as u16;
        hit_map
            .buttons
            .push((BtnKind::ConfirmSave, row2, bx, bx + pill_w as u16));
        r2.extend(save_pill);
    } else {
        let bx = content_x;
        hit_map
            .buttons
            .push((BtnKind::ConfirmSave, row2, bx, bx + pill_w as u16));
        r2.extend(save_pill);
    }
    T::render_spans(buf, content_x, row2, content_w, r2, Some(card_bg));
    cursor_pos
}

/// Render the 5-row Style A Glass-Rim remote-file action / save-path card (with 4-row fallback).
pub(super) fn render_remote_file(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &RemoteFileController,
) -> (HitMap, Option<(u16, u16)>) {
    let mut hit_map = HitMap::default();
    if area.width < 12 || area.height < 4 {
        return (hit_map, None);
    }

    let state = &ctrl.state;
    let rail_col = if ctrl.cancel_hovered {
        T::RED
    } else if ctrl.mode == PromptMode::SavePath {
        T::GREEN
    } else {
        match state.kind.as_str() {
            "probing" => T::BLUE,
            "dir" if state.can_download => T::PEACH,
            "error" | "missing" => T::RED,
            _ if !state.can_download => T::RED,
            _ => T::CYAN,
        }
    };
    let card_bg = if matches!(state.kind.as_str(), "error" | "missing")
        || (state.kind != "probing" && !state.can_download)
    {
        T::blend(T::RED, 0.10)
    } else if state.kind == "probing" {
        T::surface_bg("working", ctrl.anim_frame, false, false, false)
    } else {
        T::TILE_BG
    };

    T::clear_rect(buf, area);
    let w = area.width as usize;
    let y0 = if area.height >= 5 {
        T::render_spans(
            buf,
            area.x,
            area.y,
            area.width,
            vec![T::card_cap_top(w, card_bg)],
            None,
        );
        area.y + 1
    } else {
        area.y
    };

    for idx in 0..3usize {
        let y = y0 + idx as u16;
        let rail = T::rail_char(idx, 3);
        let prefix = vec![
            T::span_styled(rail.to_string(), Some(rail_col), Some(card_bg), true),
            T::span_styled(" ", None, Some(card_bg), false),
        ];
        T::render_spans(buf, area.x, y, area.width, prefix, Some(card_bg));
    }

    let bot_y = y0 + 3;
    if bot_y < area.bottom() {
        T::render_spans(
            buf,
            area.x,
            bot_y,
            area.width,
            vec![T::card_cap_bot(w, card_bg)],
            None,
        );
    }

    let (header_left, header_right) = build_header(ctrl, w, card_bg);
    let right_w = T::spans_width(&header_right).min(w.saturating_sub(2)) as u16;
    let left_max = area.width.saturating_sub(2 + right_w);
    T::render_spans(buf, area.x + 2, y0, left_max, header_left, Some(card_bg));
    if right_w > 0 {
        let rx = area.right() - right_w;
        T::render_spans(buf, rx, y0, right_w, header_right, Some(card_bg));
    }
    hit_map.cancel_hit = Some(Rect::new(area.right() - 3, y0, 3, 1));

    let body = Rect::new(area.x + 2, y0 + 1, area.width.saturating_sub(3), 2);

    match ctrl.mode {
        PromptMode::Menu => {
            render_menu_rows(buf, body, card_bg, ctrl, &mut hit_map);
            (hit_map, None)
        }
        PromptMode::SavePath => {
            let cursor = render_save_rows(buf, body, card_bg, ctrl, &mut hit_map);
            (hit_map, cursor)
        }
    }
}
