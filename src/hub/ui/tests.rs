use super::inspector::build_inspector_header;
use super::*;
use crate::protocol::{
    HUB_VIEW_ACTIVITY, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS, SnapshotMessage, TabInfo,
};
use ratatui::style::{Color, Modifier};
use std::collections::HashMap;

fn buf_text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn format_elapsed_units() {
    let now = 1_000_000_000u64;
    assert_eq!(format_elapsed(0, now), None);
    assert_eq!(format_elapsed(now + 5_000, now), Some("0s".into()));
    assert_eq!(format_elapsed(now - 12_000, now), Some("12s".into()));
    assert_eq!(format_elapsed(now - 59_999, now), Some("59s".into()));
    assert_eq!(format_elapsed(now - 60_000, now), Some("1m".into()));
    assert_eq!(format_elapsed(now - 180_000, now), Some("3m".into()));
    assert_eq!(format_elapsed(now - 3_600_000, now), Some("1h".into()));
    assert_eq!(format_elapsed(now - 172_800_000, now), Some("2d".into()));
}

#[test]
fn renders_elapsed_and_unseen_indicators_in_peek_and_activity() {
    let now_ms = 1_700_000_000_000u64;
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "dev".to_owned(),
        vec![StatusEntry {
            key: "pane:t1".into(),
            section: "pane".into(),
            state: "done".into(),
            app: "claude".into(),
            title: "claude".into(),
            session: "dev".into(),
            window_id: Some(1),
            hc_id: "t1".into(),
            status_since_ms: now_ms - 180_000,
            unseen: true,
            ..Default::default()
        }],
    );
    let mut session_tabs = HashMap::new();
    session_tabs.insert(
        "dev".to_owned(),
        vec![TabInfo {
            panes: vec!["t1".into()],
            active_hc_id: "t1".into(),
            splits: None,
        }],
    );

    let snapshot = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                title: "dev".into(),
                session: "dev".into(),
                status_counts: vec![("done".into(), 1), ("working".into(), 1)],
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t1:".into(),
                section: "osc".into(),
                state: "done".into(),
                app: "claude".into(),
                title: "claude".into(),
                msg: "all tests passed".into(),
                session: "dev".into(),
                window_id: Some(1),
                hc_id: "t1".into(),
                status_since_ms: now_ms - 180_000, // 3m
                unseen: true,
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t1:sub/1".into(),
                section: "osc".into(),
                state: "working".into(),
                app: "claude".into(),
                record_id: "sub/1".into(),
                title: "indexer".into(),
                session: "dev".into(),
                window_id: Some(1),
                hc_id: "t1".into(),
                status_since_ms: now_ms - 12_000, // 12s
                unseen: false,
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t2:".into(),
                section: "osc".into(),
                state: "error".into(),
                app: "codex".into(),
                title: "codex".into(),
                session: "dev".into(),
                window_id: Some(2),
                hc_id: "t2".into(),
                status_since_ms: now_ms - 3_600_000, // 1h
                unseen: true,
                ..Default::default()
            },
        ],
        session_panes,
        session_tabs,
        machines: Vec::new(),
        error: String::new(),
        current_session: "dev".into(),
        ..Default::default()
    };

    // 1. Sessions Hub renders primary 3m + sub-agent 12s + bold green unseen dot in Peek.
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snapshot.clone(),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let area = Rect::new(0, 0, 140, 26);
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let text = buf_text(&buf, area);
    assert!(text.contains("3m"), "expected 3m elapsed in:\n{text}");
    assert!(
        text.contains("12s"),
        "expected 12s sub-agent elapsed in:\n{text}"
    );

    let eye_sym = T::VG_EYE.to_string();
    let mut found_green_unseen_eye = false;
    for y in 1..area.height - 2 {
        for x in layout.hit_map.left.right() + 1..area.width - 1 {
            let cell = &buf[(x, y)];
            if cell.symbol() == eye_sym
                && cell.fg == T::GREEN
                && cell.modifier.contains(Modifier::BOLD)
            {
                found_green_unseen_eye = true;
            }
        }
    }
    assert!(
        found_green_unseen_eye,
        "expected bold green unseen eye icon in detail pane:\n{text}"
    );

    // 2. Activity float renders 1h (error) and 3m (done) elapsed + unseen eye icons.
    let mut act = HubController::new(HUB_VIEW_ACTIVITY);
    act.apply_snapshot(SnapshotMessage {
        snapshot,
        shown: true,
        view: Some(HUB_VIEW_ACTIVITY.into()),
    });
    let act_area = Rect::new(0, 0, 66, 26);
    let mut act_buf = Buffer::empty(act_area);
    let _ = render_frame_at(&mut act_buf, act_area, &act, now_ms, Instant::now());
    let act_text = buf_text(&act_buf, act_area);
    assert!(
        act_text.contains("1h"),
        "expected 1h in activity:\n{act_text}"
    );
    assert!(
        act_text.contains("3m"),
        "expected 3m in activity:\n{act_text}"
    );
    assert!(
        act_text.contains(T::VG_EYE),
        "expected unseen eye icon in activity:\n{act_text}"
    );

    // Narrow viewport degrades gracefully without panicking.
    let narrow = Rect::new(0, 0, 38, 16);
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render_frame_at(&mut narrow_buf, narrow, &ctrl, now_ms, Instant::now());
}

#[test]
fn idle_entry_suppresses_elapsed_and_unseen_dot() {
    let now_ms = 1_700_000_000_000u64;
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "dev".to_owned(),
        vec![StatusEntry {
            key: "pane:t9".into(),
            section: "pane".into(),
            state: "idle".into(),
            app: "bash".into(),
            title: "bash".into(),
            session: "dev".into(),
            window_id: Some(9),
            hc_id: "t9".into(),
            status_since_ms: now_ms - 45_000,
            unseen: true,
            ..Default::default()
        }],
    );
    let mut session_tabs = HashMap::new();
    session_tabs.insert(
        "dev".to_owned(),
        vec![TabInfo {
            panes: vec!["t9".into()],
            active_hc_id: "t9".into(),
            splits: None,
        }],
    );
    let snapshot = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                title: "dev".into(),
                session: "dev".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t9:".into(),
                section: "osc".into(),
                state: "idle".into(),
                app: "bash".into(),
                title: "bash".into(),
                session: "dev".into(),
                window_id: Some(9),
                hc_id: "t9".into(),
                status_since_ms: now_ms - 45_000,
                unseen: true,
                ..Default::default()
            },
        ],
        session_panes,
        session_tabs,
        machines: Vec::new(),
        error: String::new(),
        current_session: "dev".into(),
        ..Default::default()
    };
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });

    let area = Rect::new(0, 0, 100, 20);
    let mut buf = Buffer::empty(area);
    let _ = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let text = buf_text(&buf, area);
    assert!(
        !text.contains("45s"),
        "idle entry must not show elapsed:\n{text}"
    );
    let idle_line = text
        .lines()
        .find(|l| l.contains("idle"))
        .expect("detail pane renders idle status chip");
    assert!(
        !idle_line.contains(T::VG_EYE) && !idle_line.contains('●'),
        "idle status line must not show unseen indicator:\n{idle_line}"
    );
}

