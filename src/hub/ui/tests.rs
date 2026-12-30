use super::*;
use crate::protocol::{
    HUB_VIEW_ACTIVITY, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS, SnapshotMessage, StatusSnapshot,
    TabInfo,
};
use crate::vg_atlas as VG;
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

    // 1. Sessions Hub renders primary 3m + sub-agent 12s, Rex blue corner dot on the unseen
    //    claude pane tile, and bold blue Rex glossy unseen dot in Peek.
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snapshot.clone(),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let pane_apc = ctrl.prepare_badged_icons(0.50);
    assert!(
        pane_apc.contains("#74c0ff") && pane_apc.contains("#2578e6"),
        "expected Rex blue badged capsule APC for unseen claude pane"
    );
    assert!(
        ctrl.prepare_badged_icons(0.50).is_empty(),
        "second prepare_badged_icons at same aspect must hit cache"
    );
    assert!(
        !ctrl.prepare_badged_icons(0.42).is_empty(),
        "aspect change must re-register unseen badged capsules"
    );
    let area = Rect::new(0, 0, 140, 26);
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let text = buf_text(&buf, area);
    assert!(text.contains("3m"), "expected 3m elapsed in:\n{text}");
    assert!(
        text.contains("12s"),
        "expected 12s sub-agent elapsed in:\n{text}"
    );

    let badged_claude = crate::icons::badged_rex_capsule_char(T::program_icon("claude").0).to_string();
    let mut found_badged_pane_capsule = false;
    for y in layout.hit_map.panes.y..layout.hit_map.panes.bottom() {
        for x in layout.hit_map.panes.x..layout.hit_map.panes.right() {
            let cell = &buf[(x, y)];
            if cell.symbol() == badged_claude && cell.fg == cell.bg {
                found_badged_pane_capsule = true;
            }
            assert_ne!(
                cell.symbol(),
                T::ICON_UNSEEN.trim(),
                "Hub Panes tile should use corner dot on capsule, not trailing standalone dot"
            );
        }
    }
    assert!(
        found_badged_pane_capsule,
        "expected badged Rex capsule with fg==bg cutout in Hub Panes:\n{text}"
    );

    let dot_sym = T::ICON_UNSEEN.trim();
    let mut found_blue_unseen_dot = false;
    for y in layout.hit_map.peek.y..layout.hit_map.peek.bottom() {
        for x in layout.hit_map.peek.x..layout.hit_map.peek.right() {
            let cell = &buf[(x, y)];
            if cell.symbol() == dot_sym
                && cell.fg == T::BLUE
                && cell.modifier.contains(Modifier::BOLD)
            {
                found_blue_unseen_dot = true;
            }
        }
    }
    assert!(
        found_blue_unseen_dot,
        "expected bold blue Rex unseen dot in Peek inspector:\n{text}"
    );

    // 2. Activity float renders 1h (error) and 3m (done) elapsed + Rex blue corner dot on capsules.
    let mut act = HubController::new(HUB_VIEW_ACTIVITY);
    act.apply_snapshot(SnapshotMessage {
        snapshot,
        shown: true,
        view: Some(HUB_VIEW_ACTIVITY.into()),
    });
    let act_apc = act.prepare_badged_icons(0.50);
    assert!(act_apc.contains("#74c0ff") && act_apc.contains("#2578e6"));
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
    let badged_codex = crate::icons::badged_rex_capsule_char(T::program_icon("codex").0);
    assert!(
        act_text.contains(badged_codex) && act_text.contains(&badged_claude),
        "expected badged Rex capsules on unseen activity rows:\n{act_text}"
    );
    assert!(
        !act_text.contains(T::ICON_UNSEEN.trim()),
        "activity rows should use corner dot on capsule, not trailing standalone dot:\n{act_text}"
    );

    // Narrow viewport degrades gracefully without panicking.
    let narrow = Rect::new(0, 0, 38, 16);
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render_frame_at(&mut narrow_buf, narrow, &ctrl, now_ms, Instant::now());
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

    // 3-column Sessions | Panes | Peek proportions (single-host hides top host bar -> cap row 0, header row 1, body_y0 = 2).
    assert!(ctrl.hit_map.host_pills.is_empty());
    assert_eq!(ctrl.hit_map.left.y, 2);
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
    let peek_hdr_y = T::tonal_panel_header_y(layout.hit_map.peek_panel);
    let right_area = Rect::new(
        layout.hit_map.panes.x,
        peek_hdr_y,
        area.width.saturating_sub(layout.hit_map.panes.x + 1),
        layout.hit_map.left.height + (layout.hit_map.left.y - peek_hdr_y),
    );
    let right_text = buf_text(&buf_live, right_area);

    let header_line: String = (layout.hit_map.peek.left()..layout.hit_map.peek.right())
        .map(|x| buf_live[(x, peek_hdr_y)].symbol())
        .collect();
    assert!(
        header_line.contains(VG::ICON_ATTACHED.trim())
            && header_line.contains("t2")
            && header_line.contains("app")
            && !header_line.contains("peek")
            && right_text.contains("BLOCKED")
            && right_text.contains("Allow cargo test?")
            && right_text.contains("Do you want to proceed?")
            && right_text.contains("❯ 1. Yes"),
        "expected merged tonal Peek header + OSC + live ANSI Peek in 3-col layout:\n{right_text}"
    );
    assert!(
        right_text.contains(VG::VG_CAP_TL)
            && right_text.contains(VG::VG_CAP_TOP)
            && right_text.contains(VG::VG_CAP_TR)
            && right_text.contains(VG::VG_CAP_BL)
            && right_text.contains(VG::VG_CAP_BOT)
            && right_text.contains(VG::VG_CAP_BR),
        "expected Kitty Glyph Protocol SVG card caps in Peek:\n{right_text}"
    );
    assert_eq!(
        buf_live[(layout.hit_map.peek.x + 1, layout.hit_map.peek.y)].symbol(),
        VG::VG_CAP_TL.to_string(),
        "Peek inner card top cap should align flush with Sessions and Panes cards"
    );

    for x in layout.hit_map.peek.left()..layout.hit_map.peek.right() {
        assert_eq!(
            buf_live[(x, peek_hdr_y)].bg,
            T::TILE_BG,
            "Peek tonal header hc and cwd must render cleanly on panel_bg without pill backgrounds:\n{header_line}"
        );
    }
    assert!(
        !header_line.contains("claude"),
        "Peek header must omit redundant app label:\n{header_line}"
    );

    // 3 borderless tonal column panels: focused Left elevates to TERM_BG with delicate cyan top rim,
    // while unfocused Panes and Peek stay in Mantle TILE_BG with zero wireframe box borders.
    let top_row: String = (0..area.width).map(|x| buf_live[(x, 0)].symbol()).collect();
    let bot_box_row: String = (0..area.width)
        .map(|x| buf_live[(x, layout.hit_map.left.bottom())].symbol())
        .collect();
    assert!(
        !top_row.contains(VG::VG_FRAME_TL),
        "Full Hub tonal panels must not draw wireframe box borders:\n{top_row}"
    );
    assert_eq!(
        top_row.matches(VG::VG_PANEL_TL_CYAN).count(),
        1,
        "expected exactly 1 focused tonal panel top cap:\n{top_row}"
    );
    assert_eq!(
        top_row.matches(VG::VG_CAP_TL).count(),
        2,
        "expected 2 unfocused tonal panel top caps:\n{top_row}"
    );
    assert_eq!(
        bot_box_row.matches(VG::VG_CAP_BL).count(),
        3,
        "expected 3 tonal panel bottom caps:\n{bot_box_row}"
    );
    assert_eq!(
        bot_box_row.matches(VG::VG_CAP_BR).count(),
        3,
        "expected 3 tonal panel bottom caps:\n{bot_box_row}"
    );
    assert_eq!(buf_live[(0, 0)].symbol(), VG::VG_PANEL_TL_CYAN.to_string());
    assert_eq!(buf_live[(0, 0)].fg, T::TERM_BG);
    assert_eq!(buf_live[(layout.hit_map.panes.x, 0)].fg, T::TILE_BG);
    assert_eq!(buf_live[(layout.hit_map.peek.x, 0)].fg, T::TILE_BG);
    assert_eq!(buf_live[(0, 1)].bg, T::TERM_BG);
    assert_eq!(buf_live[(layout.hit_map.panes.x, 1)].bg, T::TILE_BG);

    // Selected session row with error+blocked syncs highlight background to highest_status (RED) and pulses.
    let left_mid_y = layout.hit_map.left.y + 1;
    let left_cell = &buf_live[(layout.hit_map.left.x + 2, left_mid_y)];
    assert_eq!(left_cell.bg, T::surface_bg("error", 0, true, true, false));
    assert_eq!(
        buf_live[(layout.hit_map.left.x + 1, layout.hit_map.left.y)].symbol(),
        VG::VG_CAP_TL.to_string()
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
        VG::VG_CAP_TL.to_string()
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
        t1_hdr.contains(VG::ICON_ATTACHED.trim()) && right_text3.contains("git status"),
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

    // Detached pane (`window_id: None`) renders ICON_DETACHED `t1` header and detached peek hint.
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
        det_hdr.contains(VG::ICON_DETACHED.trim())
            && !det_hdr.contains(VG::ICON_ATTACHED.trim())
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
    let donut_75 = T::state_glyph_with_progress("working", Some(75), 2).0;
    let spinner_2 = T::spinner_glyph(2);
    assert!(
        tile_row.contains(donut_75.trim()) && tile_row.contains("75%"),
        "pane tile should display 75% radial donut and percentage: {tile_row:?}"
    );
    assert!(
        !tile_row.contains(spinner_2.trim()),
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
        peek_txt.contains(VG::VG_PROG_L_FULL) && !peek_txt.contains('━'),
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
    let donut_50 = T::state_glyph_with_progress("working", Some(50), 2).0;
    assert!(
        sub_line.contains(donut_50.trim()) && sub_line.contains("50%"),
        "Peek working sub-agent should render 50% radial donut and label: {sub_line:?}"
    );
    assert!(
        !sub_line.contains(spinner_2.trim()),
        "Peek working sub-agent should not duplicate running wave alongside 50% donut: {sub_line:?}"
    );
    assert!(
        peek_txt.contains(VG::VG_RAIL_TOP)
            && peek_txt.contains(VG::VG_RAIL_MID)
            && peek_txt.contains(VG::VG_RAIL_BOT)
            && !peek_txt.contains(T::VG_GUTTER_BAR),
        "Multi-row Peek rail should use seamless VG_RAIL_TOP/MID/BOT instead of notched VG_GUTTER_BAR:\n{peek_txt}"
    );

    // Locate "WORKING" in unfocused Peek and verify its neutral resting card recesses to PANEL_TILE_BG.
    let working_pos = (0..area.height)
        .find_map(|y| {
            (layout.hit_map.panes.right()..area.width.saturating_sub(6)).find_map(|x| {
                let word: String = (0..7).map(|i| buf[(x + i, y)].symbol()).collect();
                (word == "WORKING").then_some((x, y))
            })
        })
        .expect("WORKING label in Peek");
    assert_eq!(buf[working_pos].bg, T::PANEL_TILE_BG);
}

#[test]
fn inspector_header_renders_unboxed_hc_and_cwd_without_app_or_pill_bg() {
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

    // 1. Plain non-OSC `btop` pane merges unboxed attach + t1 (left) and folder + /srv/repo (right)
    // onto Peek's single tonal panel header row, omitting `peek`, `btop`, and pill backgrounds.
    ctrl.detail_sel_idx = 0;
    let area = Rect::new(0, 0, 140, 22);
    let mut buf1 = Buffer::empty(area);
    let l1 = render_frame_at(&mut buf1, area, &ctrl, now_ms, Instant::now());
    let hdr_y1 = T::tonal_panel_header_y(l1.hit_map.peek_panel);
    let hdr1: String = (l1.hit_map.peek.left()..l1.hit_map.peek.right())
        .map(|x| buf1[(x, hdr_y1)].symbol())
        .collect();
    assert!(
        hdr1.contains(VG::ICON_ATTACHED.trim())
            && hdr1.contains("t1")
            && hdr1.contains(T::ICON_FOLDER.trim())
            && hdr1.contains("repo")
            && !hdr1.contains("peek")
            && !hdr1.contains("btop")
            && !hdr1.contains(VG::VG_BTN_L),
        "expected clean merged tonal header hc + cwd without peek/app or pill bg: {hdr1:?}"
    );
    for x in l1.hit_map.peek.left()..l1.hit_map.peek.right() {
        assert_eq!(buf1[(x, hdr_y1)].bg, T::TILE_BG);
    }
    assert_eq!(
        buf1[(l1.hit_map.peek.x + 1, l1.hit_map.peek.top())].symbol(),
        VG::VG_CAP_TL.to_string(),
        "Peek card cap should start flush on peek body row 0"
    );

    // 2. OSC 7501 `claude` pane also renders clean unboxed attach + t2 and folder + /srv/repo;
    // focusing Peek elevates panel_bg to TERM_BG and tints `t2` in CYAN.
    ctrl.detail_sel_idx = 1;
    let mut buf2 = Buffer::empty(area);
    let l2 = render_frame_at(&mut buf2, area, &ctrl, now_ms, Instant::now());
    let hdr_y2 = T::tonal_panel_header_y(l2.hit_map.peek_panel);
    let hdr2: String = (l2.hit_map.peek.left()..l2.hit_map.peek.right())
        .map(|x| buf2[(x, hdr_y2)].symbol())
        .collect();
    assert!(
        hdr2.contains(VG::ICON_ATTACHED.trim())
            && hdr2.contains("t2")
            && hdr2.contains(T::ICON_FOLDER.trim())
            && hdr2.contains("repo")
            && !hdr2.contains("peek")
            && !hdr2.contains("claude")
            && !hdr2.contains(VG::VG_BTN_L),
        "expected clean merged tonal header on OSC pane Peek: {hdr2:?}"
    );

    // 3. All resting Hub Panes toolbar buttons share identical elevated button bg (no default primary highlight).
    assert!(l2.hit_map.buttons.len() >= 3);
    let first_btn_fg = buf2[(l2.hit_map.buttons[0].rect.x, l2.hit_map.buttons[0].rect.y)].fg;
    for b in &l2.hit_map.buttons {
        assert_eq!(
            buf2[(b.rect.x, b.rect.y)].fg,
            first_btn_fg,
            "resting toolbar button {:?} should not have a separate primary highlight",
            b.target
        );
    }

    // 4. Focusing Peek tints `t2` in CYAN on TERM_BG.
    ctrl.focus_col = FocusCol::Peek;
    let mut buf3 = Buffer::empty(area);
    let l3 = render_frame_at(&mut buf3, area, &ctrl, now_ms, Instant::now());
    let hdr_y3 = T::tonal_panel_header_y(l3.hit_map.peek_panel);
    let t2_x = (l3.hit_map.peek.left()..l3.hit_map.peek.right())
        .find(|&x| buf3[(x, hdr_y3)].symbol() == "t")
        .expect("t2 label on focused Peek tonal header");
    assert_eq!(buf3[(t2_x, hdr_y3)].fg, T::CYAN);
    assert_eq!(buf3[(t2_x, hdr_y3)].bg, T::TERM_BG);

    // 5. Empty session with no inspected pane falls back to ICON_TERM + `peek`.
    let mut empty_ctrl = HubController::new(HUB_VIEW_SESSIONS);
    empty_ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot::default(),
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });
    let mut buf_empty = Buffer::empty(area);
    let l_empty = render_frame_at(&mut buf_empty, area, &empty_ctrl, now_ms, Instant::now());
    let hdr_ye = T::tonal_panel_header_y(l_empty.hit_map.peek_panel);
    let hdr_empty: String = (l_empty.hit_map.peek.left()..l_empty.hit_map.peek.right())
        .map(|x| buf_empty[(x, hdr_ye)].symbol())
        .collect();
    assert!(
        hdr_empty.contains(T::ICON_TERM.trim()) && hdr_empty.contains("peek"),
        "empty Hub should fall back to ICON_TERM + peek header: {hdr_empty:?}"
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

    // 1. Full-height Sessions tonal panel gets 20 body rows -> 6 visible 3-row cards (`sessions_max_scroll = 6`),
    //    and overflowing Sessions + Panes show ↓ scroll indicators in their row-1 panel headers.
    let buf0 = render(&mut ctrl);
    assert_eq!(ctrl.hit_map.sessions_max_scroll, 6);
    let hdr_row: String = (0..area.width).map(|x| buf0[(x, 1)].symbol()).collect();
    assert!(
        hdr_row.contains('↓'),
        "expected ↓ indicator in tonal panel header row: {hdr_row:?}"
    );

    // Pressing '9' jumps straight to hidden item #9 (`s09`) and scrolls it into view!
    assert!(ctrl.handle_char('9'));
    assert_eq!(ctrl.selected_key, "session:s09");
    let buf_9 = render(&mut ctrl);
    let left_txt = buf_text(&buf_9, ctrl.hit_map.left);
    assert!(left_txt.contains("s09") && !left_txt.contains("s01"));

    // 2. Scroll Sessions to item 12 -> shown items are s07..=s12; s07 keeps item digit '7',
    //    s09 keeps '9', items 10..=12 show blank gutter, and pressing '1' jumps back to s01!
    for _ in 0..3 {
        assert!(ctrl.handle_char('j'));
    }
    assert_eq!(ctrl.selected_key, "session:s12");
    let buf_s = render(&mut ctrl);
    assert_eq!(ctrl.sessions_scroll, 6);
    let card_x0 = ctrl.hit_map.left.x + 1;
    let first_mid_y = ctrl.hit_map.left.y + 1;
    let third_mid_y = first_mid_y + 6;
    let fourth_mid_y = first_mid_y + 9;
    assert_eq!(buf_s[(card_x0 + 1, first_mid_y)].symbol(), "7");
    assert_eq!(buf_s[(card_x0 + 1, third_mid_y)].symbol(), "9");
    assert_eq!(buf_s[(card_x0 + 1, fourth_mid_y)].symbol(), " ");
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
    // Selected tile `t2` (wid 12) stays inspected when moving from Panes -> Peek, and Peek tonal panel elevates to TERM_BG!
    assert_eq!(ctrl.hit_map.inspected_entry.as_ref().unwrap().hc_id, "t2");
    let peek_x = ctrl.hit_map.peek.x;
    assert_eq!(
        buf_peek_focus[(peek_x, 0)].symbol(),
        VG::VG_PANEL_TL_CYAN.to_string()
    );
    assert_eq!(buf_peek_focus[(peek_x, 0)].fg, T::TERM_BG);
    assert_eq!(buf_peek_focus[(ctrl.hit_map.panes.x, 0)].fg, T::TILE_BG);
    assert_eq!(buf_peek_focus[(0, 0)].fg, T::TILE_BG);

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
    let peek_rect = Rect::new(peek_x, 0, ctrl.hit_map.peek.width, area.height - 1);
    let txt_bot = buf_text(&buf_bot, peek_rect);
    assert!(
        txt_bot.contains("log-line-59"),
        "expected latest line at bottom:\n{txt_bot}"
    );
    assert!(!txt_bot.contains("log-line-00"));
    let peek_hdr_row: String = (peek_x..peek_rect.right())
        .map(|x| buf_bot[(x, 1)].symbol())
        .collect();
    assert!(
        peek_hdr_row.contains("t2") && peek_hdr_row.contains('↑') && !peek_hdr_row.contains('↓'),
        "expected t2 + ↑ on Peek tonal header row: {peek_hdr_row:?}"
    );

    // Scroll up in Peek via `k` and mouse wheel -> shows both `↑↓`, reveals older lines,
    // and keeps reading position anchored when new lines stream in at the bottom!
    assert!(ctrl.handle_char('k'));
    assert!(ctrl.handle_mouse_wheel(peek_cx, peek_cy, true));
    assert_eq!(ctrl.peek_scroll, 4);
    let buf_mid = render(&mut ctrl);
    let txt_mid = buf_text(&buf_mid, peek_rect);
    assert!(txt_mid.contains("log-line-55"));
    assert!(!txt_mid.contains("log-line-59"));
    let mid_hdr: String = (peek_x..peek_rect.right())
        .map(|x| buf_mid[(x, 1)].symbol())
        .collect();
    assert!(
        mid_hdr.contains("t2") && mid_hdr.contains("↑↓"),
        "expected t2 + ↑↓ mid-scroll: {mid_hdr:?}"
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
    assert!(layout.hit_map.search_footer_host_pill.is_some());

    let top_row = buf_text(&buf, Rect::new(0, 0, area.width, 1));
    assert!(
        top_row.contains("sessions")
            && top_row.contains(T::ICON_REX_SESSION_LOCAL.trim())
            && !top_row.contains(T::ICON_SEARCH.trim())
            && !top_row.contains("1/2"),
        "sessions top border should use ICON_REX_SESSION_LOCAL and omit idx/total counter:\n{top_row}"
    );
    let input_row = buf_text(&buf, Rect::new(1, 2, area.width - 2, 1));
    assert!(
        !input_row.contains(T::VG_GUTTER_BAR),
        "compact search input must omit competing cyan focus rail:\n{input_row}"
    );
    let text = buf_text(&buf, area);
    assert!(
        text.contains("local") && !text.contains("· current"),
        "machine headers must not render '· current':\n{text}"
    );
    assert!(
        text.contains("vps") && text.contains(T::VG_FRAME_H),
        "missing remote machine header or hairline divider rule:\n{text}"
    );
    assert!(
        text.contains(&format!("{}current{}", VG::VG_BTN_L, VG::VG_BTN_R)),
        "current session row must render rounded current pill:\n{text}"
    );
    assert!(
        !text.contains("Fix OAuth"),
        "session rows must stay color + icon only (no inline urgent message text):\n{text}"
    );
    assert!(
        text.contains("Create random session"),
        "missing footer random session row:\n{text}"
    );
    let bar = buf_text(&buf, Rect::new(0, area.height - 1, area.width, 1));
    let alt_n = format!("{}⌥{}+{}n{} new", VG::VG_BTN_L, VG::VG_BTN_R, VG::VG_BTN_L, VG::VG_BTN_R);
    let alt_h = format!("{}⌥{}+{}h{} hidden", VG::VG_BTN_L, VG::VG_BTN_R, VG::VG_BTN_L, VG::VG_BTN_R);
    assert!(
        bar.contains(&alt_n) && bar.contains(&alt_h),
        "bar: {bar:?}"
    );
    assert!(
        layout.hit_map.buttons.iter().any(|b| b.target == "alt+n")
            && layout.hit_map.buttons.iter().any(|b| b.target == "alt+h"),
        "hit targets must keep raw modifier keys"
    );
    assert!(
        !bar.contains("jump") && !bar.contains("esc") && !bar.contains("delete"),
        "compact session bar must omit jump/esc/delete: {bar:?}"
    );

    // 2. Typing a non-existent session name renders inline unboxed/selected `Create "<name>"` + `↵` + `[tab host]`.
    ctrl.commit_render(layout);
    assert!(ctrl.handle_text("gpu-run", false));
    let mut buf_create = Buffer::empty(area);
    let layout_create = render_frame_at(&mut buf_create, area, &ctrl, now_ms, Instant::now());
    let txt_create = buf_text(&buf_create, area);
    assert!(
        txt_create.contains("Create \"gpu-run\"") && txt_create.contains('↵'),
        "expected inline Create row with enter hint:\n{txt_create}"
    );
    let bar_create = buf_text(&buf_create, Rect::new(0, area.height - 1, area.width, 1));
    assert!(
        bar_create.contains("tab") && bar_create.contains("host"),
        "expected [tab host] on unlocked create row: {bar_create:?}"
    );
    assert_eq!(layout_create.hit_map.palette_rows.len(), 1);
    assert!(layout_create.hit_map.search_inline_host_pill.is_some());
    assert!(layout_create.hit_map.search_footer_host_pill.is_some());

    // 3. Typing `vapi` highlights matched grapheme `a` in bold CYAN and offers `[⌃]+[o] peek`.
    ctrl.commit_render(layout_create);
    assert!(ctrl.exit_search()); // clears query
    assert!(ctrl.handle_text("vapi", false));
    let mut buf_match = Buffer::empty(area);
    let layout_match = render_frame_at(&mut buf_match, area, &ctrl, now_ms, Instant::now());
    let row_rect = layout_match.hit_map.palette_rows[0].rect;
    assert_eq!(
        row_rect.height, 3,
        "session cards must use Hub's 3-row rounded glass-rim cards"
    );
    assert_eq!(
        buf_match[(row_rect.x + 1, row_rect.y)].symbol(),
        VG::VG_CAP_TL.to_string(),
        "top row of session card must render inset VG_CAP_TL glass rim"
    );
    assert_eq!(
        buf_match[(row_rect.x + 1, row_rect.y + 2)].symbol(),
        VG::VG_CAP_BL.to_string(),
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
    let ctrl_o = format!("{}⌃{}+{}o{} peek", VG::VG_BTN_L, VG::VG_BTN_R, VG::VG_BTN_L, VG::VG_BTN_R);
    assert!(
        bar_match.contains(&ctrl_o),
        "expected [⌃]+[o] peek: {bar_match:?}"
    );

    // 4. Explicit `vps:brandnew` locks both inline and footer host pills, and compact toasts stay below the 3-row input card.
    ctrl.commit_render(layout_match);
    assert!(ctrl.exit_search());
    assert!(ctrl.handle_text("vps:brandnew", false));
    ctrl.set_toast("vps offline", true);
    let mut buf_locked = Buffer::empty(area);
    let layout_locked = render_frame_at(&mut buf_locked, area, &ctrl, now_ms, Instant::now());
    assert!(layout_locked.hit_map.search_inline_host_pill.is_none());
    assert!(layout_locked.hit_map.search_footer_host_pill.is_none());
    let toast_rect = layout_locked
        .hit_map
        .toast_rect
        .expect("compact toast rendered");
    assert!(toast_rect.y >= 4);

    // 5. Empty connected host renders an unboxed italic `Create session on <host>` action row (no `#181825` session card at rest).
    let mut ctrl_empty_host = HubController::new(HUB_VIEW_SEARCH);
    ctrl_empty_host.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: vec![StatusEntry {
                key: "sess:dev".into(),
                section: "session".into(),
                state: "open".into(),
                session: "dev".into(),
                ..Default::default()
            }],
            machines: vec![("vps".into(), "connected".into())],
            current_session: "dev".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SEARCH.into()),
    });
    let mut buf_eh = Buffer::empty(area);
    let layout_eh = render_frame_at(&mut buf_eh, area, &ctrl_empty_host, now_ms, Instant::now());
    assert_eq!(layout_eh.hit_map.palette_rows.len(), 2);
    let empty_rect = layout_eh.hit_map.palette_rows[1].rect;
    let empty_row_txt = buf_text(&buf_eh, empty_rect);
    assert!(
        empty_row_txt.contains("Create session on vps")
            && empty_row_txt.contains("↵ create")
            && !empty_row_txt.contains(VG::VG_CAP_TL)
            && !empty_row_txt.contains(VG::VG_CAP_BL),
        "empty host create row must stay unboxed at rest with italic Create copy:\n{empty_row_txt}"
    );
    let mid_eh = empty_rect.y + 1;
    let has_italic = (empty_rect.x..empty_rect.right()).any(|x| {
        let cell = &buf_eh[(x, mid_eh)];
        cell.symbol() == "C" && cell.modifier.contains(Modifier::ITALIC) && cell.bg == Color::Reset
    });
    assert!(has_italic, "resting empty-host Create label must be italic on transparent bg");
}

