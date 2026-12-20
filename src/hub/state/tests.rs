use super::*;
use crate::hub::ui::{render_frame, render_loading_frame};
use crate::protocol::{SplitNode, TabInfo};
use crate::terminal::{KeyCode, KeyEvent, Modifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
};

fn prompt(ctrl: &HubController) -> &PromptState {
    let Mode::Prompt(state) = &ctrl.mode else {
        panic!("expected prompt")
    };
    state
}

fn confirmation(ctrl: &HubController) -> &ConfirmState {
    let Mode::ConfirmRm(state) = &ctrl.mode else {
        panic!("expected confirmation")
    };
    state
}

fn sample_snapshot(shown: bool, view: Option<&str>) -> SnapshotMessage {
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "dev".to_owned(),
        vec![
            StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                state: "working".into(),
                app: "claude".into(),
                title: "claude".into(),
                session: "dev".into(),
                cwd: "/tmp/proj".into(),
                window_id: Some(10),
                hc_id: "t1".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t2".into(),
                section: "pane".into(),
                state: "live".into(),
                app: "nvim".into(),
                title: "nvim".into(),
                session: "dev".into(),
                cwd: "/tmp/proj".into(),
                window_id: Some(11),
                hc_id: "t2".into(),
                ..Default::default()
            },
        ],
    );

    let mut session_tabs = HashMap::new();
    session_tabs.insert(
        "dev".to_owned(),
        vec![TabInfo {
            panes: vec!["t1".into(), "t2".into()],
            active_hc_id: "t1".into(),
            splits: Some(SplitNode::Branch {
                h: true,
                bias: 0.5,
                one: Box::new(SplitNode::Leaf("t1".into())),
                two: Box::new(SplitNode::Leaf("t2".into())),
            }),
        }],
    );

    let snapshot = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "osc:10:".into(),
                section: "osc".into(),
                state: "blocked".into(),
                kind: Some("permission".into()),
                progress: Some(60),
                app: "claude".into(),
                title: "Claude".into(),
                msg: "Run cargo test?".into(),
                session: "dev".into(),
                cwd: "/tmp/proj".into(),
                window_id: Some(10),
                hc_id: "t1".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                session: "dev".into(),
                cwd: "/tmp/proj".into(),
                status_counts: vec![("blocked".into(), 1)],
                ..Default::default()
            },
            StatusEntry {
                key: "session:vps:prod".into(),
                section: "session".into(),
                state: "detached".into(),
                session: "vps:prod".into(),
                cwd: "/srv/app".into(),
                ..Default::default()
            },
        ],
        session_panes,
        session_tabs,
        machines: vec![("vps".into(), "connected".into())],
        error: String::new(),
        current_session: "dev".into(),
        ..Default::default()
    };
    SnapshotMessage {
        snapshot,
        shown,
        view: view.map(str::to_owned),
    }
}

fn render_and_commit(ctrl: &mut HubController, cols: u16, rows: u16) -> Option<(u16, u16)> {
    let area = Rect::new(0, 0, cols, rows);
    let mut buf = Buffer::empty(area);
    let layout = if ctrl.has_snapshot {
        render_frame(&mut buf, area, ctrl)
    } else {
        render_loading_frame(&mut buf, area, ctrl.anim_frame)
    };
    ctrl.commit_render(layout)
}

#[test]
fn renders_all_widths_and_navigates_columns_and_hosts() {
    let mut ctrl = HubController::new("inbox");
    render_and_commit(&mut ctrl, 100, 24);
    assert!(ctrl.needs_animation());

    assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
    assert_eq!(ctrl.selected_key, "session:dev");
    assert_eq!(ctrl.machines.len(), 2);

    // Wide, narrow, and short 3-column layouts must not panic.
    for (cols, rows) in [(136, 28), (104, 24), (70, 18), (50, 14), (90, 6)] {
        render_and_commit(&mut ctrl, cols, rows);
    }
    render_and_commit(&mut ctrl, 136, 28);
    assert_eq!(ctrl.hit_map.tiles.len(), 2);
    assert_eq!(ctrl.hit_map.host_pills.len(), 2);

    // Move right into pane tiles, move to second tile, split right -> emits new_pane vsplit.
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.detail_sel_idx, 1);
    ctrl.take_actions();
    ctrl.handle_char('|');
    let acts = ctrl.take_actions();
    assert_eq!(acts.len(), 1);
    assert_eq!(
        acts[0].action,
        HubAction::NewPane {
            session: "dev".into(),
            location: "vsplit",
            window_id: Some(11),
            cwd: Some("/tmp/proj".into()),
        }
    );

    // Move back left twice -> Left, then `]` switches to remote machine `vps`.
    assert!(ctrl.handle_char('h'));
    assert!(ctrl.handle_char('h'));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.handle_char(']'));
    assert_eq!(ctrl.active_machine, "vps");
    assert_eq!(ctrl.rows.len(), 1);
    assert_eq!(ctrl.rows[0].entry.session, "vps:prod");
}

#[test]
fn paste_cannot_trigger_actions_or_confirm_deletion() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    ctrl.take_actions();
    assert!(!ctrl.handle_text("xyq", true));
    assert!(matches!(ctrl.mode, Mode::Normal));
    assert!(ctrl.handle_char('x'));
    assert!(!ctrl.handle_text("y", true));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    assert!(ctrl.take_actions().is_empty());

    ctrl.cancel_mode();
    assert!(ctrl.handle_char('a'));
    assert!(ctrl.handle_text("draft\n", true));
    assert_eq!(prompt(&ctrl).input.value(), "draft");
    assert!(matches!(ctrl.mode, Mode::Prompt(_)));
}

#[test]
fn stale_row_click_cannot_activate_a_replacement_session() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, None));
    render_and_commit(&mut ctrl, 120, 24);
    let rect = ctrl
        .hit_map
        .left_rows
        .iter()
        .find(|hit| hit.target == "session:dev")
        .unwrap()
        .rect;
    let mut update = sample_snapshot(false, None);
    let row = update
        .snapshot
        .entries
        .iter_mut()
        .find(|e| e.session == "dev" && e.section == "session")
        .unwrap();
    row.key = "session:other".into();
    row.session = "other".into();
    ctrl.apply_snapshot(update);
    ctrl.take_actions();
    assert!(!ctrl.handle_click(rect.x + 1, rect.y, false));
    assert!(!ctrl.hiding);
    assert!(ctrl.take_actions().is_empty());
}