#[test]
fn live_inspector_colors_status_tiles_and_follows_focus() {
    let now_ms = 1_700_000_000_000u64;
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "dev".to_owned(),
        vec![
            StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                state: "live".into(),
                title: "nvim".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app".into(),
                window_id: Some(1),
                hc_id: "t1".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t2".into(),
                section: "pane".into(),
                state: "blocked".into(),
                app: "claude".into(),
                title: "claude".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app".into(),
                window_id: Some(2),
                hc_id: "t2".into(),
                status_since_ms: now_ms - 180_000,
                unseen: true,
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t3".into(),
                section: "pane".into(),
                state: "error".into(),
                app: "cargo".into(),
                title: "oscrun cargo".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app/crates".into(),
                window_id: Some(3),
                hc_id: "t3".into(),
                status_since_ms: now_ms - 18_000,
                unseen: true,
                ..Default::default()
            },
        ],
    );
    let mut session_tabs = HashMap::new();
    session_tabs.insert(
        "dev".to_owned(),
        vec![TabInfo {
            panes: vec!["t1".into(), "t2".into(), "t3".into()],
            active_hc_id: "t1".into(),
            splits: None,
        }],
    );
    let snapshot = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "sess:dev".into(),
                section: "session".into(),
                state: "open".into(),
                title: "dev".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app".into(),
                status_counts: vec![("blocked".into(), 1), ("error".into(), 1)],
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t2:".into(),
                section: "osc".into(),
                state: "blocked".into(),
                kind: Some("permission".into()),
                app: "claude".into(),
                title: "claude".into(),
                msg: "Allow cargo test?".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app".into(),
                window_id: Some(2),
                hc_id: "t2".into(),
                status_since_ms: now_ms - 180_000,
                unseen: true,
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t3:".into(),
                section: "osc".into(),
                state: "error".into(),
                app: "cargo".into(),
                title: "oscrun cargo".into(),
                msg: "build failed exit 101".into(),
                session: "dev".into(),
                cwd: "/home/user/code/app/crates".into(),
                window_id: Some(3),
                hc_id: "t3".into(),
                status_since_ms: now_ms - 18_000,
                unseen: true,
                ..Default::default()
            },
        ],
        session_panes,
        session_tabs,
        machines: Vec::new(),
        error: String::new(),
        current_session: "dev".into(),
        ..Default::default()
    };
    let snap = SnapshotMessage {
        snapshot,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    };
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(snap);

    let area = Rect::new(0, 0, 136, 24);
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    assert_eq!(layout.inspected_window_id, Some(2));
    ctrl.commit_render(layout);

    // 3-column Sessions | Panes | Peek proportions (single-host hides top host bar -> body_y0 = 1).
    assert!(ctrl.hit_map.host_pills.is_empty());
    assert_eq!(ctrl.hit_map.left.y, 1);
    let left_w = ctrl.hit_map.left.width;
    let panes_w = ctrl.hit_map.panes.width;
    assert!(
        (24..=28).contains(&left_w) && (40..=54).contains(&panes_w),
        "expected spacious 3-column Sessions | Panes | Peek at 136w, got left={left_w} panes={panes_w}"
    );

    // Feed live ANSI terminal preview for blocked pane `t2` (window_id = 2).
    assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
        window_id: 2,
        lines: vec![
            "\x1b[1;33mDo you want to proceed?\x1b[0m".into(),
            "\x1b[38:2:148:226:213m❯ 1. Yes\x1b[0m".into(),
        ],
    }));
    let mut buf_live = Buffer::empty(area);
    let layout = render_frame_at(&mut buf_live, area, &ctrl, now_ms, Instant::now());
    let right_area = Rect::new(
        layout.hit_map.panes.x,
        layout.hit_map.left.y,
        area.width.saturating_sub(layout.hit_map.panes.x + 1),
        layout.hit_map.left.height,
    );
    let right_text = buf_text(&buf_live, right_area);

    let header_line = right_text
        .lines()
        .find(|l| l.contains("t2") && l.contains("app"))
        .unwrap_or("");
    assert!(
        header_line.contains(T::VG_ATTACHED)
            && right_text.contains("BLOCKED")
            && right_text.contains("Allow cargo test?")
            && right_text.contains("Do you want to proceed?")
            && right_text.contains("❯ 1. Yes"),
        "expected OSC + live ANSI Peek in 3-col layout:\n{right_text}"
    );
    assert!(
        right_text.contains(T::VG_CAP_TL)
            && right_text.contains(T::VG_CAP_TOP)
            && right_text.contains(T::VG_CAP_TR)
            && right_text.contains(T::VG_CAP_BL)
            && right_text.contains(T::VG_CAP_BOT)
            && right_text.contains(T::VG_CAP_BR),
        "expected Kitty Glyph Protocol SVG card caps in Peek:\n{right_text}"
    );

    let mut found_cwd_chip_bg = false;
    for y in right_area.top()..right_area.bottom() {
        for x in right_area.left()..right_area.right() {
            if buf_live[(x, y)].bg == T::blend(T::PEACH, 0.22) {
                found_cwd_chip_bg = true;
            }
        }
    }
    assert!(
        found_cwd_chip_bg,
        "expected two-tone peach cwd chip on Peek header:\n{right_text}"
    );

    // 3 independent precision glass boxes with Left active in CYAN and Panes/Peek in BORDER.
    let top_row: String = (0..area.width).map(|x| buf_live[(x, 0)].symbol()).collect();
    let bot_box_row: String = (0..area.width)
        .map(|x| buf_live[(x, layout.hit_map.left.bottom())].symbol())
        .collect();
    assert_eq!(
        top_row.matches(T::VG_FRAME_TL).count(),
        3,
        "expected 3 precision glass boxes:\n{top_row}"
    );
    assert_eq!(
        top_row.matches(T::VG_FRAME_TR).count(),
        3,
        "expected 3 precision glass boxes:\n{top_row}"
    );
    assert_eq!(
        bot_box_row.matches(T::VG_FRAME_BL).count(),
        3,
        "expected 3 precision glass box bottoms:\n{bot_box_row}"
    );
    assert_eq!(
        bot_box_row.matches(T::VG_FRAME_BR).count(),
        3,
        "expected 3 precision glass box bottoms:\n{bot_box_row}"
    );
    assert_eq!(buf_live[(0, 0)].fg, T::CYAN);
    assert_eq!(buf_live[(layout.hit_map.panes.x - 1, 0)].fg, T::BORDER);

    // Selected session row with error+blocked syncs highlight background to highest_status (RED) and pulses.
    let left_mid_y = layout.hit_map.left.y + 1;
    let left_cell = &buf_live[(layout.hit_map.left.x + 2, left_mid_y)];
    assert_eq!(left_cell.bg, T::surface_bg("error", 0, true, true, false));
    assert_eq!(
        buf_live[(layout.hit_map.left.x + 1, layout.hit_map.left.y)].symbol(),
        T::VG_CAP_TL.to_string()
    );

    // Blocked tile (`t2`) has a yellow-tinted glass background and single flush col-0 rail that pulses.
    let t2_tile = layout
        .hit_map
        .tiles
        .iter()
        .find(|t| t.entry.hc_id == "t2")
        .expect("t2 tile");
    let cy = t2_tile.rect.y
        + if t2_tile.rect.height >= 3 {
            (t2_tile.rect.height - 1) / 2
        } else {
            0
        };
    assert_eq!(
        buf_live[(t2_tile.rect.x, t2_tile.rect.y)].symbol(),
        T::VG_CAP_TL.to_string()
    );
    let bar_cell = &buf_live[(t2_tile.rect.x, cy)];
    assert_eq!(bar_cell.symbol(), T::VG_GUTTER_BAR.to_string());
    assert_eq!(bar_cell.fg, T::OV1);
    assert_eq!(bar_cell.bg, T::surface_bg("blocked", 0, true, false, false));
    assert_eq!(buf_live[(t2_tile.rect.x + 1, cy)].symbol(), "2");
    assert_eq!(buf_live[(t2_tile.rect.x + 1, cy)].fg, T::TEXT);

    ctrl.anim_frame = 15;
    let mut buf_pulse = Buffer::empty(area);
    let _ = render_frame_at(&mut buf_pulse, area, &ctrl, now_ms, Instant::now());
    assert_ne!(
        buf_pulse[(layout.hit_map.left.x + 2, left_mid_y)].bg,
        left_cell.bg,
        "error session card bg should pulse"
    );
    assert_ne!(
        buf_pulse[(t2_tile.rect.x, cy)].bg,
        bar_cell.bg,
        "blocked pane tile bg should pulse"
    );
    ctrl.anim_frame = 0;

    // Focusing tile 3 (`t3`, error) switches inspected_window_id to 3 and renders cargo error + preview.
    ctrl.focus_col = FocusCol::Panes;
    ctrl.detail_sel_idx = 2;
    let mut buf2 = Buffer::empty(area);
    let l2 = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
    assert_eq!(l2.inspected_window_id, Some(3));
    ctrl.commit_render(l2);
    assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
        window_id: 3,
        lines: vec!["\x1b[1;31merror[E0308]\x1b[0m: mismatched types".into()],
    }));
    let mut buf2b = Buffer::empty(area);
    let _ = render_frame_at(&mut buf2b, area, &ctrl, now_ms, Instant::now());
    let right_text2 = buf_text(&buf2b, right_area);
    assert!(
        right_text2.contains("t3")
            && right_text2.contains("ERROR")
            && right_text2.contains("build failed exit 101")
            && right_text2.contains("error[E0308]: mismatched types"),
        "expected live Peek to follow focused tile 3:\n{right_text2}"
    );

    // Focusing plain shell tile 1 (`t1`) renders pure ANSI terminal output in Peek.
    ctrl.detail_sel_idx = 0;
    let mut buf3 = Buffer::empty(area);
    let l3 = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
    assert_eq!(l3.inspected_window_id, Some(1));
    ctrl.commit_render(l3);
    assert!(ctrl.apply_preview(crate::protocol::PreviewMessage {
        window_id: 1,
        lines: vec!["\x1b[32m~/app\x1b[0m ❯ git status".into()],
    }));
    let mut buf3b = Buffer::empty(area);
    let _ = render_frame_at(&mut buf3b, area, &ctrl, now_ms, Instant::now());
    let right_text3 = buf_text(&buf3b, right_area);
    let t1_hdr = right_text3
        .lines()
        .find(|l| l.contains("t1") && l.contains("app"))
        .unwrap_or("");
    assert!(
        t1_hdr.contains(T::VG_ATTACHED) && right_text3.contains("git status"),
        "expected plain tile 1 to show attached `t1` header and live ANSI output:\n{right_text3}"
    );

    // Narrower 3-column window (100 cols) still renders live Peek cleanly.
    let narrow = Rect::new(0, 0, 100, 22);
    let mut buf_n = Buffer::empty(narrow);
    let _ = render_frame_at(&mut buf_n, narrow, &ctrl, now_ms, Instant::now());
    let n_text = buf_text(&buf_n, narrow);
    assert!(
        n_text.contains("git status"),
        "narrow 3-col layout missing preview:\n{n_text}"
    );

    // Detached pane (`window_id: None`) renders VG_DETACHED `t1` header and detached peek hint.
    ctrl.snapshot.session_panes.get_mut("dev").unwrap()[0].window_id = None;
    let mut buf4 = Buffer::empty(area);
    let l4 = render_frame_at(&mut buf4, area, &ctrl, now_ms, Instant::now());
    assert_eq!(l4.inspected_window_id, None);
    let right_text4 = buf_text(&buf4, right_area);
    let det_hdr = right_text4
        .lines()
        .find(|l| l.contains("t1") && l.contains("app"))
        .unwrap_or("");
    assert!(
        det_hdr.contains(T::VG_DETACHED)
            && !det_hdr.contains(T::VG_ATTACHED)
            && right_text4.contains("detached · press p to peek"),
        "expected detached tile 1 to show detached `t1` and detached peek hint:\n{right_text4}"
    );
}