#[test]
fn activity_float_renders_status_groups_icons_and_empty_state() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 66, 30);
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
                StatusEntry {
                    key: "osc:t3:".into(),
                    section: "osc".into(),
                    state: "done".into(),
                    app: "nvim".into(),
                    title: "nvim".into(),
                    msg: "Build succeeded".into(),
                    session: "dev".into(),
                    window_id: Some(12),
                    hc_id: "t3".into(),
                    status_since_ms: now_ms - 60_000,
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "osc:t4:".into(),
                    section: "osc".into(),
                    state: "done".into(),
                    app: "bash".into(),
                    title: "bash".into(),
                    msg: "Already visited".into(),
                    session: "dev".into(),
                    window_id: Some(13),
                    hc_id: "t4".into(),
                    status_since_ms: now_ms - 30_000,
                    unseen: false,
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
    assert_eq!(
        layout.hit_map.palette_rows.len(),
        3,
        "seen Done entry must be excluded from Alt+. Activity"
    );
    let act_card = layout.hit_map.palette_rows[0].rect;
    assert_eq!(
        act_card.height, 3,
        "activity items must use Hub's 3-row rounded glass-rim cards"
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y)].symbol(),
        VG::VG_CAP_TL.to_string()
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y + 1)].symbol(),
        T::VG_GUTTER_BAR.to_string()
    );
    assert_eq!(
        buf[(act_card.x + 1, act_card.y + 2)].symbol(),
        VG::VG_CAP_BL.to_string()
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
        text.contains("Done")
            && text.contains(T::activity_rex_icon(Some("done")).trim())
            && text.contains("Build succeeded")
            && !text.contains("Already visited"),
        "Done section must use emerald Rex Done capsule and show unseen Done only:\n{text}"
    );
    let badged_cargo = crate::icons::badged_rex_capsule_char(T::program_icon("cargo").0);
    assert!(
        text.contains(badged_cargo) && text.contains(T::program_icon("claude").0.trim()),
        "activity rows must render badged Rex capsule for unseen cargo and static capsule for seen claude:\n{text}"
    );
    assert!(
        !text.contains("current")
            && !text.contains("vps:api")
            && text.contains("· dev")
            && text.contains("· api")
            && text.contains("75%"),
        "activity rows must separate session with `·` (no host: prefix or current pill) and show right progress %:\n{text}"
    );
    let row0_txt = buf_text(
        &buf,
        Rect::new(act_card.x, act_card.y + 1, act_card.width, 1),
    );
    let cargo_idx = row0_txt
        .find(badged_cargo)
        .expect("badged cargo Rex capsule on unseen row 0");
    let msg_idx = row0_txt.find("2 tests failed").expect("message on row 0");
    let err_glyph = T::state_glyph_with_progress("error", None, 0).0;
    let err_idx = row0_txt
        .find(err_glyph.trim())
        .expect("right error glyph on row 0");
    assert!(
        cargo_idx < msg_idx
            && msg_idx < err_idx
            && !row0_txt.contains("cargo")
            && !row0_txt.contains(T::ICON_UNSEEN.trim()),
        "activity row should lead with badged Rex capsule, omit redundant app name and trailing dot, and keep right status:\n{row0_txt}"
    );
    let bar = buf_text(&buf, Rect::new(0, area.height - 1, area.width, 1));
    let ctrl_o = format!("{}⌃{}+{}o{} peek", VG::VG_BTN_L, VG::VG_BTN_R, VG::VG_BTN_L, VG::VG_BTN_R);
    assert!(
        bar.contains(&ctrl_o),
        "bar: {bar:?}"
    );
    assert!(
        layout.hit_map.buttons.len() == 1 && layout.hit_map.buttons[0].target == "ctrl+o",
        "activity bar hit target must stay ctrl+o"
    );
    assert!(
        !bar.contains("jump")
            && !bar.contains("esc")
            && !bar.contains("new")
            && !bar.contains("hidden"),
        "activity bar must ONLY show [⌃]+[o] peek: {bar:?}"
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
        layout_empty.hit_map.palette_box.x,
        layout_empty.hit_map.palette_box.y + 3,
        layout_empty.hit_map.palette_box.width,
        layout_empty.hit_map.palette_box.height.saturating_sub(3),
    );
    let list_txt = buf_text(&buf_empty, list_body);
    assert!(
        !list_txt.contains(VG::VG_CAP_TL) && !list_txt.contains(VG::VG_CAP_BL),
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
fn compact_search_and_activity_fill_all_rows_without_empty_bottom_gap() {
    let now_ms = 2_000_000_000u64;
    let area = Rect::new(0, 0, 66, 26);

    let row_has_content = |buf: &Buffer, r: Rect, y: u16| -> bool {
        (r.x..r.right()).any(|x| {
            let c = &buf[(x, y)];
            c.symbol() != " " || c.bg != Color::Reset
        })
    };

    // 1. Overflowing `Alt+K` Session Switcher: 1 local header + 5 local cards + 1 vps header + 5 vps cards = 32 rows > list_h (18).
    let mut entries = Vec::new();
    for i in 0..5 {
        entries.push(StatusEntry {
            key: format!("session:local-{i}"),
            section: "session".into(),
            state: "open".into(),
            session: format!("local-{i}"),
            ..Default::default()
        });
    }
    for i in 0..5 {
        entries.push(StatusEntry {
            key: format!("session:vps:rem-{i}"),
            section: "session".into(),
            state: "detached".into(),
            session: format!("vps:rem-{i}"),
            ..Default::default()
        });
    }
    let mut ctrl = HubController::new(HUB_VIEW_SEARCH);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries,
            machines: vec![("vps".into(), "connected".into())],
            current_session: "local-0".into(),
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_SEARCH.into()),
    });

    let mut buf = Buffer::empty(area);
    let layout0 = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());
    let body = layout0.hit_map.palette_box;
    let list_rect = Rect::new(body.x, body.y + 3, body.width, 18);
    assert_eq!(layout0.hit_map.palette_max_scroll, 32 - 18);
    for y in list_rect.top()..list_rect.bottom() {
        assert!(
            row_has_content(&buf, list_rect, y),
            "Alt+K overflowing list row {y} must not be empty blank space:\n{}",
            buf_text(&buf, area)
        );
    }
    // 1-row open Crust breathing gap separates `Create random session` (Row 23) from the Row 25 action buttons.
    assert!(
        !row_has_content(&buf, area, area.height - 2),
        "Alt+K must keep a 1-row open breathing gap above the action bar:\n{}",
        buf_text(&buf, area)
    );
    // Native 1pt float omits outer TUI box frame and lifts focused card into neutral SURFACE0 (#313244).
    assert_ne!(buf[(0, 0)].symbol(), VG::VG_FRAME_TL.to_string());
    let first_hit = &layout0.hit_map.palette_rows[0].rect;
    assert_eq!(buf[(first_hit.x + 2, first_hit.y + 1)].bg, T::SURFACE0);

    // Bottom-most visible card is cleanly clipped (height < 3) flush with list_rect.bottom().
    let last_hit = layout0.hit_map.palette_rows.last().expect("visible rows");
    assert!(
        last_hit.rect.height < 3 && last_hit.rect.bottom() == list_rect.bottom(),
        "bottom edge card should slice cleanly flush with list_rect.bottom(): {:?}",
        last_hit.rect
    );

    // Wheel-scrolling down 1 step advances by 1 row (slicing the top card cleanly) while keeping all 18 rows full.
    ctrl.commit_render(layout0);
    assert!(ctrl.handle_mouse_wheel(list_rect.x + 2, list_rect.y + 2, false));
    let mut buf1 = Buffer::empty(area);
    let layout1 = render_frame_at(&mut buf1, area, &ctrl, now_ms, Instant::now());
    assert_eq!(layout1.palette_scroll, 1);
    for y in list_rect.top()..list_rect.bottom() {
        assert!(
            row_has_content(&buf1, list_rect, y),
            "Alt+K list row {y} after 1-row scroll must not be empty:\n{}",
            buf_text(&buf1, area)
        );
    }

    // 2. Overflowing `Alt+.` Activity float: 9 items across 3 groups => 3 + 27 = 30 rows > list_h (20).
    let mut act_entries = Vec::new();
    for i in 0..9 {
        let state = match i / 3 {
            0 => "error",
            1 => "blocked",
            _ => "working",
        };
        act_entries.push(StatusEntry {
            key: format!("osc:t{i}:"),
            section: "osc".into(),
            state: state.into(),
            app: "cargo".into(),
            msg: format!("task {i}"),
            session: format!("s{i}"),
            hc_id: format!("t{i}"),
            status_since_ms: now_ms - 5_000,
            ..Default::default()
        });
    }
    let mut act = HubController::new(HUB_VIEW_ACTIVITY);
    act.apply_snapshot(SnapshotMessage {
        snapshot: StatusSnapshot {
            entries: act_entries,
            ..Default::default()
        },
        shown: true,
        view: Some(HUB_VIEW_ACTIVITY.into()),
    });
    let mut act_buf = Buffer::empty(area);
    let act_layout = render_frame_at(&mut act_buf, area, &act, now_ms, Instant::now());
    assert_ne!(act_buf[(0, 0)].symbol(), VG::VG_FRAME_TL.to_string());
    let act_body = act_layout.hit_map.palette_box;
    let act_list = Rect::new(act_body.x, act_body.y + 3, act_body.width, 20);
    assert_eq!(act_layout.hit_map.palette_max_scroll, 30 - 20);
    for y in act_list.top()..act_list.bottom() {
        assert!(
            row_has_content(&act_buf, act_list, y),
            "Alt+. overflowing list row {y} must not be empty blank space:\n{}",
            buf_text(&act_buf, area)
        );
    }
    // 1-row open Crust breathing gap separates the bottom Activity card (Row 23) from `[⌃]+[o] peek` (Row 25).
    assert!(
        !row_has_content(&act_buf, area, area.height - 2),
        "Alt+. must keep a 1-row open breathing gap above the action bar:\n{}",
        buf_text(&act_buf, area)
    );
}