#[test]
fn sticky_tile_hover_peeks_without_snapback_or_duplicate_cyan_rail() {
    use crate::theme as T;

    let mut msg = sample_snapshot(true, Some("sessions"));
    msg.snapshot
        .session_panes
        .get_mut("dev")
        .unwrap()
        .push(StatusEntry {
            key: "pane:t3".into(),
            section: "pane".into(),
            state: "live".into(),
            app: "fish".into(),
            title: "fish".into(),
            session: "dev".into(),
            cwd: "/tmp/proj".into(),
            window_id: Some(12),
            hc_id: "t3".into(),
            ..Default::default()
        });
    msg.snapshot.session_tabs.insert(
        "dev".into(),
        vec![
            TabInfo {
                panes: vec!["t1".into()],
                active_hc_id: "t1".into(),
                splits: None,
            },
            TabInfo {
                panes: vec!["t2".into()],
                active_hc_id: "t2".into(),
                splits: None,
            },
            TabInfo {
                panes: vec!["t3".into()],
                active_hc_id: "t3".into(),
                splits: None,
            },
        ],
    );

    let area = Rect::new(0, 0, 136, 28);
    let render = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, ctrl);
        ctrl.commit_render(layout);
        buf
    };

    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(msg);
    render(&mut ctrl);

    // Select the middle tile (`t2`, wid 11) and populate its preview.
    let mid_rect = ctrl.hit_map.tiles[1].rect;
    let last_rect = ctrl.hit_map.tiles[2].rect;
    assert!(ctrl.handle_click(mid_rect.x + 1, mid_rect.y + 1, false));
    render(&mut ctrl);
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert_eq!(ctrl.inspected_window_id, Some(11));
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 11,
        lines: vec!["mid-pane-live".into()],
    }));
    render(&mut ctrl);
    ctrl.take_actions();

    // Hover over the last tile (`t3`, wid 12): Peek switches to `t3`, middle tile keeps
    // exclusive CYAN rail, and `t3` shows calm OV1 rail + SURFACE0 (not a second CYAN rail).
    assert!(ctrl.handle_mouse_move(last_rect.x + 1, last_rect.y + 1));
    let buf_hov = render(&mut ctrl);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert_eq!(ctrl.inspected_window_id, Some(12));
    assert_eq!(
        buf_hov[(mid_rect.x, mid_rect.y + 1)].symbol(),
        T::VG_GUTTER_BAR.to_string()
    );
    assert_eq!(buf_hov[(mid_rect.x, mid_rect.y + 1)].fg, T::CYAN);
    assert_eq!(
        buf_hov[(mid_rect.x + 1, mid_rect.y + 1)].bg,
        T::blend(T::CYAN, 0.24)
    );
    assert_eq!(
        buf_hov[(last_rect.x, last_rect.y + 1)].symbol(),
        T::VG_GUTTER_BAR.to_string()
    );
    assert_eq!(buf_hov[(last_rect.x, last_rect.y + 1)].fg, T::OV1);
    assert_eq!(buf_hov[(last_rect.x + 1, last_rect.y + 1)].bg, T::SURFACE0);
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 12,
        lines: (0..60).map(|i| format!("last-line-{i:02}")).collect(),
    }));
    render(&mut ctrl);
    ctrl.take_actions();

    // Move mouse down below the last tile (empty space), onto a separator, and outside Hub:
    // Peek stays on `t3` with zero jump-back, zero Inspect actions, and identical tile surface.
    assert!(ctrl.handle_mouse_move(last_rect.x + 1, last_rect.bottom() + 2));
    let buf_down = render(&mut ctrl);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert_eq!(ctrl.inspected_window_id, Some(12));
    assert!(ctrl.take_actions().is_empty());
    assert_eq!(buf_down[(last_rect.x, last_rect.y + 1)].fg, T::OV1);
    assert_eq!(buf_down[(last_rect.x + 1, last_rect.y + 1)].bg, T::SURFACE0);

    // Moving onto the 1-row separator above `t3` or leaving Hub keeps Peek on `t3`.
    let _ = ctrl.handle_mouse_move(last_rect.x + 1, last_rect.y.saturating_sub(1));
    ctrl.clear_hover();
    render(&mut ctrl);
    assert_eq!(ctrl.inspected_window_id, Some(12));
    assert!(ctrl.take_actions().is_empty());

    // Moving into Peek, scrolling, clicking Peek, and pressing `p` all act on `t3`.
    let peek = ctrl.hit_map.peek;
    assert!(ctrl.handle_mouse_wheel(peek.x + 2, peek.y + 2, true));
    assert_eq!(ctrl.peek_scroll, 3);
    assert!(ctrl.handle_click(peek.x + 2, peek.y + 2, false));
    render(&mut ctrl);
    assert_eq!(ctrl.focus_col, FocusCol::Peek);
    assert_eq!(ctrl.inspected_window_id, Some(12));
    assert_eq!(ctrl.peek_scroll, 3);
    ctrl.take_actions();
    assert!(!ctrl.handle_char('p'));
    assert_eq!(
        ctrl.take_actions().last().unwrap().action,
        HubAction::Peek { hc_id: "t3".into() }
    );

    // Pressing `h` from Peek lands on `t3` without jumping back to `t2`.
    assert!(ctrl.handle_char('h'));
    render(&mut ctrl);
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 2);
    assert_eq!(ctrl.inspected_window_id, Some(12));
    assert!(ctrl.peek_tile_key.is_empty());

    // Hover back over `t2`, then press `k` (keyboard navigation overrides sticky hover-peek).
    assert!(ctrl.handle_mouse_move(mid_rect.x + 1, mid_rect.y + 1));
    render(&mut ctrl);
    assert_eq!(ctrl.inspected_window_id, Some(11));
    assert!(ctrl.handle_char('k'));
    render(&mut ctrl);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert!(ctrl.peek_tile_key.is_empty());
    assert_eq!(ctrl.inspected_window_id, Some(11));
}

#[test]
fn keyboard_selection_replaces_a_stationary_tile_hover() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    render_and_commit(&mut ctrl, 136, 28);
    let second = ctrl.hit_map.tiles[1].rect;
    assert!(ctrl.handle_mouse_move(second.x, second.y));
    render_and_commit(&mut ctrl, 136, 28);
    assert_eq!(ctrl.inspected_window_id, Some(11));
    assert!(ctrl.handle_char('l'));
    render_and_commit(&mut ctrl, 136, 28);
    assert_eq!(ctrl.current_tile().unwrap().entry.window_id, Some(10));
    assert_eq!(ctrl.inspected_window_id, Some(10));
}

#[test]
fn preview_cache_avoids_loading_flash_and_open_peek_keeps_full_height() {
    use crate::theme as T;

    let area = Rect::new(0, 0, 128, 22);
    let render = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, ctrl);
        ctrl.commit_render(layout);
        buf
    };
    let peek_text = |buf: &Buffer, peek: Rect| -> String {
        let mut out = String::new();
        for y in peek.top()..peek.bottom() {
            for x in peek.left()..peek.right() {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    };

    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    render(&mut ctrl);
    assert!(ctrl.handle_char('l')); // tile 0 (wid 10)
    render(&mut ctrl);
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 10,
        lines: vec!["pane-one-live".into()],
    }));
    let buf_t1 = render(&mut ctrl);

    // Switch to uncached open tile 1 (wid 11): card keeps full height (bottom cap at same row).
    assert!(ctrl.handle_char('l'));
    let buf_t2_loading = render(&mut ctrl);
    let peek = ctrl.hit_map.peek;
    let bot_y = peek.bottom() - 1;
    assert_eq!(
        buf_t1[(peek.x + 1, bot_y)].symbol(),
        T::VG_CAP_BL.to_string()
    );
    assert_eq!(
        buf_t2_loading[(peek.x + 1, bot_y)].symbol(),
        T::VG_CAP_BL.to_string(),
        "uncached open pane must keep full card height instead of collapsing"
    );
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 11,
        lines: vec!["pane-two-live".into()],
    }));
    let buf_t2_live = render(&mut ctrl);
    assert!(peek_text(&buf_t2_live, peek).contains("pane-two-live"));

    // Switch back to tile 0 (wid 10): cached preview renders immediately on frame 0 without loading flash.
    assert!(ctrl.handle_char('h'));
    let buf_t1_back = render(&mut ctrl);
    let txt_back = peek_text(&buf_t1_back, peek);
    assert!(txt_back.contains("pane-one-live"));
    assert!(!txt_back.contains("loading preview"));

    // Closing window 11 in a snapshot prunes its cached preview; hiding clears all cached previews.
    let mut pruned = sample_snapshot(false, None);
    pruned
        .snapshot
        .session_panes
        .get_mut("dev")
        .unwrap()
        .retain(|p| p.window_id != Some(11));
    ctrl.apply_snapshot(pruned);
    assert!(ctrl.preview_lines(11).is_none());
    assert!(ctrl.preview_lines(10).is_some());

    ctrl.begin_hide();
    assert!(ctrl.preview_lines(10).is_none());
}