#[test]
fn hub_animates_error_and_keeps_working_peek_neutral() {
    use crate::hub::model::has_animated_entries;

    for (st, want) in [
        ("error", true),
        ("blocked", true),
        ("working", true),
        ("done", false),
        ("idle", false),
    ] {
        let mut snap = StatusSnapshot::default();
        snap.entries.push(StatusEntry {
            section: "osc".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            state: st.into(),
            ..Default::default()
        });
        assert_eq!(
            has_animated_entries(&snap),
            want,
            "animation gating for {st}"
        );
    }

    // Focused working pane renders a single CYAN VG_GUTTER_BAR and neutral TILE_BG Peek card
    // with capsule progress bar, curved sub-agent tree connectors, and radial progress donuts.
    let mut ctrl = HubController::new("sessions");
    assert_eq!(ctrl.anim_frame, 0);
    ctrl.advance_anim();
    assert_eq!(
        ctrl.anim_frame, 1,
        "30 FPS Hub advances 1 frame per 33ms tick"
    );
    ctrl.anim_frame = 1259;
    ctrl.advance_anim();
    assert_eq!(ctrl.anim_frame, 0, "anim_frame wraps cleanly at LCM 1260");

    let now_ms = 5_000_000u64;
    let mut snap = StatusSnapshot::default();
    snap.entries.push(StatusEntry {
        section: "session".into(),
        session: "dev".into(),
        state: "open".into(),
        cwd: "/tmp/app".into(),
        ..Default::default()
    });
    snap.entries.push(StatusEntry {
        key: "osc:t1".into(),
        section: "osc".into(),
        session: "dev".into(),
        hc_id: "t1".into(),
        app: "claude".into(),
        title: "claude".into(),
        state: "working".into(),
        msg: "Compiling".into(),
        kind: Some("bash".into()),
        progress: Some(75),
        window_id: Some(1),
        status_since_ms: now_ms - 10_000,
        ..Default::default()
    });
    snap.entries.push(StatusEntry {
        key: "osc:t1:sub/1".into(),
        section: "osc".into(),
        session: "dev".into(),
        hc_id: "t1".into(),
        record_id: "sub/1".into(),
        app: "claude".into(),
        title: "tests".into(),
        state: "working".into(),
        progress: Some(50),
        window_id: Some(1),
        status_since_ms: now_ms - 5_000,
        ..Default::default()
    });
    snap.entries.push(StatusEntry {
        key: "osc:t1:sub/2".into(),
        section: "osc".into(),
        session: "dev".into(),
        hc_id: "t1".into(),
        record_id: "sub/2".into(),
        app: "claude".into(),
        title: "lint".into(),
        state: "done".into(),
        window_id: Some(1),
        status_since_ms: now_ms - 2_000,
        ..Default::default()
    });
    snap.session_panes.insert(
        "dev".into(),
        vec![StatusEntry {
            section: "pane".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            app: "claude".into(),
            title: "claude".into(),
            state: "working".into(),
            progress: Some(75),
            window_id: Some(1),
            ..Default::default()
        }],
    );
    snap.session_tabs.insert(
        "dev".into(),
        vec![TabInfo {
            active_hc_id: "t1".into(),
            panes: vec!["t1".into()],
            ..Default::default()
        }],
    );
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    ctrl.focus_col = FocusCol::Panes;
    ctrl.anim_frame = 2;

    let area = Rect::new(0, 0, 120, 22);
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let tile = &layout.hit_map.tiles[0];
    let cy = tile.rect.y
        + if tile.rect.height >= 3 {
            (tile.rect.height - 1) / 2
        } else {
            0
        };
    let expected_rail = if tile.rect.height >= 3 {
        T::rail_char(
            (cy - tile.rect.y).saturating_sub(1) as usize,
            (tile.rect.height - 2) as usize,
        )
    } else {
        T::rail_char((cy - tile.rect.y) as usize, tile.rect.height as usize)
    };
    assert_eq!(buf[(tile.rect.x, cy)].symbol(), expected_rail.to_string());
    assert_eq!(buf[(tile.rect.x, cy)].fg, T::CYAN);
    assert_eq!(buf[(tile.rect.x + 1, cy)].symbol(), "1");
    assert_eq!(buf[(tile.rect.x + 1, cy)].fg, T::CYAN);

    let tile_row: String = (tile.rect.x..tile.rect.right())
        .map(|x| buf[(x, cy)].symbol())
        .collect();
    assert!(
        tile_row.contains(T::donut_char(75)) && tile_row.contains("75%"),
        "pane tile should display 75% radial donut and percentage: {tile_row:?}"
    );
    assert!(
        !tile_row.contains(T::spinner_char(2)),
        "pane tile should not duplicate running wave alongside 75% donut: {tile_row:?}"
    );

    let right_area = Rect::new(
        layout.hit_map.panes.right(),
        layout.hit_map.left.y,
        area.width - layout.hit_map.panes.right(),
        layout.hit_map.left.height,
    );
    let peek_txt = buf_text(&buf, right_area);
    assert!(
        peek_txt.contains(T::VG_PROG_L_FULL) && !peek_txt.contains('━'),
        "Peek should render capsule progress bar instead of '━':\n{peek_txt}"
    );
    assert!(
        peek_txt.contains(T::VG_TREE_TEE) && peek_txt.contains(T::VG_TREE_END),
        "Peek sub-agents should use curved VG_TREE_TEE and VG_TREE_END:\n{peek_txt}"
    );
    let sub_line = peek_txt
        .lines()
        .find(|l| l.contains("tests"))
        .expect("Peek sub-agent line for tests");
    assert!(
        sub_line.contains(T::donut_char(50)) && sub_line.contains("50%"),
        "Peek working sub-agent should render 50% radial donut and label: {sub_line:?}"
    );
    assert!(
        !sub_line.contains(T::spinner_char(2)),
        "Peek working sub-agent should not duplicate running wave alongside 50% donut: {sub_line:?}"
    );
    assert!(
        peek_txt.contains(T::VG_RAIL_TOP)
            && peek_txt.contains(T::VG_RAIL_MID)
            && peek_txt.contains(T::VG_RAIL_BOT)
            && !peek_txt.contains(T::VG_GUTTER_BAR),
        "Multi-row Peek rail should use seamless VG_RAIL_TOP/MID/BOT instead of notched VG_GUTTER_BAR:\n{peek_txt}"
    );

    // Locate "WORKING" in Peek and verify both card bg and status label bg are neutral TILE_BG.
    let working_pos = (0..area.height)
        .find_map(|y| {
            (layout.hit_map.panes.right()..area.width.saturating_sub(6)).find_map(|x| {
                let word: String = (0..7).map(|i| buf[(x + i, y)].symbol()).collect();
                (word == "WORKING").then_some((x, y))
            })
        })
        .expect("WORKING label in Peek");
    assert_eq!(buf[working_pos].bg, T::TILE_BG);
}