#[test]
fn hub_host_bar_chrome_seamless_and_sessions_current_pill() {
    let now_ms = 5_000_000u64;
    let snap = StatusSnapshot {
        entries: vec![
            StatusEntry {
                key: "session:dev".into(),
                section: "session".into(),
                state: "open".into(),
                session: "dev".into(),
                ..Default::default()
            },
            StatusEntry {
                key: "session:api".into(),
                section: "session".into(),
                state: "open".into(),
                session: "api".into(),
                ..Default::default()
            },
        ],
        machines: vec![
            ("vps".into(), "connected".into()),
            ("gpu".into(), "connected".into()),
        ],
        current_session: "dev".into(),
        ..Default::default()
    };
    let mut ctrl = HubController::new(HUB_VIEW_SESSIONS);
    ctrl.apply_snapshot(SnapshotMessage {
        snapshot: snap,
        shown: true,
        view: Some(HUB_VIEW_SESSIONS.into()),
    });

    let area = Rect::new(0, 0, 140, 24);
    let mut buf = Buffer::empty(area);
    let layout = render_frame_at(&mut buf, area, &ctrl, now_ms, Instant::now());

    // Host bar has 3 flush Chrome Seamless host tabs: local (active cyan), vps (idle), gpu (idle with VG_TAB_DIV).
    assert_eq!(layout.hit_map.host_pills.len(), 3);
    let h_local = &layout.hit_map.host_pills[0].rect;
    let h_vps = &layout.hit_map.host_pills[1].rect;
    let h_gpu = &layout.hit_map.host_pills[2].rect;
    assert_eq!(h_local.right(), h_vps.x, "host tabs must sit flush (0-col gap)");
    assert_eq!(h_vps.right(), h_gpu.x, "host tabs must sit flush (0-col gap)");
    assert_eq!(buf[(h_local.x, 0)].symbol(), VG::VG_TAB_TL_CYAN.to_string());
    assert_eq!(buf[(h_local.x, 0)].fg, T::TERM_BG);
    assert_eq!(buf[(h_vps.x, 0)].symbol(), " ");
    assert_eq!(buf[(h_gpu.x, 0)].symbol(), " ");
    assert_eq!(buf[(h_vps.x, 1)].symbol(), " ");
    assert_eq!(buf[(h_gpu.x, 1)].symbol(), T::VG_TAB_DIV.to_string());
    // Host bar margins stay clean spaces (no retired bottom rule U+1000A3).
    assert_eq!(buf[(0, 1)].symbol(), " ");
    assert_eq!(buf[(h_gpu.right(), 1)].symbol(), " ");
    let host_row1 = buf_text(&buf, Rect::new(0, 1, area.width, 1));
    assert!(!host_row1.contains('\u{1000A3}'));

    // Hovering `vps` lifts it into an elevated Mantle rounded tab and hides `gpu`'s leading divider.
    ctrl.hover.host = Some("vps".into());
    let mut buf_hov = Buffer::empty(area);
    let _ = render_frame_at(&mut buf_hov, area, &ctrl, now_ms, Instant::now());
    assert_eq!(buf_hov[(h_vps.x, 0)].symbol(), VG::VG_TAB_TL.to_string());
    assert_eq!(buf_hov[(h_vps.x, 0)].fg, T::TILE_BG);
    assert_eq!(buf_hov[(h_gpu.x, 1)].symbol(), " ");

    // Full Hub Sessions column shows the cyan `current` pill on the active OS-window session.
    let left_txt = buf_text(&buf, layout.hit_map.left);
    assert!(
        left_txt.contains("dev") && left_txt.contains("current"),
        "expected cyan `current` pill on Full Hub session row:\n{left_txt}"
    );
}