#[test]
fn narrow_splits_keep_shortcuts_and_inspector_in_sync() {
    let mut ctrl = HubController::new("sessions");
    let mut msg = sample_snapshot(true, Some("sessions"));
    let panes = msg.snapshot.session_panes.get_mut("dev").unwrap();
    for i in 3..=8 {
        panes.push(StatusEntry {
            key: format!("pane:t{i}"),
            hc_id: format!("t{i}"),
            window_id: Some(i * 10),
            ..Default::default()
        });
    }
    let tab = &mut msg.snapshot.session_tabs.get_mut("dev").unwrap()[0];
    tab.panes = panes.iter().map(|p| p.hc_id.clone()).collect();
    tab.splits = None;
    ctrl.apply_snapshot(msg);
    // Not enough room for even two cards side-by-side.
    render_and_commit(&mut ctrl, 48, 15);
    assert_eq!(ctrl.hit_map.tiles.len(), 8);
    assert!(ctrl.handle_char('l'));
    assert!(ctrl.handle_char('8'));
    render_and_commit(&mut ctrl, 48, 15);
    let tile = ctrl.current_tile().unwrap();
    assert_eq!(tile.rect.height, 3);
    assert_eq!(tile.entry.hc_id, "t8");
    assert_eq!(ctrl.inspected_window_id, Some(80));
    assert!(ctrl.handle_char('k'));
    render_and_commit(&mut ctrl, 48, 15);
    assert_eq!(ctrl.inspected_window_id, Some(70));
    assert_eq!(ctrl.current_tile().unwrap().rect.height, 3);
}

#[test]
fn prompt_scroll_and_cursor_use_whole_graphemes() {
    for glyph in ["界", "👩‍💻"] {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, None));
        assert!(ctrl.handle_char('a'));
        assert!(ctrl.handle_text(&glyph.repeat(25), true));
        let area = Rect::new(0, 0, 120, 24);
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, &ctrl);
        let (cx, y) = layout.cursor_xy.unwrap();
        let start = layout.hit_map.modal_rect.unwrap().x + 3;
        // 50-cell field: reserve the cursor cell and scroll past one full glyph.
        assert_eq!(cx, start + 48);
        for x in (start..cx).step_by(2) {
            assert_eq!(buf[(x, y)].symbol(), glyph);
        }
        assert_eq!(buf[(cx, y)].symbol(), " ");
    }
}