#[test]
fn inspector_header_renders_program_chip_for_osc_and_plain_panes() {
    let now_ms = 5_000_000u64;
    let mut snap = StatusSnapshot::default();
    snap.entries.push(StatusEntry {
        section: "session".into(),
        session: "dev".into(),
        state: "open".into(),
        cwd: "/srv/repo".into(),
        ..Default::default()
    });
    snap.entries.push(StatusEntry {
        key: "osc:t2".into(),
        section: "osc".into(),
        session: "dev".into(),
        hc_id: "t2".into(),
        app: "claude".into(),
        title: "Fix push".into(),
        state: "working".into(),
        msg: "Running checks".into(),
        cwd: "/srv/repo".into(),
        window_id: Some(2),
        status_since_ms: now_ms - 5_000,
        ..Default::default()
    });
    snap.session_panes.insert(
        "dev".into(),
        vec![
            StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                session: "dev".into(),
                hc_id: "t1".into(),
                title: "btop".into(),
                cwd: "/srv/repo".into(),
                window_id: Some(1),
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t2".into(),
                section: "pane".into(),
                session: "dev".into(),
                hc_id: "t2".into(),
                app: "claude".into(),
                title: "Fix push".into(),
                state: "working".into(),
                cwd: "/srv/repo".into(),
                window_id: Some(2),
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t3".into(),
                section: "pane".into(),
                session: "dev".into(),
                hc_id: "t3".into(),
                title: "~/go".into(),
                cwd: "/srv/go".into(),
                window_id: Some(3),
                ..Default::default()
            },
        ],
    );
    snap.session_tabs.insert(
        "dev".into(),
        vec![TabInfo {
            active_hc_id: "t1".into(),
            panes: vec!["t1".into(), "t2".into(), "t3".into()],
            ..Default::default()
        }],
    );

    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    ctrl.focus_col = FocusCol::Panes;

    // 1. Plain non-OSC `btop` pane shows [attach t1] [btop icon + btop] ... [folder /srv/repo].
    ctrl.detail_sel_idx = 0;
    let area = Rect::new(0, 0, 140, 22);
    let mut buf1 = Buffer::empty(area);
    let l1 = render_frame_at(&mut buf1, area, &ctrl, now_ms, Instant::now());
    let right1 = Rect::new(
        l1.hit_map.panes.right(),
        l1.hit_map.left.y,
        area.width - l1.hit_map.panes.right(),
        l1.hit_map.left.height,
    );
    let txt1 = buf_text(&buf1, right1);
    let hdr1 = txt1.lines().find(|l| l.contains("t1")).unwrap_or("");
    assert!(
        hdr1.contains(T::VG_ATTACHED)
            && hdr1.contains(T::program_icon("btop").0.trim())
            && hdr1.contains("btop")
            && hdr1.contains("repo"),
        "expected btop program chip in plain pane Inspector header:\n{txt1}"
    );

    // 2. OSC 7501 `claude` pane shows [attach t2] [claude icon + claude] ... [folder /srv/repo].
    ctrl.detail_sel_idx = 1;
    let mut buf2 = Buffer::empty(area);
    let l2 = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
    let right2 = Rect::new(
        l2.hit_map.panes.right(),
        l2.hit_map.left.y,
        area.width - l2.hit_map.panes.right(),
        l2.hit_map.left.height,
    );
    let txt2 = buf_text(&buf2, right2);
    let hdr2 = txt2.lines().find(|l| l.contains("t2")).unwrap_or("");
    assert!(
        hdr2.contains(T::VG_ATTACHED)
            && hdr2.contains(T::program_icon("claude").0.trim())
            && hdr2.contains("claude"),
        "expected claude program chip in OSC pane Inspector header:\n{txt2}"
    );

    // 3. Directory-path title (`~/go`) does not emit a duplicate or false-matched Go chip.
    ctrl.detail_sel_idx = 2;
    let mut buf3 = Buffer::empty(area);
    let l3 = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
    let right3 = Rect::new(
        l3.hit_map.panes.right(),
        l3.hit_map.left.y,
        area.width - l3.hit_map.panes.right(),
        l3.hit_map.left.height,
    );
    let txt3 = buf_text(&buf3, right3);
    let hdr3 = txt3.lines().find(|l| l.contains("t3")).unwrap_or("");
    assert!(
        !hdr3.contains(T::program_icon("go").0.trim()),
        "directory title ~/go must not false-match Go chip:\n{txt3}"
    );

    // 4. Narrow width degrades gracefully without panicking and keeps hc_id visible.
    let hdr_narrow: String = build_inspector_header(
        18,
        "t1",
        true,
        false,
        Some((T::program_icon("btop"), "btop")),
        "/srv/repo",
        true,
    )
    .into_iter()
    .map(|s| s.content.into_owned())
    .collect();
    assert!(
        hdr_narrow.contains("t1"),
        "narrow header lost hc_id: {hdr_narrow:?}"
    );
}

#[test]
fn toast_clips_inside_peek_box_without_bleed_and_osc_without_app_uses_pane_cmd() {
    let now_ms = 5_000_000u64;
    let mut snap = StatusSnapshot::default();
    snap.entries.push(StatusEntry {
        section: "session".into(),
        session: "dev".into(),
        state: "open".into(),
        cwd: "/srv/very/long/project/path".into(),
        ..Default::default()
    });
    snap.entries.push(StatusEntry {
        key: "osc:t1".into(),
        section: "osc".into(),
        session: "dev".into(),
        hc_id: "t1".into(),
        app: String::new(),
        title: "Running tests".into(),
        state: "working".into(),
        cwd: "/srv/very/long/project/path".into(),
        window_id: Some(1),
        status_since_ms: now_ms - 5_000,
        ..Default::default()
    });
    snap.session_panes.insert(
        "dev".into(),
        vec![StatusEntry {
            key: "pane:t1".into(),
            section: "pane".into(),
            session: "dev".into(),
            hc_id: "t1".into(),
            app: "cargo test".into(),
            title: "Running tests".into(),
            state: "working".into(),
            cwd: "/srv/very/long/project/path".into(),
            window_id: Some(1),
            ..Default::default()
        }],
    );
    snap.session_tabs.insert(
        "dev".into(),
        vec![TabInfo {
            active_hc_id: "t1".into(),
            panes: vec!["t1".into()],
            ..Default::default()
        }],
    );

    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });

    // 1. Without toast, OSC pane omitting `app` resolves program chip from `pane.app` (`cargo test`)
    //    and displays the CWD folder chip on the right.
    let area = Rect::new(0, 0, 120, 22);
    let mut buf_plain = Buffer::empty(area);
    let l_plain = render_frame_at(&mut buf_plain, area, &ctrl, now_ms, Instant::now());
    let peek_x0 = l_plain.hit_map.panes.right() + 3; // panes right border + 1-col gap + peek left border
    let hdr_plain = buf_text(
        &buf_plain,
        Rect::new(peek_x0, l_plain.hit_map.left.y, area.width - 1 - peek_x0, 1),
    );
    assert!(
        hdr_plain.contains(T::program_icon("cargo").0.trim())
            && hdr_plain.contains("cargo test")
            && hdr_plain.contains("path"),
        "expected cargo test chip and CWD chip in Inspector header: {hdr_plain:?}"
    );

    // 2. With a long slide-in toast, toast stays strictly inside peek_inner, clears underlying bg
    //    so pill endcaps sit on Color::Reset (no PEACH bleed), and Inspector suppresses CWD chip.
    ctrl.set_toast(
        "created a very long session notification message that would otherwise cross panes",
        false,
    );
    let settled_now = Instant::now() + Duration::from_secs(1);
    let mut buf_toast = Buffer::empty(area);
    let l_toast = render_frame_at(&mut buf_toast, area, &ctrl, now_ms, settled_now);
    let tr = l_toast.hit_map.toast_rect.expect("toast_rect");
    assert!(
        tr.x >= peek_x0 && tr.right() < area.width,
        "toast leaked outside peek_inner ({peek_x0}..{}): {tr:?}",
        area.width - 1
    );
    assert_eq!(buf_toast[(tr.x, tr.y)].bg, Color::Reset);
    assert_eq!(buf_toast[(tr.right() - 1, tr.y)].bg, Color::Reset);
    assert_eq!(
        buf_toast[(peek_x0 - 1, tr.y)].symbol(),
        T::VG_FRAME_V.to_string(),
        "peek left border must stay intact"
    );
    let hdr_toast = buf_text(
        &buf_toast,
        Rect::new(peek_x0, tr.y, area.width - 1 - peek_x0, 1),
    );
    assert!(
        !hdr_toast.contains(T::ICON_FOLDER.trim()),
        "CWD folder chip should yield while toast is visible: {hdr_toast:?}"
    );
}

#[test]
fn item_bound_digits_and_scroll_indicators_across_sessions_and_panes() {
    let now_ms = 2_000_000_000u64;
    let mut entries = Vec::new();
    for i in 1..=12 {
        entries.push(StatusEntry {
            key: format!("session:s{i:02}"),
            section: "session".into(),
            state: "open".into(),
            title: format!("s{i:02}"),
            session: format!("s{i:02}"),
            ..Default::default()
        });
    }
    let mut session_panes = HashMap::new();
    let mut session_tabs = HashMap::new();
    let mut s1_panes = Vec::new();
    let mut s1_tabs = Vec::new();
    for i in 1..=10 {
        let id = format!("t{i:02}");
        s1_panes.push(StatusEntry {
            key: format!("pane:{id}"),
            section: "pane".into(),
            state: "live".into(),
            title: format!("pane-{i:02}"),
            session: "s01".into(),
            window_id: Some(i as i64),
            hc_id: id.clone(),
            ..Default::default()
        });
        s1_tabs.push(TabInfo {
            panes: vec![id.clone()],
            active_hc_id: id,
            splits: None,
        });
    }
    session_panes.insert("s01".into(), s1_panes);
    session_tabs.insert("s01".into(), s1_tabs);

    let snapshot = StatusSnapshot {
        entries,
        session_panes,
        session_tabs,
        machines: Vec::new(),
        error: String::new(),
        current_session: "s01".into(),
        ..Default::default()
    };

    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });

    let area = Rect::new(0, 0, 128, 24);
    let render = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
        ctrl.commit_render(l);
        buf
    };

    // 1. Full-height Sessions gets 21 inner rows -> 7 visible 3-row cards (`sessions_max_scroll = 5`),
    //    and overflowing Sessions + Panes show ↓ scroll indicators on their top borders.
    let buf0 = render(&mut ctrl);
    assert_eq!(ctrl.hit_map.sessions_max_scroll, 5);
    let top_row: String = (0..area.width).map(|x| buf0[(x, 0)].symbol()).collect();
    assert!(
        top_row.contains('↓'),
        "expected ↓ indicator on top boxes: {top_row:?}"
    );

    // Pressing '9' jumps straight to hidden item #9 (`s09`) and scrolls it into view!
    assert!(ctrl.handle_char('9'));
    assert_eq!(ctrl.selected_key, "session:s09");
    let buf_9 = render(&mut ctrl);
    let left_txt = buf_text(&buf_9, ctrl.hit_map.left);
    assert!(left_txt.contains("s09") && !left_txt.contains("s01"));

    // 2. Scroll Sessions to item 12 -> shown items are s06..=s12; s06 keeps item digit '6',
    //    s09 keeps '9', items 10..=12 show blank gutter, and pressing '1' jumps back to s01!
    for _ in 0..3 {
        assert!(ctrl.handle_char('j'));
    }
    assert_eq!(ctrl.selected_key, "session:s12");
    let buf_s = render(&mut ctrl);
    assert_eq!(ctrl.sessions_scroll, 5);
    let card_x0 = ctrl.hit_map.left.x + 1;
    let first_mid_y = ctrl.hit_map.left.y + 1;
    let fourth_mid_y = first_mid_y + 9;
    let fifth_mid_y = first_mid_y + 12;
    assert_eq!(buf_s[(card_x0 + 1, first_mid_y)].symbol(), "6");
    assert_eq!(buf_s[(card_x0 + 1, fourth_mid_y)].symbol(), "9");
    assert_eq!(buf_s[(card_x0 + 1, fifth_mid_y)].symbol(), " ");
    assert!(ctrl.handle_char('1'));
    assert_eq!(ctrl.selected_key, "session:s01");

    // 3. Select s01 and scroll Panes via mouse wheel (even while Left is focused!);
    //    item-bound digits stay fixed to tiles 1..=9 (idx 0..9), tile 10 has None, and '9' jumps to idx 8.
    render(&mut ctrl);
    let panes_cx = ctrl.hit_map.panes.x + 2;
    let panes_cy = ctrl.hit_map.left.y + 2;
    assert!(ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));
    assert!(ctrl.panes_scroll > 0);
    render(&mut ctrl);
    let vis_tiles: Vec<(usize, Option<usize>)> = ctrl
        .hit_map
        .tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.rect.height > 0)
        .map(|(i, t)| (i, t.digit))
        .collect();
    assert!(vis_tiles.len() >= 4);
    assert_eq!(
        vis_tiles[0],
        (1, Some(2)),
        "scrolled first visible tile keeps item digit 2"
    );
    assert_eq!(vis_tiles[1], (2, Some(3)));
    assert_eq!(ctrl.hit_map.tiles[8].digit, Some(9));
    assert_eq!(ctrl.hit_map.tiles[9].digit, None);
    // Entering Panes lands on the first visible tile (idx 1), and pressing '9' jumps to hidden tile #9 (idx 8)!
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert!(ctrl.handle_char('9'));
    assert_eq!(ctrl.detail_sel_idx, 8);
}