#[test]
fn prompt_editing_validation_and_confirm_flow() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    render_and_commit(&mut ctrl, 100, 24);
    ctrl.take_actions();

    // Open new-session prompt and attempt duplicate name "dev" -> inline error.
    assert!(ctrl.handle_char('a'));
    assert!(matches!(ctrl.mode, Mode::Prompt(_)));
    assert!(ctrl.handle_text("dev", false));
    let cursor = render_and_commit(&mut ctrl, 100, 24);
    assert!(cursor.is_some());
    assert!(ctrl.submit_prompt());
    assert!(matches!(ctrl.mode, Mode::Prompt(_)));
    assert!(prompt(&ctrl).error.contains("already exists"));

    // Backspace deletes last char; Ctrl+H deletes another; Ctrl+Backspace deletes word.
    assert!(ctrl.handle_key(KeyEvent {
        code: KeyCode::Backspace,
        mods: Modifiers::default(),
    }));
    assert_eq!(prompt(&ctrl).input.value(), "de");
    assert!(ctrl.handle_key(KeyEvent {
        code: KeyCode::Char('h'),
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert_eq!(prompt(&ctrl).input.value(), "d");
    assert!(ctrl.handle_text("raft-old", false));
    assert!(ctrl.handle_key(KeyEvent {
        code: KeyCode::Backspace,
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert_eq!(prompt(&ctrl).input.value(), "draft-");

    // Ctrl+U clears line, type valid name, submit -> emits `create`.
    assert!(ctrl.handle_key(KeyEvent {
        code: KeyCode::Char('u'),
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert!(ctrl.handle_text("feature-x", false));
    assert!(ctrl.submit_prompt());
    assert!(matches!(ctrl.mode, Mode::Normal));
    let acts = ctrl.take_actions();
    assert_eq!(
        acts[0].action,
        HubAction::Create {
            session: "feature-x".into(),
        }
    );
    let req_id = acts[0].id.unwrap();

    // Boss reply updates status_note.
    assert!(ctrl.apply_reply(ReplyMessage {
        id: Some(req_id),
        error: None,
    }));
    assert_eq!(ctrl.toast_text(), "created feature-x");

    // Delete confirm flow (`x` -> `y`) targets the optimistically selected `feature-x`.
    assert_eq!(ctrl.selected_key, "session:feature-x");
    assert!(ctrl.handle_char('x'));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    render_and_commit(&mut ctrl, 100, 24);
    ctrl.take_actions();
    assert!(ctrl.handle_char('y'));
    assert!(matches!(ctrl.mode, Mode::Normal));
    let acts = ctrl.take_actions();
    assert_eq!(
        acts[0].action,
        HubAction::Rm {
            session: "feature-x".into(),
        }
    );
}

#[test]
fn hover_and_click_delete_buttons_across_session_inbox_and_pane() {
    use crate::theme as T;
    use ratatui::style::Modifier;

    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    let area = Rect::new(0, 0, 120, 26);

    let render_buf = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let layout = render_frame(&mut buf, area, ctrl);
        ctrl.commit_render(layout);
        buf
    };

    let buf = render_buf(&mut ctrl);
    // Session `dev`, inbox `osc:10:`, and pane tiles expose hover delete targets.
    let sess_hit = ctrl
        .hit_map
        .delete_hits
        .iter()
        .find(|h| h.target == DeleteTarget::LeftRow("session:dev".to_owned()))
        .cloned()
        .expect("expected delete hit on session dev");
    let inbox_hit = ctrl
        .hit_map
        .delete_hits
        .iter()
        .find(|h| h.target == DeleteTarget::LeftRow("osc:10:".to_owned()))
        .cloned()
        .expect("expected delete hit on inbox agent");
    let tile_hit = ctrl
        .hit_map
        .delete_hits
        .iter()
        .find(|h| h.target == DeleteTarget::Tile("pane:t2".to_owned()))
        .cloned()
        .expect("expected delete hit on pane tile t2");

    // Unhovered cards do not render the '×' glyph.
    for h in [&sess_hit, &inbox_hit, &tile_hit] {
        assert_ne!(buf[(h.rect.x + 1, h.rect.y)].symbol(), "\u{00d7}");
    }

    // Hovering a tile body reveals muted '×'; hovering directly on '×' turns it bold red.
    assert!(ctrl.handle_mouse_move(tile_hit.rect.x - 2, tile_hit.rect.y));
    let buf_row_hov = render_buf(&mut ctrl);
    let cell_muted = &buf_row_hov[(tile_hit.rect.x + 1, tile_hit.rect.y)];
    assert_eq!(cell_muted.symbol(), "\u{00d7}");
    assert_eq!(cell_muted.fg, T::OV1);

    assert!(ctrl.handle_mouse_move(tile_hit.rect.x + 1, tile_hit.rect.y));
    assert_eq!(
        ctrl.hover.delete,
        Some(DeleteTarget::Tile("pane:t2".to_owned()))
    );
    let buf_del_hov = render_buf(&mut ctrl);
    let cell_red = &buf_del_hov[(tile_hit.rect.x + 1, tile_hit.rect.y)];
    assert_eq!(cell_red.symbol(), "\u{00d7}");
    assert_eq!(cell_red.fg, T::RED);
    assert!(cell_red.modifier.contains(Modifier::BOLD));

    // 1. Clicking '×' on pane tile t2 opens close-pane confirmation.
    assert!(ctrl.handle_click(tile_hit.rect.x + 1, tile_hit.rect.y, false));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    assert_eq!(
        confirmation(&ctrl).action,
        HubAction::RmTerminal { hc_id: "t2".into() }
    );
    assert!(ctrl.confirm_delete(false));

    // 2. Clicking '×' on session dev opens delete-session confirmation.
    render_buf(&mut ctrl);
    assert!(ctrl.handle_click(sess_hit.rect.x + 1, sess_hit.rect.y, false));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    assert_eq!(
        confirmation(&ctrl).action,
        HubAction::Rm {
            session: "dev".into()
        }
    );
    assert!(ctrl.confirm_delete(false));

    // 3. Clicking '×' on inbox entry opens delete-terminal confirmation.
    render_buf(&mut ctrl);
    assert!(ctrl.handle_click(inbox_hit.rect.x + 1, inbox_hit.rect.y, false));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    assert_eq!(
        confirmation(&ctrl).action,
        HubAction::RmTerminal { hc_id: "t1".into() }
    );
    assert!(ctrl.confirm_delete(false));
}

#[test]
fn pending_changes_survive_reopen_and_view_switches() {
    for (shown, view) in [(true, None), (false, Some("inbox")), (true, Some("inbox"))] {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        ctrl.run_action(
            HubAction::Rm {
                session: "dev".into(),
            },
            "deleted dev",
        );
        let id = ctrl.take_actions().last().unwrap().id;
        if shown {
            ctrl.begin_hide();
        }
        ctrl.apply_snapshot(sample_snapshot(shown, view));
        assert!(!ctrl.session_exists("dev"));
        assert!(ctrl.apply_reply(ReplyMessage {
            id,
            error: Some("denied".into())
        }));
        assert!(ctrl.session_exists("dev"));
        assert_eq!(ctrl.toast_text(), "denied");
    }
}

#[test]
fn replay_preserves_authoritative_rename_and_layout_in_any_reply_order() {
    for replies in [&[][..], &[2], &[3], &[2, 3], &[3, 2]] {
        let mut ctrl = HubController::new("sessions");
        let mut initial = sample_snapshot(true, None);
        initial.snapshot = StatusSnapshot::default();
        ctrl.apply_snapshot(initial);
        ctrl.run_action(
            HubAction::Create {
                session: "vps:slow".into(),
            },
            "slow",
        );
        ctrl.run_action(
            HubAction::Create {
                session: "draft".into(),
            },
            "created",
        );
        ctrl.run_action(
            HubAction::Rename {
                session: "draft".into(),
                new_name: "dev".into(),
            },
            "renamed",
        );
        for &id in replies {
            assert!(ctrl.apply_reply(ReplyMessage {
                id: Some(id),
                error: None
            }));
        }

        let fresh = sample_snapshot(false, None);
        ctrl.apply_snapshot(fresh.clone());
        assert!(ctrl.session_exists("vps:slow"));
        assert!(ctrl.apply_reply(ReplyMessage {
            id: Some(1),
            error: Some("offline".into())
        }));
        assert!(!ctrl.session_exists("vps:slow"));
        assert!(!ctrl.session_exists("draft"));
        assert_eq!(
            ctrl.snapshot.entries, fresh.snapshot.entries,
            "replies: {replies:?}"
        );
        assert_eq!(ctrl.snapshot.session_panes, fresh.snapshot.session_panes);
        assert_eq!(ctrl.snapshot.session_tabs, fresh.snapshot.session_tabs);

        // An acknowledged rename must not recreate a session removed by a later snapshot.
        if replies.contains(&3) {
            let mut next = sample_snapshot(false, None);
            next.snapshot = StatusSnapshot::default();
            ctrl.apply_snapshot(next);
            assert!(!ctrl.session_exists("draft") && !ctrl.session_exists("dev"));
        }
    }
}

#[test]
fn new_pane_waits_for_a_reply_without_retaining_completed_patches() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, None));
    ctrl.run_action(
        HubAction::NewPane {
            session: "dev".into(),
            location: "tab",
            window_id: None,
            cwd: None,
        },
        "new tab",
    );
    ctrl.run_action(
        HubAction::Create {
            session: "temporary".into(),
        },
        "created",
    );
    assert!(ctrl.apply_reply(ReplyMessage {
        id: Some(2),
        error: None
    }));
    ctrl.apply_snapshot(sample_snapshot(false, None));
    assert!(!ctrl.session_exists("temporary"));
    assert!(ctrl.apply_reply(ReplyMessage {
        id: Some(1),
        error: Some("pane failed".into())
    }));
    assert_eq!(ctrl.toast_text(), "pane failed");
}

#[test]
fn out_of_order_replies_only_rollback_the_failed_request() {
    for latest_first in [true, false] {
        let mut ctrl = HubController::new("sessions");
        ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
        let mut create = |name: &str| {
            ctrl.run_action(
                HubAction::Create {
                    session: name.into(),
                },
                format!("created {name}"),
            );
            ctrl.take_actions().last().unwrap().id
        };
        let first = create("one");
        let second = create("two");
        ctrl.apply_snapshot(sample_snapshot(false, None));
        assert!(ctrl.session_exists("one") && ctrl.session_exists("two"));
        let failure = ReplyMessage {
            id: first,
            error: Some("failed".into()),
        };
        let success = ReplyMessage {
            id: second,
            error: None,
        };
        let replies = if latest_first {
            [success, failure]
        } else {
            [failure, success]
        };
        for reply in replies {
            assert!(ctrl.apply_reply(reply));
            assert!(ctrl.session_exists("two"));
        }
        assert!(!ctrl.session_exists("one"));
        assert_eq!(ctrl.selected_key, "session:two");
        assert!(!ctrl.apply_reply(ReplyMessage {
            id: second,
            error: Some("late".into())
        }));
    }
}

#[test]
fn snapshot_replay_does_not_reselect_a_pending_session() {
    let mut ctrl = HubController::new("sessions");
    ctrl.apply_snapshot(sample_snapshot(true, Some("sessions")));
    ctrl.run_action(
        HubAction::Create {
            session: "one".into(),
        },
        "created one",
    );
    assert!(ctrl.select_row_key("session:dev"));
    ctrl.apply_snapshot(sample_snapshot(false, None));
    assert_eq!(ctrl.selected_key, "session:dev");
    assert!(ctrl.session_exists("one"));
    assert!(!ctrl.select_machine(""));
    assert_eq!(ctrl.selected_key, "session:dev");
}

#[test]
fn optimistic_create_delete_rename_and_error_rollback() {
    let mut ctrl = HubController::new("sessions");
    let base_snap = sample_snapshot(true, Some("sessions"));
    assert!(ctrl.apply_snapshot(base_snap.clone()));

    // 1. Optimistic create inserts and selects the new session immediately on frame 0.
    ctrl.run_action(
        HubAction::Create {
            session: "fresh".into(),
        },
        "created fresh",
    );
    let acts = ctrl.take_actions();
    let req_id = acts.last().unwrap().id;
    assert!(ctrl.rows.iter().any(|r| r.key == "session:fresh"));
    assert_eq!(ctrl.selected_key, "session:fresh");
    assert_eq!(ctrl.toast_text(), "creating fresh…");

    // Error reply rolls back the optimistic session cleanly.
    assert!(ctrl.apply_reply(ReplyMessage {
        id: req_id,
        error: Some("backend error".to_owned()),
    }));
    assert!(!ctrl.rows.iter().any(|r| r.key == "session:fresh"));
    assert_eq!(ctrl.toast_text(), "backend error");

    // 2. Optimistic delete removes session immediately AND survives a stale mid-flight snapshot.
    ctrl.run_action(
        HubAction::Rm {
            session: "dev".into(),
        },
        "deleted dev",
    );
    let acts2 = ctrl.take_actions();
    let del_id = acts2.last().unwrap().id;
    assert!(!ctrl.rows.iter().any(|r| r.key == "session:dev"));
    assert_eq!(ctrl.toast_text(), "deleting dev…");

    let mut mid_flight = base_snap.clone();
    mid_flight.shown = false;
    mid_flight.view = None;
    assert!(ctrl.apply_snapshot(mid_flight));
    assert!(
        !ctrl.rows.iter().any(|r| r.key == "session:dev"),
        "mid-flight ui_dirty snapshot must not resurrect optimistically deleted session"
    );

    assert!(ctrl.apply_reply(ReplyMessage {
        id: del_id,
        error: None,
    }));
    assert_eq!(ctrl.toast_text(), "deleted dev");

    // 3. Optimistic pane delete prunes pane from session_panes and session_tabs on frame 0.
    assert!(ctrl.apply_snapshot(base_snap));
    ctrl.run_action(HubAction::RmTerminal { hc_id: "t2".into() }, "closed t2");
    let dev_panes = ctrl.snapshot.session_panes.get("dev").unwrap();
    assert!(dev_panes.iter().all(|p| p.hc_id != "t2"));
    assert!(dev_panes.iter().any(|p| p.hc_id == "t1"));
}

#[test]
fn peek_preserves_hub_state_and_emits_peek_action() {
    let mut ctrl = HubController::new("inbox");
    assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("inbox"))));
    render_and_commit(&mut ctrl, 100, 20);
    let init_acts = ctrl.take_actions();
    assert!(init_acts.iter().any(|a| {
        a.action
            == HubAction::Inspect {
                window_id: Some(10),
            }
    }));

    // Press `p` on inbox entry `osc:10:` (hc_id = "t1") -> emits `peek` while keeping Hub state.
    let prev_sel = ctrl.selected_key.clone();
    assert!(!ctrl.handle_char('p'));
    assert!(!ctrl.hiding);
    assert_eq!(ctrl.selected_key, prev_sel);
    assert!(matches!(ctrl.mode, Mode::Normal));
    let acts = ctrl.take_actions();
    assert_eq!(
        acts.iter().map(|a| &a.action).collect::<Vec<_>>(),
        vec![&HubAction::Peek { hc_id: "t1".into() }]
    );

    // In sessions view, right-clicking a pane tile emits `peek` without hiding or moving selection.
    assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
    render_and_commit(&mut ctrl, 100, 20);
    assert!(ctrl.handle_char('l'));
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);
    ctrl.take_actions();
    let tile = ctrl.hit_map.tiles[1].clone();
    assert!(!ctrl.handle_click(tile.rect.x, tile.rect.y, true));
    assert!(!ctrl.hiding);
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);
    let acts = ctrl.take_actions();
    assert_eq!(
        acts.last().unwrap().action,
        HubAction::Peek {
            hc_id: tile.entry.hc_id
        }
    );

    // In Panes column, `a` creates a new tab and `t` is unused.
    assert!(!ctrl.handle_char('t'));
    assert!(ctrl.handle_char('a'));
    assert!(matches!(ctrl.mode, Mode::Normal));
    let tab_acts = ctrl.take_actions();
    assert!(matches!(
        tab_acts.last().map(|a| &a.action),
        Some(HubAction::NewPane {
            location: "tab",
            ..
        })
    ));
}

#[test]
fn floating_modals_slide_in_toasts_and_top_host_bar() {
    use ratatui::style::Color;

    let mut ctrl = HubController::new("sessions");
    assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
    render_and_commit(&mut ctrl, 120, 26);

    // 1. Attached 2-row top host bar renders machine tabs on rows 0..2 without `[` / `]` buttons;
    //    `[` / `]` keys still cycle machines from any column and both cap/body rows are clickable.
    assert_eq!(ctrl.hit_map.host_pills.len(), 2);
    assert_eq!(ctrl.hit_map.host_pills[0].rect.height, 2);
    assert_eq!(ctrl.active_machine, "");
    assert!(ctrl.handle_char(']'));
    assert_eq!(ctrl.active_machine, "vps");
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.handle_char('['));
    assert_eq!(ctrl.active_machine, "");

    assert!(
        !ctrl
            .hit_map
            .buttons
            .iter()
            .any(|b| matches!(b.target, "[" | "]")),
        "Host Bar must not render clickable `[` or `]` buttons"
    );
    let remote = ctrl
        .hit_map
        .host_pills
        .iter()
        .find(|p| p.target == "vps")
        .cloned()
        .expect("vps host pill hitbox");
    assert_eq!(remote.rect.y, 0);

    let mut ibuf = Buffer::empty(Rect::new(0, 0, 120, 26));
    let _ = render_frame(&mut ibuf, Rect::new(0, 0, 120, 26), &ctrl);
    let host_cap_row: String = (0..120).map(|x| ibuf[(x, 0)].symbol()).collect();
    let host_body_row: String = (0..120).map(|x| ibuf[(x, 1)].symbol()).collect();
    assert!(
        !host_body_row.contains('[') && !host_body_row.contains(']'),
        "Host Bar row must not contain `[` or `]` chrome:\n{host_body_row}"
    );
    // Active machine (`local`) carries glowing CYAN top cap; inactive (`vps`) uses standard cap; Row 1 has hairline rule.
    assert!(
        host_cap_row.contains(crate::theme::VG_TAB_TL_CYAN)
            && host_cap_row.contains(crate::theme::VG_TAB_TOP_CYAN),
        "expected CYAN top accent cap on active machine:\n{host_cap_row:?}"
    );
    assert!(
        host_cap_row.contains(crate::theme::VG_TAB_TL),
        "expected standard top cap on inactive machine:\n{host_cap_row:?}"
    );
    assert!(
        host_body_row.contains(crate::theme::VG_TAB_RULE),
        "expected bottom hairline rule on Row 1:\n{host_body_row:?}"
    );
    // Three independent precision glass boxes sit directly below the 2-row Host Bar (row 2).
    let top_boxes: String = (0..120).map(|x| ibuf[(x, 2)].symbol()).collect();
    assert_eq!(top_boxes.matches(crate::theme::VG_FRAME_TL).count(), 3);
    assert_eq!(top_boxes.matches(crate::theme::VG_FRAME_TR).count(), 3);
    assert_eq!(ibuf[(0, 2)].fg, crate::theme::CYAN);

    let pills_local = ctrl.hit_map.host_pills.clone();
    // Clicking Row 1 (body) selects vps; clicking Row 0 (top cap) selects local; wheel on Row 1 cycles.
    assert!(ctrl.handle_click(remote.rect.x + 1, remote.rect.y + 1, false));
    assert_eq!(ctrl.active_machine, "vps");
    render_and_commit(&mut ctrl, 120, 26);
    assert_eq!(
        ctrl.hit_map.host_pills, pills_local,
        "selecting another machine must not shift host pill widths or positions"
    );
    let local = ctrl
        .hit_map
        .host_pills
        .iter()
        .find(|p| p.target.is_empty())
        .cloned()
        .expect("local host pill hitbox");
    assert!(ctrl.handle_click(local.rect.x + 1, local.rect.y, false));
    assert_eq!(ctrl.active_machine, "");
    // Mouse wheel over Host Bar must not switch active host.
    assert!(!ctrl.handle_mouse_wheel(local.rect.x + 1, 1, false));
    assert_eq!(ctrl.active_machine, "");
    assert!(!ctrl.handle_mouse_wheel(local.rect.x + 1, 0, true));
    assert_eq!(ctrl.active_machine, "");

    ctrl.focus_col = FocusCol::Panes;
    render_and_commit(&mut ctrl, 120, 26);
    assert!(ctrl.handle_char(']'));
    assert_eq!(ctrl.active_machine, "vps");
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.handle_char('['));
    assert_eq!(ctrl.active_machine, "");

    // 2. Prompt opens as a floating centered modal preserving Reset backdrop; outside click cancels.
    assert!(ctrl.handle_char('a'));
    assert!(matches!(ctrl.mode, Mode::Prompt(_)));
    let area = Rect::new(0, 0, 120, 26);
    let mut buf = Buffer::empty(area);
    let layout = render_frame(&mut buf, area, &ctrl);
    let modal = layout.hit_map.modal_rect.expect("prompt modal_rect");
    assert!(modal.x > 10 && modal.y > 4);
    assert_eq!(buf[(0, 0)].bg, Color::Reset);
    assert_eq!(buf[(modal.x, modal.y)].bg, Color::Reset);
    assert_eq!(buf[(modal.x + 1, modal.y + 1)].bg, Color::Reset);
    let cur = layout.cursor_xy.expect("prompt cursor");
    assert!(cur.0 > modal.x && cur.0 < modal.right() && cur.1 > modal.y && cur.1 < modal.bottom());
    assert_eq!(buf[(cur.0, cur.1)].bg, crate::theme::TILE_BG);
    ctrl.commit_render(layout);
    assert!(ctrl.handle_click(0, 0, false));
    assert!(matches!(ctrl.mode, Mode::Normal));

    // 3. Confirm opens as a floating centered modal on Color::Reset; outside click cancels.
    assert!(ctrl.handle_char('x'));
    assert!(matches!(ctrl.mode, Mode::ConfirmRm(_)));
    let mut cf_buf = Buffer::empty(area);
    let cf_layout = render_frame(&mut cf_buf, area, &ctrl);
    let cf_modal = cf_layout.hit_map.modal_rect.expect("confirm modal_rect");
    assert_eq!(cf_buf[(cf_modal.x, cf_modal.y)].bg, Color::Reset);
    assert_eq!(cf_buf[(cf_modal.x + 2, cf_modal.y + 2)].bg, Color::Reset);
    ctrl.commit_render(cf_layout);
    assert!(ctrl.handle_click(0, 0, false));
    assert!(matches!(ctrl.mode, Mode::Normal));

    // 4. Floating top-right slide-in toast renders at body_y0 inside right border, click & TTL dismiss.
    ctrl.set_toast("created fresh", false);
    assert!(ctrl.toast.is_some());
    if let Some(t) = ctrl.toast.as_mut() {
        t.created_at = Instant::now() - Duration::from_millis(TOAST_SLIDE_MS + 50);
    }
    let mut toast_buf = Buffer::empty(area);
    let t_layout = render_frame(&mut toast_buf, area, &ctrl);
    let tr = t_layout.hit_map.toast_rect.expect("floating toast_rect");
    assert_eq!(tr.y, t_layout.hit_map.left.y);
    assert!(tr.right() < area.width);
    assert_eq!(
        toast_buf[(area.width - 1, tr.y)].symbol(),
        crate::theme::VG_FRAME_V.to_string()
    );
    ctrl.commit_render(t_layout);
    assert!(ctrl.handle_click(tr.x + 1, tr.y, false));
    assert!(ctrl.toast.is_none());
    assert!(ctrl.toast_text().is_empty());

    ctrl.set_toast("renamed to dev2", false);
    let expired =
        ctrl.toast.as_ref().unwrap().created_at + Duration::from_millis(TOAST_OK_TTL_MS + 10);
    assert!(ctrl.tick_toast(expired));
    assert!(ctrl.toast.is_none());
}