#[test]
fn hub_mouse_wheel_never_moves_focus_and_peek_column_focuses_and_scrolls() {
    use crate::protocol::{HubAction, PreviewMessage};

    let now_ms = 2_000_000_000u64;
    // Part A: Non-full Hub (2 sessions, 2 tiles in 1 tab, 3 preview lines).
    // Mouse wheel anywhere must be a pure no-op and NEVER move focus or selection.
    let mut small_panes = HashMap::new();
    small_panes.insert(
        "dev".into(),
        vec![
            StatusEntry {
                key: "pane:t1".into(),
                section: "pane".into(),
                state: "live".into(),
                title: "shell".into(),
                session: "dev".into(),
                window_id: Some(11),
                hc_id: "t1".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "pane:t2".into(),
                section: "pane".into(),
                state: "live".into(),
                title: "logs".into(),
                session: "dev".into(),
                window_id: Some(12),
                hc_id: "t2".into(),
                ..Default::default()
            },
        ],
    );
    let mut small_tabs = HashMap::new();
    small_tabs.insert(
        "dev".into(),
        vec![TabInfo {
            panes: vec!["t1".into(), "t2".into()],
            active_hc_id: "t1".into(),
            splits: None,
        }],
    );
    let small_snap = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                session: "dev".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "session:ops".into(),
                section: "session".into(),
                state: "detached".into(),
                session: "ops".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t1:".into(),
                section: "osc".into(),
                state: "working".into(),
                app: "claude".into(),
                title: "claude".into(),
                session: "dev".into(),
                window_id: Some(11),
                hc_id: "t1".into(),
                ..Default::default()
            },
        ],
        session_panes: small_panes,
        session_tabs: small_tabs,
        machines: Vec::new(),
        error: String::new(),
        current_session: "dev".into(),
        ..Default::default()
    };

    let area = Rect::new(0, 0, 128, 22);
    let render = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
        ctrl.commit_render(l);
        buf
    };

    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: small_snap,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    render(&mut ctrl);

    let left_cx = ctrl.hit_map.left.x + 2;
    let sess_cy = ctrl.hit_map.left.y + 1;
    let panes_cx = ctrl.hit_map.panes.x + 2;
    let panes_cy = ctrl.hit_map.left.y + 1;
    let peek_cx = ctrl.hit_map.peek.x + 2;
    let peek_cy = ctrl.hit_map.left.y + 2;

    // Wheel over focused Sessions (not full) must NOT move selection to `ops`!
    assert!(!ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
    assert_eq!(ctrl.selected_key, "session:dev");
    assert!(!ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));

    // Focus Panes (tile 0 -> `t1`), wheel over focused Panes (not full) must NOT change tile!
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 0);
    assert!(!ctrl.handle_mouse_wheel(panes_cx, panes_cy, false));
    assert_eq!(ctrl.detail_sel_idx, 0);

    // Step right across tiles (`t1` -> `t2`), then press `l` again to focus the 3rd Peek column!
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Peek);
    let buf_peek_focus = render(&mut ctrl);
    // Selected tile `t2` (wid 12) stays inspected when moving from Panes -> Peek, and Peek frame glows CYAN!
    assert_eq!(ctrl.hit_map.inspected_entry.as_ref().unwrap().hc_id, "t2");
    let peek_frame_x = ctrl.hit_map.peek.x - 1;
    assert_eq!(buf_peek_focus[(peek_frame_x, 0)].fg, T::CYAN);
    assert_eq!(buf_peek_focus[(ctrl.hit_map.panes.x - 1, 0)].fg, T::BORDER);
    assert_eq!(buf_peek_focus[(0, 0)].fg, T::BORDER);

    // Short 3-line preview fits completely -> wheel and j/k are no-ops.
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 12,
        lines: vec!["only-1".into(), "only-2".into(), "only-3".into()],
    }));
    render(&mut ctrl);
    assert_eq!(ctrl.hit_map.peek_max_scroll, 0);
    assert!(!ctrl.handle_mouse_wheel(peek_cx, peek_cy, true));
    assert!(!ctrl.handle_char('k'));

    // Feed a 60-line preview into `t2` -> Peek starts at bottom (`line-59` visible, `↑` indicator shown).
    let lines_60: Vec<String> = (0..60).map(|i| format!("log-line-{i:02}")).collect();
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 12,
        lines: lines_60,
    }));
    let buf_bot = render(&mut ctrl);
    assert!(ctrl.hit_map.peek_max_scroll > 20);
    let peek_rect = Rect::new(
        peek_frame_x,
        0,
        ctrl.hit_map.peek.right() - peek_frame_x + 1,
        area.height - 1,
    );
    let txt_bot = buf_text(&buf_bot, peek_rect);
    assert!(
        txt_bot.contains("log-line-59"),
        "expected latest line at bottom:\n{txt_bot}"
    );
    assert!(!txt_bot.contains("log-line-00"));
    let peek_top_border: String = (peek_frame_x..peek_rect.right())
        .map(|x| buf_bot[(x, 0)].symbol())
        .collect();
    assert!(peek_top_border.contains('↑') && !peek_top_border.contains('↓'));

    // Scroll up in Peek via `k` and mouse wheel -> shows both `↑↓`, reveals older lines,
    // and keeps reading position anchored when new lines stream in at the bottom!
    assert!(ctrl.handle_char('k'));
    assert!(ctrl.handle_mouse_wheel(peek_cx, peek_cy, true));
    assert_eq!(ctrl.peek_scroll, 4);
    let buf_mid = render(&mut ctrl);
    let txt_mid = buf_text(&buf_mid, peek_rect);
    assert!(txt_mid.contains("log-line-55"));
    assert!(!txt_mid.contains("log-line-59"));
    let mid_border: String = (peek_frame_x..peek_rect.right())
        .map(|x| buf_mid[(x, 0)].symbol())
        .collect();
    assert!(
        mid_border.contains("↑↓"),
        "expected ↑↓ mid-scroll: {mid_border:?}"
    );

    // Streaming 5 new lines at bottom preserves the user's scrolled reading anchor (`log-line-55`)!
    let lines_65: Vec<String> = (0..65).map(|i| format!("log-line-{i:02}")).collect();
    assert!(ctrl.apply_preview(PreviewMessage {
        window_id: 12,
        lines: lines_65,
    }));
    assert_eq!(ctrl.peek_scroll, 9);
    let buf_anchored = render(&mut ctrl);
    let txt_anchored = buf_text(&buf_anchored, peek_rect);
    assert!(txt_anchored.contains("log-line-55"));
    assert!(!txt_anchored.contains("log-line-56"));

    // `g` jumps to oldest line (`log-line-00`), `G` jumps back to live bottom (`log-line-64`).
    assert!(ctrl.handle_char('g'));
    let txt_top = buf_text(&render(&mut ctrl), peek_rect);
    assert!(txt_top.contains("log-line-00"));
    assert!(ctrl.handle_char('G'));
    assert_eq!(ctrl.peek_scroll, 0);
    let txt_end = buf_text(&render(&mut ctrl), peek_rect);
    assert!(txt_end.contains("log-line-64"));

    // `p` in FocusCol::Peek peeks the inspected terminal (`t2`), and `h` steps back to `Panes` on `t2`.
    ctrl.take_actions();
    assert!(!ctrl.handle_char('p'));
    assert_eq!(
        ctrl.take_actions().last().unwrap().action,
        HubAction::Peek { hc_id: "t2".into() }
    );
    assert!(ctrl.handle_char('h'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    assert_eq!(ctrl.detail_sel_idx, 1);

    // Left-clicking inside Peek box directly from Left focuses Peek without losing inspection.
    assert!(ctrl.select_row_key("session:dev"));
    render(&mut ctrl);
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert!(ctrl.handle_click(peek_cx, peek_cy, false));
    assert_eq!(ctrl.focus_col, FocusCol::Peek);

    // Part B: When Focused Sessions IS full (10 sessions), mouse wheel scrolls viewport WITHOUT changing selected_key!
    let mut full_entries = Vec::new();
    for i in 1..=10 {
        full_entries.push(StatusEntry {
            key: format!("session:s{i:02}"),
            section: "session".into(),
            state: "open".into(),
            session: format!("s{i:02}"),
            ..Default::default()
        });
    }
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: full_entries,
            current_session: "s01".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    render(&mut ctrl);
    assert_eq!(ctrl.focus_col, FocusCol::Left);
    assert_eq!(ctrl.selected_key, "session:s01");
    assert!(ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
    assert!(ctrl.handle_mouse_wheel(left_cx, sess_cy, false));
    let buf_wheeled = render(&mut ctrl);
    assert_eq!(ctrl.sessions_scroll, 2);
    assert_eq!(
        ctrl.selected_key, "session:s01",
        "mouse wheel on focused Sessions must scroll viewport without changing selected_key"
    );
    let first_card_txt = buf_text(
        &buf_wheeled,
        Rect::new(
            ctrl.hit_map.left.x,
            ctrl.hit_map.left.y,
            ctrl.hit_map.left.width,
            3,
        ),
    );
    assert!(
        first_card_txt.contains('3') && first_card_txt.contains("s03"),
        "expected scrolled top card to show item-bound digit 3 + s03: {first_card_txt:?}"
    );
}

#[test]
fn hidden_sessions_render_ghost_icons_top_border_toggle_and_far_right_dot_button() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 128, 22);
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "open_daemon".to_owned(),
        vec![StatusEntry {
            key: "pane:t1".into(),
            section: "pane".into(),
            state: "blocked".into(),
            app: "claude".into(),
            title: "claude".into(),
            session: "open_daemon".into(),
            hc_id: "t1".into(),
            ..Default::default()
        }],
    );
    let mut session_tabs = HashMap::new();
    session_tabs.insert(
        "open_daemon".to_owned(),
        vec![TabInfo {
            panes: vec!["t1".into()],
            active_hc_id: "t1".into(),
            splits: None,
        }],
    );
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:open_daemon".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "open_daemon".into(),
                    hidden: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:bg_worker".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "bg_worker".into(),
                    hidden: true,
                    status_counts: vec![("working".into(), 1)],
                    ..Default::default()
                },
            ],
            session_panes,
            session_tabs,
            current_session: "open_daemon".into(),
            show_hidden: false,
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });

    let render = |ctrl: &mut HubController| -> Buffer {
        let mut buf = Buffer::empty(area);
        let l = render_frame_at(&mut buf, area, ctrl, now_ms, Instant::now());
        ctrl.commit_render(l);
        buf
    };

    // 1. With show_hidden == false:
    //    - Open hidden session renders GREEN VG_GHOST + bold TEXT.
    //    - Sessions top border renders `[👻 1]` in OV0 with HitMap.hidden_toggle.
    //    - Far-right `. hidden` button is pinned to the right edge of bar_y in Sessions.
    let buf_off = render(&mut ctrl);
    let card_x0 = ctrl.hit_map.left.x + 1;
    let sess1_mid_y = ctrl.hit_map.left.y + 1;
    assert_eq!(
        buf_off[(card_x0 + 3, sess1_mid_y)].symbol(),
        T::VG_GHOST.to_string()
    );
    assert_eq!(buf_off[(card_x0 + 3, sess1_mid_y)].fg, T::GREEN);

    let htoggle = ctrl
        .hit_map
        .hidden_toggle
        .expect("top-border hidden_toggle");
    assert_eq!(htoggle.y, 0);
    assert_eq!(buf_off[(htoggle.x, 0)].symbol(), T::VG_GHOST.to_string());
    assert_eq!(buf_off[(htoggle.x, 0)].fg, T::OV0);

    let dot_btn = ctrl
        .hit_map
        .buttons
        .iter()
        .find(|b| b.target == ".")
        .expect("expected far-right . hidden button in Sessions");
    assert_eq!(
        dot_btn.rect.right(),
        area.width - 1,
        ". hidden button must sit flush with right margin"
    );
    let bar_txt = buf_text(&buf_off, Rect::new(0, area.height - 1, area.width, 1));
    assert!(bar_txt.contains("hidden") && bar_txt.contains("unhide"));

    // 2. Toggle `.` ON -> top border `[👻 1]` turns CYAN bold, and tucked `bg_worker` renders
    //    dimmed (`SURFACE2` Ghost, `SURFACE2` digit & label, static TILE_BG without blue breathe).
    assert!(ctrl.handle_char('.'));
    let buf_on = render(&mut ctrl);
    let htoggle_on = ctrl
        .hit_map
        .hidden_toggle
        .expect("top-border hidden_toggle");
    assert_eq!(buf_on[(htoggle_on.x, 0)].fg, T::CYAN);
    assert!(buf_on[(htoggle_on.x, 0)].modifier.contains(Modifier::BOLD));

    let sess2_mid_y = sess1_mid_y + 3;
    assert_eq!(buf_on[(card_x0 + 1, sess2_mid_y)].symbol(), "2");
    assert_eq!(buf_on[(card_x0 + 1, sess2_mid_y)].fg, T::SURFACE2);
    assert_eq!(
        buf_on[(card_x0 + 3, sess2_mid_y)].symbol(),
        T::VG_GHOST.to_string()
    );
    assert_eq!(buf_on[(card_x0 + 3, sess2_mid_y)].fg, T::SURFACE2);
    assert_eq!(buf_on[(card_x0 + 3, sess2_mid_y)].bg, T::TILE_BG);

    // 3. Switch focus to Panes -> far-right `. hidden` button disappears!
    assert!(ctrl.handle_char('l'));
    assert_eq!(ctrl.focus_col, FocusCol::Panes);
    render(&mut ctrl);
    assert!(
        ctrl.hit_map.buttons.iter().all(|b| b.target != "."),
        ". hidden button must only appear in Left Sessions"
    );
}