#[test]
fn clicking_anywhere_in_column_switches_focus_col() {
    let mut ctrl = HubController::new("sessions");
    assert!(ctrl.apply_snapshot(sample_snapshot(true, Some("sessions"))));
    render_and_commit(&mut ctrl, 130, 28);
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

    let left_x = ctrl.hit_map.left.x + 2;
    let panes_x = ctrl.hit_map.panes.x + 2;
    let peek_x = ctrl.hit_map.panes.right() + 4;
    let panes_empty_y = ctrl.hit_map.left.bottom() - 2;
    let left_div_y = ctrl.hit_map.left_div_y.expect("expected left divider");
    let top_empty_y = left_div_y - 2;
    let header_y = ctrl.hit_map.left.y - 1;

    // 1. Clicking empty space inside the Panes box focuses Panes.
    assert!(ctrl.handle_click(panes_x, panes_empty_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);

    // 2. Clicking empty space inside the spacious Top box (Sessions) focuses Left + Sessions.
    assert!(
        !ctrl
            .hit_map
            .left_rows
            .iter()
            .any(|h| h.rect.contains(Position::new(left_x, top_empty_y)))
    );
    assert!(ctrl.handle_click(left_x, top_empty_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

    // 3. Clicking the Bottom box header/divider switches to Inbox in Left.
    assert!(ctrl.handle_click(left_x + 8, left_div_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);

    // 4. Clicking Left column top header row switches back to Sessions.
    assert!(ctrl.handle_click(left_x, header_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

    // 5. Clicking inside the 3rd Peek box focuses FocusCol::Peek.
    assert!(ctrl.handle_click(peek_x, panes_empty_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Peek);
    assert!(!ctrl.handle_click(peek_x, panes_empty_y, false));

    // 6. Clicking empty space on the bottom action bar does NOT change focus_col.
    let bar_y = ctrl.hit_map.left.bottom() + 1;
    let bar_empty_x = ctrl.hit_map.panes.right().saturating_sub(4);
    assert!(!ctrl.handle_click(bar_empty_x, bar_y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Peek);
}

#[test]
fn empty_host_focuses_sessions_and_skips_empty_inbox_and_panes() {
    let mut snap = sample_snapshot(true, Some("inbox"));
    snap.snapshot
        .machines
        .push(("empty".into(), "connected".into()));

    let mut ctrl = HubController::new("inbox");
    assert!(ctrl.apply_snapshot(snap));
    assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
    render_and_commit(&mut ctrl, 120, 24);

    // Switching to a remote machine with 0 sessions and 0 inbox items focuses Sessions
    // (`a  new session`) instead of leaving focus on empty Inbox.
    assert!(ctrl.select_machine("empty"));
    assert_eq!(ctrl.active_machine, "empty");
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.selected_key.is_empty());
    render_and_commit(&mut ctrl, 120, 24);

    // Empty Inbox and empty Panes remain unfocusable; `a` creates a session on `empty`.
    assert!(!ctrl.toggle_section());
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(!ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.handle_char('a'));
    assert!(matches!(ctrl.mode, Mode::Prompt(_)));
    assert_eq!(prompt(&ctrl).machine.as_deref(), Some("empty"));
}

#[test]
fn inbox_focus_survives_switching_to_no_agents_machine_and_back() {
    let mut snap = sample_snapshot(true, Some("inbox"));
    // Give `vps` a second session (still 0 agents) and add a completely empty host.
    snap.snapshot.entries.push(StatusEntry {
        key: "session:vps:ops".into(),
        section: "session".into(),
        state: "detached".into(),
        title: "vps:ops".into(),
        session: "vps:ops".into(),
        ..Default::default()
    });
    snap.snapshot
        .machines
        .push(("empty".into(), "connected".into()));

    let mut ctrl = HubController::new("inbox");
    assert!(ctrl.apply_snapshot(snap.clone()));
    assert_eq!(ctrl.active_machine, "");
    assert_eq!(ctrl.top_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl.selected_key, "osc:10:");

    // 1. Switch to `vps` (has sessions, 0 agents) -> falls back to Sessions.
    //    Browsing `vps` sessions with `j` must NOT overwrite the `ctrl+.` Inbox preference.
    assert!(ctrl.select_machine("vps"));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert_eq!(ctrl.selected_key, "session:vps:prod");
    assert!(ctrl.handle_char('j'));
    assert_eq!(ctrl.selected_key, "session:vps:ops");
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);

    // 2. Switch back to `local` (has agents) -> must restore focus to Agents (Inbox)!
    assert!(ctrl.select_machine(""));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl.selected_key, "osc:10:");

    // 3. Switch to `empty` (0 sessions, 0 agents) and back -> must also restore Agents (Inbox)!
    assert!(ctrl.select_machine("empty"));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(ctrl.select_machine(""));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl.selected_key, "osc:10:");

    // 4. Explicit switch to Sessions on `local` (`Tab`) IS preserved across machine switches.
    assert!(ctrl.toggle_section());
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(ctrl.select_machine("vps"));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(ctrl.select_machine(""));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert_eq!(ctrl.selected_key, "session:dev");

    // 5. Opening `ctrl+.` directly on a no-agents host (`vps`) falls back to Sessions on `vps`,
    //    then switching to `local` (which has agents) focuses Agents (Inbox).
    let mut snap_vps = snap;
    snap_vps.snapshot.current_session = "vps:prod".into();
    let mut ctrl2 = HubController::new("inbox");
    assert!(ctrl2.apply_snapshot(snap_vps));
    assert_eq!(ctrl2.active_machine, "vps");
    assert_eq!(ctrl2.focused_pane, HUB_VIEW_SESSIONS);
    assert!(ctrl2.select_machine(""));
    assert_eq!(ctrl2.focused_pane, HUB_VIEW_INBOX);
    assert_eq!(ctrl2.selected_key, "osc:10:");
}

#[test]
fn hidden_sessions_tag_only_yazi_dot_scope_and_daemon_show_hidden() {
    let mut snap = sample_snapshot(true, Some("sessions"));
    // Add an open hidden session (`logs`) and a detached hidden session (`worker`).
    snap.snapshot.entries.push(StatusEntry {
        key: "session:logs".into(),
        section: "session".into(),
        state: "open".into(),
        session: "logs".into(),
        hidden: true,
        ..Default::default()
    });
    snap.snapshot.entries.push(StatusEntry {
        key: "session:worker".into(),
        section: "session".into(),
        state: "detached".into(),
        session: "worker".into(),
        hidden: true,
        ..Default::default()
    });

    let mut ctrl = HubController::new("sessions");
    assert!(ctrl.apply_snapshot(snap));
    render_and_commit(&mut ctrl, 120, 24);

    // 1. When show_hidden == false, open hidden `logs` stays visible while detached `worker` is tucked.
    let session_names: Vec<&str> = ctrl
        .rows
        .iter()
        .filter(|r| r.is_session())
        .map(|r| r.entry.session.as_str())
        .collect();
    assert_eq!(session_names, vec!["dev", "logs"]);

    // 2. Pressing `H` on open session `dev` is Tag Only: emits SetHidden(true), keeps `dev` open & visible.
    assert_eq!(ctrl.selected_key, "session:dev");
    ctrl.take_actions();
    assert!(ctrl.handle_char('H'));
    let acts = ctrl.take_actions();
    assert_eq!(acts.len(), 1);
    let hide_req_id = acts[0].id;
    assert_eq!(
        acts[0].action,
        HubAction::SetHidden {
            session: "dev".into(),
            hidden: true,
        }
    );
    assert!(
        ctrl.rows
            .iter()
            .any(|r| r.key == "session:dev" && r.entry.hidden && r.entry.state == "open")
    );

    // 3. Pressing `.` in Sessions emits SetShowHidden(true) and reveals tucked `worker` in 0 ms.
    assert!(ctrl.handle_char('.'));
    let acts = ctrl.take_actions();
    assert_eq!(acts.len(), 1);
    let dot_req_id = acts[0].id;
    assert_eq!(
        acts[0].action,
        HubAction::SetShowHidden { show_hidden: true }
    );
    assert!(ctrl.snapshot.show_hidden);
    assert!(ctrl.rows.iter().any(|r| r.key == "session:worker"));

    // Settle pending RPC replies, then re-open Hub (`shown: true`) with daemon-owned `show_hidden: true`.
    ctrl.apply_reply(ReplyMessage {
        id: hide_req_id,
        error: None,
    });
    ctrl.apply_reply(ReplyMessage {
        id: dot_req_id,
        error: None,
    });
    let mut reopen = sample_snapshot(true, Some("sessions"));
    reopen.snapshot.show_hidden = true;
    reopen.snapshot.entries.push(StatusEntry {
        key: "session:worker".into(),
        section: "session".into(),
        state: "detached".into(),
        session: "worker".into(),
        hidden: true,
        ..Default::default()
    });
    assert!(ctrl.apply_snapshot(reopen));
    assert!(ctrl.snapshot.show_hidden);
    assert!(ctrl.rows.iter().any(|r| r.key == "session:worker"));
    render_and_commit(&mut ctrl, 120, 24);

    // 5. `.` is strictly scoped to Left + Sessions: no-op in Inbox, Panes, and Peek.
    assert!(ctrl.focus_section(HUB_VIEW_INBOX));
    ctrl.take_actions();
    assert!(!ctrl.handle_char('.'));
    assert!(ctrl.take_actions().is_empty());

    assert!(ctrl.focus_section(HUB_VIEW_SESSIONS));
    assert_eq!(ctrl.selected_key, "session:dev");
    render_and_commit(&mut ctrl, 120, 24);
    ctrl.take_actions();
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert!(!ctrl.handle_char('.'));
    assert!(ctrl.handle_char('l'));
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Peek);
    assert!(!ctrl.handle_char('.'));
    assert!(ctrl.take_actions().is_empty());

    // 6. Clicking the Sessions top-border `[👻 N]` indicator focuses Sessions and toggles show_hidden.
    let toggle_rect = ctrl
        .hit_map
        .hidden_toggle
        .expect("expected top-border hidden_toggle rect");
    assert!(ctrl.handle_click(toggle_rect.x, toggle_rect.y, false));
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(!ctrl.snapshot.show_hidden);
    let toggle_acts = ctrl.take_actions();
    let last_act = toggle_acts.last().unwrap();
    assert_eq!(
        last_act.action,
        HubAction::SetShowHidden { show_hidden: false }
    );
    ctrl.apply_reply(ReplyMessage {
        id: last_act.id,
        error: None,
    });

    // 7. All-hidden host (0 visible sessions, 0 inbox items): Sessions keeps focus and `.` reveals them!
    let all_hidden = SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![StatusEntry {
                key: "session:daemon1".into(),
                section: "session".into(),
                state: "detached".into(),
                session: "daemon1".into(),
                hidden: true,
                ..Default::default()
            }],
            show_hidden: false,
            ..Default::default()
        },
        shown: true,
        view: Some("sessions".into()),
    };
    assert!(ctrl.apply_snapshot(all_hidden));
    assert_eq!(ctrl.focused_pane, HUB_VIEW_SESSIONS);
    assert!(ctrl.rows.is_empty());
    ctrl.take_actions();
    assert!(ctrl.handle_char('.'));
    assert!(ctrl.snapshot.show_hidden);
    assert_eq!(ctrl.rows.len(), 1);
    assert_eq!(ctrl.selected_key, "session:daemon1");
}

#[test]
fn quick_search_ctrl_a_w_vs_slash_navigation_deep_pane_jump_and_live_refresh() {
    let mut snap = sample_snapshot(true, Some("sessions"));
    // Add 2 panes on detached remote `vps:prod` + a tucked hidden daemon `redis`.
    snap.snapshot.session_panes.insert(
        "vps:prod".into(),
        vec![
            StatusEntry {
                key: "pane:vps/t1".into(),
                section: "pane".into(),
                state: "blocked".into(),
                app: "claude".into(),
                title: "Fix OAuth".into(),
                session: "vps:prod".into(),
                cwd: "/srv/api".into(),
                hc_id: "vps/t1".into(),
                unseen: true,
                ..Default::default()
            },
            StatusEntry {
                key: "pane:vps/t2".into(),
                section: "pane".into(),
                state: "live".into(),
                title: "btop".into(),
                session: "vps:prod".into(),
                cwd: "/srv/api".into(),
                hc_id: "vps/t2".into(),
                ..Default::default()
            },
        ],
    );
    snap.snapshot.entries.push(StatusEntry {
        key: "session:redis".into(),
        section: "session".into(),
        state: "detached".into(),
        session: "redis".into(),
        cwd: "/srv/redis".into(),
        hidden: true,
        ..Default::default()
    });

    // 1. Inside 3-pane Hub: `/` enters Mode::Search (`return_to_hub = true`) & emits SetView("search").
    let mut ctrl = HubController::new("sessions");
    assert!(ctrl.apply_snapshot(snap.clone()));
    render_and_commit(&mut ctrl, 120, 24);
    ctrl.take_actions();

    assert!(ctrl.handle_char('/'));
    assert!(matches!(ctrl.mode, Mode::Search(ref s) if s.return_to_hub));
    let acts = ctrl.take_actions();
    assert_eq!(acts.len(), 1);
    assert_eq!(
        acts[0].action,
        HubAction::SetView {
            view: HUB_VIEW_SEARCH
        }
    );

    // Typing `/` Search and pressing `Esc` returns to 3-pane Mode::Normal (never hides Hub!).
    assert!(ctrl.handle_text("vps prod", false));
    match &ctrl.mode {
        Mode::Search(s) => {
            assert_eq!(s.results.len(), 1);
            assert_eq!(s.results[0].key, "sess:vps:prod");
        }
        _ => panic!("expected Mode::Search"),
    }
    render_and_commit(&mut ctrl, 120, 24);

    // Click clear `×` button in search input bar resets query and restores full session list.
    let clear_rect = ctrl
        .hit_map
        .search_clear
        .expect("expected search_clear hit");
    assert!(ctrl.handle_click(clear_rect.x + 1, clear_rect.y, false));
    match &ctrl.mode {
        Mode::Search(s) => {
            assert_eq!(s.input.value(), "");
            assert!(s.results.len() >= 2);
        }
        _ => panic!("expected Mode::Search"),
    }

    // Background snapshot update (`shown: false, view: None`) preserves query & selected item key.
    assert!(ctrl.handle_text("vp", false));
    let mut bg_snap = snap.clone();
    bg_snap.shown = false;
    bg_snap.view = None;
    assert!(ctrl.apply_snapshot(bg_snap));
    match &ctrl.mode {
        Mode::Search(s) => {
            assert_eq!(s.input.value(), "vp");
            assert_eq!(s.results[0].key, "sess:vps:prod");
        }
        _ => panic!("expected Mode::Search"),
    }

    // `Ctrl+O` opens interactive Peek overlay without hiding Hub.
    ctrl.take_actions();
    assert!(!ctrl.handle_key(KeyEvent {
        code: KeyCode::Char('o'),
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert!(!ctrl.hiding);
    let peek_acts = ctrl.take_actions();
    assert_eq!(peek_acts.len(), 1);
    assert_eq!(
        peek_acts[0].action,
        HubAction::Peek {
            hc_id: "vps/t1".into()
        }
    );

    // `Esc` from `/` returns to 3-pane Mode::Normal and emits SetView("sessions").
    assert!(ctrl.handle_key(KeyEvent {
        code: KeyCode::Escape,
        mods: Modifiers::default(),
    }));
    assert!(matches!(ctrl.mode, Mode::Normal));
    assert!(!ctrl.hiding);
    assert_eq!(
        ctrl.take_actions()[0].action,
        HubAction::SetView {
            view: HUB_VIEW_SESSIONS
        }
    );

    // 2. Direct `ctrl+a>w` (`--view search`): `Esc` closes Hub straight back to terminal (`HubAction::Back`).
    let mut direct_snap = snap.clone();
    direct_snap.view = Some("search".into());
    let mut direct = HubController::new("search");
    assert!(direct.apply_snapshot(direct_snap.clone()));
    assert!(matches!(direct.mode, Mode::Search(ref s) if !s.return_to_hub));
    // Must not emit any stray SetView("sessions") on startup!
    assert!(
        direct
            .take_actions()
            .iter()
            .all(|a| !matches!(a.action, HubAction::SetView { .. }))
    );

    assert!(!direct.handle_key(KeyEvent {
        code: KeyCode::Escape,
        mods: Modifiers::default(),
    }));
    assert!(direct.hiding);
    assert!(
        direct
            .take_actions()
            .iter()
            .any(|a| a.action == HubAction::Back)
    );

    // 3. Session jump (`Enter` on collapsed `"vps prod"`) vs Deep-Pane jump (`"vps prod btop"`).
    let mut jump_sess = HubController::new("search");
    jump_sess.apply_snapshot(direct_snap.clone());
    jump_sess.take_actions();
    assert!(jump_sess.handle_text("vps prod", false));
    assert!(!jump_sess.handle_key(KeyEvent {
        code: KeyCode::Enter,
        mods: Modifiers::default(),
    }));
    assert!(jump_sess.hiding);
    assert!(jump_sess.take_actions().iter().any(|a| {
        a.action
            == HubAction::Open {
                session: "vps:prod".into(),
            }
    }));

    let mut jump_pane = HubController::new("search");
    jump_pane.apply_snapshot(direct_snap.clone());
    jump_pane.take_actions();
    assert!(jump_pane.handle_text("vps prod btop", false));
    assert!(!jump_pane.handle_key(KeyEvent {
        code: KeyCode::Enter,
        mods: Modifiers::default(),
    }));
    assert!(jump_pane.hiding);
    assert!(jump_pane.take_actions().iter().any(|a| {
        a.action
            == HubAction::Attach {
                hc_id: "vps/t2".into(),
                session: "vps:prod".into(),
                cwd: "/srv/api".into(),
                title: "btop".into(),
            }
    }));

    // 4. `Ctrl+J` / `Ctrl+K` navigation and `Alt+2` instant jump, plus hidden `👻` surfacing.
    let mut nav = HubController::new("search");
    nav.apply_snapshot(direct_snap);
    nav.take_actions();
    assert!(nav.handle_key(KeyEvent {
        code: KeyCode::Char('j'),
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert!(matches!(nav.mode, Mode::Search(ref s) if s.sel_idx == 1));
    assert!(nav.handle_key(KeyEvent {
        code: KeyCode::Char('k'),
        mods: Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }));
    assert!(matches!(nav.mode, Mode::Search(ref s) if s.sel_idx == 0));

    // Typing `"redis"` surfaces tucked hidden daemon `redis` and `Alt+1` jumps to it!
    assert!(nav.handle_text("redis", false));
    assert!(!nav.handle_key(KeyEvent {
        code: KeyCode::Char('1'),
        mods: Modifiers {
            alt: true,
            ..Default::default()
        },
    }));
    assert!(nav.hiding);
    assert!(nav.take_actions().iter().any(|a| {
        a.action
            == HubAction::Open {
                session: "redis".into(),
            }
    }));
}