#[test]
fn hub_omits_duplicated_global_status_from_host_bar_and_single_host_peek() {
    let now_ms = 2_000_000_000u64;
    let make_snap = |machines: Vec<(String, String)>| StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                session: "dev".into(),
                status_counts: vec![("error".into(), 1)],
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t1:".into(),
                section: "osc".into(),
                state: "error".into(),
                app: "cargo".into(),
                title: "cargo".into(),
                msg: "failed".into(),
                session: "dev".into(),
                hc_id: "t1".into(),
                ..Default::default()
            },
        ],
        machines,
        current_session: "dev".into(),
        ..Default::default()
    };

    // 1. Multi-host Hub: right side of Host Bar has no duplicated global error count pill.
    let mut multi = HubController::new(HUB_VIEW_SESSIONS);
    multi.apply_snapshot(SnapshotMessage {
        snapshot: make_snap(vec![("vps".into(), "connected".into())]),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let area = Rect::new(0, 0, 120, 24);
    let mut buf_m = Buffer::empty(area);
    let _ = render_frame_at(&mut buf_m, area, &multi, now_ms, Instant::now());
    let right_host_bar = buf_text(&buf_m, Rect::new(80, 0, 40, 2));
    assert!(
        !right_host_bar.contains('1') && !right_host_bar.contains(T::ICON_ERR.trim()),
        "multi-host Hub must not duplicate global status on right side of host bar:\n{right_host_bar}"
    );

    // 2. Single-host Hub: Peek top border also omits duplicated global status counts.
    let mut single = HubController::new(HUB_VIEW_SESSIONS);
    single.apply_snapshot(SnapshotMessage {
        snapshot: make_snap(Vec::new()),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let mut buf_s = Buffer::empty(area);
    let layout_s = render_frame_at(&mut buf_s, area, &single, now_ms, Instant::now());
    let peek_border = buf_text(
        &buf_s,
        Rect::new(layout_s.hit_map.peek.x, 0, layout_s.hit_map.peek.width, 1),
    );
    assert!(
        !peek_border.contains('1') && !peek_border.contains(T::ICON_ERR.trim()),
        "single-host Hub Peek border must not duplicate global status:\n{peek_border}"
    );
}

#[test]
fn session_switcher_renders_compact_machine_groups_inline_create_and_minimal_bar() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 66, 22);
    let mut session_panes = HashMap::new();
    session_panes.insert(
        "vps:api".to_owned(),
        vec![StatusEntry {
            key: "pane:vps/t1".into(),
            section: "pane".into(),
            state: "blocked".into(),
            app: "claude".into(),
            title: "Fix OAuth".into(),
            session: "vps:api".into(),
            cwd: "/srv/api".into(),
            hc_id: "vps/t1".into(),
            unseen: true,
            ..Default::default()
        }],
    );
    let mut ctrl = HubController::new(HUB_VIEW_SEARCH);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "session:kitty-herdr".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "kitty-herdr".into(),
                    cwd: "/home/alice/kitty-herdr".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:api".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:api".into(),
                    cwd: "/srv/api".into(),
                    status_counts: vec![("blocked".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:bg-daemon".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "bg-daemon".into(),
                    hidden: true,
                    ..Default::default()
                },
            ],
            session_panes,
            machines: vec![("vps".into(), "connected".into())],
            current_session: "kitty-herdr".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SEARCH.into()),
    });

    // 1. Default compact float: single frame, no Peek inspect target, machine headers, footer, minimal bar.
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    assert_eq!(layout.inspected_window_id, None);
    assert!(layout.cursor_xy.is_some());
    assert!(layout.hit_map.hidden_toggle.is_some());
    assert!(layout.hit_map.search_footer_create.is_some());
    assert!(!layout.hit_map.search_host_pills.is_empty());

    let top_row = buf_text(&buf, Rect::new(0, 0, area.width, 1));
    assert!(
        top_row.contains("sessions") && !top_row.contains("1/2"),
        "sessions top border should omit idx/total counter:\n{top_row}"
    );
    let text = buf_text(&buf, area);
    assert!(
        text.contains("local") && !text.contains("· current"),
        "machine headers must not render '· current':\n{text}"
    );
    assert!(
        text.contains("vps"),
        "missing remote machine header:\n{text}"
    );
    assert!(
        text.contains(&format!("{}current{}", T::VG_BTN_L, T::VG_BTN_R)),
        "current session row must render rounded current pill:\n{text}"
    );
    assert!(
        !text.contains("Fix OAuth"),
        "session rows must stay color + icon only (no inline urgent message text):\n{text}"
    );
    assert!(
        text.contains("new random session"),
        "missing footer random session row:\n{text}"
    );
    let bar = buf_text(&buf, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        bar.contains("alt+n") && bar.contains("alt+h"),
        "bar: {bar:?}"
    );
    assert!(
        !bar.contains("jump") && !bar.contains("esc") && !bar.contains("delete"),
        "compact session bar must omit jump/esc/delete: {bar:?}"
    );

    // 2. Typing a non-existent session name renders inline `+ create "<name>"` + `[tab host]`.
    ctrl.commit_render(layout);
    assert!(ctrl.handle_text("gpu-run", false));
    let mut buf_create = Buffer::empty(area);
    let layout_create = render_frame_at(&mut buf_create, area, &ctrl, now_ms, Instant::now());
    let txt_create = buf_text(&buf_create, area);
    assert!(
        txt_create.contains("create \"gpu-run\""),
        "expected inline create row:\n{txt_create}"
    );
    let bar_create = buf_text(&buf_create, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        bar_create.contains("tab") && bar_create.contains("host"),
        "expected [tab host] on unlocked create row: {bar_create:?}"
    );
    assert_eq!(layout_create.hit_map.search_rows.len(), 1);

    // 3. Typing `vapi` highlights matched grapheme `a` in bold CYAN and offers `ctrl+o peek`.
    ctrl.commit_render(layout_create);
    assert!(ctrl.exit_search()); // clears query
    assert!(ctrl.handle_text("vapi", false));
    let mut buf_match = Buffer::empty(area);
    let layout_match = render_frame_at(&mut buf_match, area, &ctrl, now_ms, Instant::now());
    let row_rect = layout_match.hit_map.search_rows[0].rect;
    assert_eq!(
        row_rect.height, 3,
        "session cards must use Hub's 3-row rounded glass-rim cards"
    );
    assert_eq!(
        buf_match[(row_rect.x + 1, row_rect.y)].symbol(),
        T::VG_CAP_TL.to_string(),
        "top row of session card must render inset VG_CAP_TL glass rim"
    );
    assert_eq!(
        buf_match[(row_rect.x + 1, row_rect.y + 2)].symbol(),
        T::VG_CAP_BL.to_string(),
        "bottom row of session card must render inset VG_CAP_BL shadow cap"
    );
    let mid_y = row_rect.y + 1;
    let has_cyan_bold = (row_rect.x..row_rect.right()).any(|x| {
        let cell = &buf_match[(x, mid_y)];
        cell.fg == T::CYAN && cell.modifier.contains(Modifier::BOLD) && cell.symbol() == "a"
    });
    assert!(
        has_cyan_bold,
        "matched char 'a' must highlight in bold CYAN on middle card row"
    );
    let bar_match = buf_text(&buf_match, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        bar_match.contains("ctrl+o"),
        "expected ctrl+o peek: {bar_match:?}"
    );
}

#[test]
fn activity_float_renders_status_groups_icons_and_empty_state() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 66, 26);
    let mut ctrl = HubController::new(HUB_VIEW_ACTIVITY);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "osc:t1:".into(),
                    section: "osc".into(),
                    state: "error".into(),
                    app: "cargo".into(),
                    title: "cargo test".into(),
                    msg: "2 tests failed".into(),
                    session: "dev".into(),
                    window_id: Some(10),
                    hc_id: "t1".into(),
                    status_since_ms: now_ms - 40_000,
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:vps/t2:".into(),
                    section: "osc".into(),
                    state: "working".into(),
                    app: "claude".into(),
                    title: "claude".into(),
                    msg: "refactoring".into(),
                    progress: Some(75),
                    session: "vps:api".into(),
                    hc_id: "vps/t2".into(),
                    status_since_ms: now_ms - 120_000,
                    ..Default::default()
                },
            ],
            machines: vec![("vps".into(), "connected".into())],
            current_session: "dev".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_ACTIVITY.into()),
    });

    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    assert_eq!(layout.inspected_window_id, None);
    assert!(layout.cursor_xy.is_some());
    assert_eq!(layout.hit_map.activity_rows.len(), 2);
    let act_card = layout.hit_map.activity_rows[0].rect;
    assert_eq!(
        act_card.height, 3,
        "activity items must use Hub's 3-row rounded glass-rim cards"
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y)].symbol(),
        T::VG_CAP_TL.to_string()
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y + 1)].symbol(),
        T::VG_GUTTER_BAR.to_string()
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y + 2)].symbol(),
        T::VG_CAP_BL.to_string()
    );

    let text = buf_text(&buf, area);
    assert!(text.contains("activity"), "missing activity title:\n{text}");
    assert!(
        text.contains("Error") && text.contains(T::ICON_ERR.trim()),
        "missing Error section header with icon:\n{text}"
    );
    assert!(
        text.contains("Working"),
        "missing Working section header:\n{text}"
    );
    assert!(
        text.contains(T::program_icon("cargo").0.trim())
            && text.contains(T::program_icon("claude").0.trim()),
        "activity rows must render full-color program icons:\n{text}"
    );
    assert!(
        !text.contains("current")
            && !text.contains("vps:api")
            && text.contains("api")
            && text.contains("75%"),
        "activity rows must show session name only (no host: prefix or current pill) and progress %:\n{text}"
    );
    let bar = buf_text(&buf, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        bar.contains("ctrl+o") && bar.contains("peek"),
        "bar: {bar:?}"
    );
    assert!(
        !bar.contains("jump")
            && !bar.contains("esc")
            && !bar.contains("alt+n")
            && !bar.contains("alt+h"),
        "activity bar must ONLY show ctrl+o peek: {bar:?}"
    );

    // Empty activity renders centered unboxed `All quiet` (no rounded card caps/TILE_BG) and hides `ctrl+o`.
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot::default(),
        shown: true,
        view: Some(HUB_VIEW_ACTIVITY.into()),
    });
    let mut buf_empty = Buffer::empty(area);
    let layout_empty = render_frame_at(&mut buf_empty, area, &ctrl, now_ms, Instant::now());
    assert!(layout_empty.hit_map.buttons.is_empty());
    let empty_txt = buf_text(&buf_empty, area);
    assert!(
        empty_txt.contains("All quiet") && empty_txt.contains("quiet"),
        "empty activity must show All quiet:\n{empty_txt}"
    );
    let list_body = Rect::new(
        layout_empty.hit_map.activity_box.x,
        layout_empty.hit_map.activity_box.y + 3,
        layout_empty.hit_map.activity_box.width,
        layout_empty.hit_map.activity_box.height.saturating_sub(3),
    );
    let list_txt = buf_text(&buf_empty, list_body);
    assert!(
        !list_txt.contains(T::VG_CAP_TL) && !list_txt.contains(T::VG_CAP_BL),
        "empty activity body must not wrap placeholder in a rounded card:\n{list_txt}"
    );
    for y in list_body.top()..list_body.bottom() {
        for x in list_body.left()..list_body.right() {
            assert_eq!(
                buf_empty[(x, y)].bg,
                Color::Reset,
                "empty activity cell ({x}, {y}) must remain transparent Color::Reset"
            );
        }
    }

    // Filtered empty state shows `No activity matching "…"` without `All quiet`.
    assert!(ctrl.handle_text("zzz", false));
    let mut buf_filtered = Buffer::empty(area);
    render_frame_at(&mut buf_filtered, area, &ctrl, now_ms, Instant::now());
    let filtered_txt = buf_text(&buf_filtered, area);
    assert!(
        filtered_txt.contains("No activity matching \"zzz\"")
            && !filtered_txt.contains("All quiet"),
        "filtered empty activity must not render All quiet:\n{filtered_txt}"
    );
}

#[test]
fn full_hub_session_card_shows_progress_donut_and_create_pill_inherits_row_bg() {
    let mut panes = HashMap::new();
    panes.insert(
        "build".into(),
        vec![StatusEntry {
            key: "pane:t1".into(),
            section: "pane".into(),
            state: "working".into(),
            progress: Some(60),
            app: "cargo".into(),
            session: "build".into(),
            window_id: Some(1),
            hc_id: "t1".into(),
            ..Default::default()
        }],
    );
    let snap = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "sess:build".into(),
                section: "session".into(),
                state: "open".into(),
                session: "build".into(),
                window_id: Some(1),
                status_counts: vec![("working".into(), 1)],
                ..Default::default()
            },
            StatusEntry {
                key: "osc:t1".into(),
                section: "osc".into(),
                state: "working".into(),
                progress: Some(60),
                app: "cargo".into(),
                session: "build".into(),
                window_id: Some(1),
                hc_id: "t1".into(),
                ..Default::default()
            },
        ],
        session_panes: panes,
        machines: vec![
            ("".into(), "connected".into()),
            ("vps".into(), "connected".into()),
        ],
        ..Default::default()
    };

    // 1. Full Hub Sessions card renders the 60% radial progress donut (matching Alt+K parity).
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap.clone(),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let area = Rect::new(0, 0, 120, 24);
    let mut buf = Buffer::empty(area);
    let layout = render_frame(&mut buf, area, &ctrl);
    let left_text = buf_text(&buf, layout.hit_map.left);
    assert!(
        left_text.contains(T::donut_char(60)),
        "Full Hub session card should render 60% donut:\n{left_text}"
    );

    // 2. Inline `+ create` row target-host pill endcaps inherit the row background (never Color::Reset).
    let mut search_ctrl = HubController::new(HUB_VIEW_SEARCH);
    search_ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap,
        shown: true,
        view: Some(HUB_VIEW_SEARCH.into()),
    });
    search_ctrl.handle_text("brandnew", false);
    let s_area = Rect::new(0, 0, 66, 22);
    let mut s_buf = Buffer::empty(s_area);
    let s_layout = render_frame(&mut s_buf, s_area, &search_ctrl);
    let create_row = s_layout
        .hit_map
        .search_rows
        .iter()
        .find(|h| h.target.starts_with("create:"))
        .expect("inline create row rendered")
        .rect;
    let create_mid_y = create_row.y + create_row.height / 2;
    let pill = s_layout
        .hit_map
        .search_host_pills
        .iter()
        .find(|h| h.rect.y == create_mid_y)
        .expect("inline create target-host pill rendered")
        .rect;
    let expected_row_bg = T::blend(T::GREEN, 0.22);
    assert_eq!(s_buf[(pill.x, pill.y)].bg, expected_row_bg);
    assert_eq!(s_buf[(pill.right() - 1, pill.y)].bg, expected_row_bg);
}

#[test]
fn session_switcher_renders_new_session_row_under_empty_connected_machine() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 66, 22);
    let mut ctrl = HubController::new(HUB_VIEW_SEARCH);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![StatusEntry {
                key: "session:box:still-cedar".into(),
                section: "session".into(),
                state: "open".into(),
                session: "box:still-cedar".into(),
                ..Default::default()
            }],
            machines: vec![
                ("box".into(), "connected".into()),
                ("remote".into(), "connected".into()),
            ],
            current_session: "box:still-cedar".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SEARCH.into()),
    });

    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let text = buf_text(&buf, area);
    assert!(
        text.contains("local"),
        "empty local header missing:\n{text}"
    );
    assert!(
        text.contains("box") && text.contains("still-cedar"),
        "active box session missing:\n{text}"
    );
    assert!(
        text.contains("remote") && text.contains("new session"),
        "empty machine new session row missing:\n{text}"
    );
    // Selected `new:` card under empty local renders 3-row Hub rounded caps + inset CYAN gutter bar.
    let local_new = layout
        .hit_map
        .search_rows
        .iter()
        .find(|h| h.target == "new:")
        .expect("expected new: hitbox")
        .rect;
    assert_eq!(local_new.height, 3);
    assert_eq!(
        buf[(local_new.x + 1, local_new.y)].symbol(),
        T::VG_CAP_TL.to_string()
    );
    assert_eq!(
        buf[(local_new.x + 1, local_new.y + 1)].symbol(),
        T::VG_GUTTER_BAR.to_string()
    );
    assert_eq!(buf[(local_new.x + 1, local_new.y + 1)].fg, T::CYAN);
    assert_eq!(
        buf[(local_new.x + 1, local_new.y + 2)].symbol(),
        T::VG_CAP_BL.to_string()
    );
    let bar = buf_text(&buf, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        !bar.contains("ctrl+o") && !bar.contains("tab") && bar.contains("alt+n"),
        "bar on empty-machine new session row: {bar:?}"
    );
}
