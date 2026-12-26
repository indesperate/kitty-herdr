use super::*;

fn ev_msg(seq: u64, etype: &str, terminal: &str, data: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "event",
        "params": {
            "seq": seq,
            "type": etype,
            "terminal": terminal,
            "data": data,
        }
    })
}

#[test]
fn applies_all_12_event_types_and_ignores_stale_seq() {
    let mut tr = EventTracker::default();
    let now = Instant::now();

    // Initial subscribe seeds terminals + seq.
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 10,
            "terminals": [{
                "address": "t1",
                "state": "live",
                "pid": 100,
                "rm": true,
                "cwd": "/home/me",
                "labels": {"kitty_session": "dev", "herdr.seen": "500"}
            }]
        }
    });
    let acts = tr.handle_message_at(&sub, false, now, 1000);
    assert!(tr.is_seeded());
    assert_eq!(tr.seq(), 10);
    assert!(acts.contains(&EventAction::RefreshMachines));
    assert_eq!(tr.seen_watermarks().get("t1"), Some(&500));

    // Stale seq <= 10 is ignored.
    let stale = ev_msg(10, "title", "t1", json!({"title": "stale"}));
    assert!(tr.handle_message_at(&stale, false, now, 1001).is_empty());
    assert!(tr.terminal("t1").unwrap().get("title").is_none());

    // 1. created
    tr.handle_message_at(
        &ev_msg(
            11,
            "created",
            "t2",
            json!({
                "address": "t2",
                "state": "live",
                "pid": 200,
                "rm": true,
                "cwd": "/proj",
                "labels": {"kitty_session": "dev", "herdr.seen": "1000"}
            }),
        ),
        false,
        now,
        1100,
    );
    assert_eq!(tr.terminal("t2").unwrap()["pid"], 200);
    assert_eq!(tr.seen_watermarks().get("t2"), Some(&1000));

    // 2. status (with status_ms and records/reported)
    let st_acts = tr.handle_message_at(
        &ev_msg(
            12,
            "status",
            "t1",
            json!({
                "status": {"state": "working", "app": "claude"},
                "records": {"sub": {"state": "working"}},
                "reported": {"ok": true},
                "status_ms": 2000
            }),
        ),
        false,
        now,
        2500,
    );
    assert!(st_acts.contains(&EventAction::UiDirty { bar: true }));
    assert_eq!(tr.status_since_map().get("t1"), Some(&2000));
    assert_eq!(tr.terminal("t1").unwrap()["status"]["state"], "working");
    assert_eq!(tr.terminal("t1").unwrap()["reported"]["ok"], true);

    // status without status_ms changing root word -> uses now_ms and emits Attention;
    // same root word preserves status_since_ms and does NOT re-emit Attention.
    let blocked_acts = tr.handle_message_at(
        &ev_msg(
            13,
            "status",
            "t1",
            json!({"status": {"state": "blocked", "app": "claude", "kind": "permission", "msg": "Allow?"}}),
        ),
        false,
        now,
        3000,
    );
    assert_eq!(tr.status_since_map().get("t1"), Some(&3000));
    assert!(
        blocked_acts.contains(&EventAction::Attention(AttentionEvent {
            addr: "t1".to_owned(),
            state: "blocked".to_owned(),
            kind: "permission".to_owned(),
            app: "claude".to_owned(),
            session: "dev".to_owned(),
            title: String::new(),
            msg: "Allow?".to_owned(),
            unseen_count: 1,
        }))
    );
    let dup_acts = tr.handle_message_at(
        &ev_msg(
            14,
            "status",
            "t1",
            json!({"status": {"state": "blocked", "app": "claude", "msg": "still waiting"}}),
        ),
        false,
        now,
        3500,
    );
    assert_eq!(tr.status_since_map().get("t1"), Some(&3000));
    assert!(
        !dup_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_))),
        "duplicate (state, status_since_ms) must not re-fire Attention"
    );

    // 3. labels (with record preserving status_since_ms when root word unchanged, and without record)
    tr.handle_message_at(
        &ev_msg(
            15,
            "labels",
            "t1",
            json!({
                "labels": {"kitty_session": "work", "herdr.seen": "2500"},
                "record": {
                    "address": "t1",
                    "state": "live",
                    "pid": 100,
                    "rm": true,
                    "cwd": "/home/me",
                    "labels": {"kitty_session": "work", "herdr.seen": "2500"},
                    "status": {"state": "blocked", "app": "claude"}
                }
            }),
        ),
        false,
        now,
        4000,
    );
    assert_eq!(tr.session_for_addr("t1"), Some("work"));
    assert_eq!(tr.seen_watermarks().get("t1"), Some(&2500));
    assert_eq!(
        tr.status_since_map().get("t1"),
        Some(&3000),
        "labels record replace must preserve status_since_ms when root status word unchanged"
    );

    tr.handle_message_at(
        &ev_msg(
            16,
            "labels",
            "t1",
            json!({"labels": {"kitty_session": "dev2"}}),
        ),
        false,
        now,
        4100,
    );
    assert_eq!(tr.session_for_addr("t1"), Some("dev2"));
    assert_eq!(
        tr.terminal("t1").unwrap()["labels"]["kitty_session"],
        "dev2"
    );

    // 4. turn
    tr.handle_message_at(
        &ev_msg(17, "turn", "t1", json!({"turn": 4})),
        false,
        now,
        4200,
    );
    assert_eq!(tr.terminal("t1").unwrap()["turn"], 4);

    // 5. title
    tr.handle_message_at(
        &ev_msg(18, "title", "t1", json!({"title": "nvim main.rs"})),
        false,
        now,
        4300,
    );
    assert_eq!(tr.terminal("t1").unwrap()["title"], "nvim main.rs");

    // 6. keep
    tr.handle_message_at(
        &ev_msg(19, "keep", "t1", json!({"keep": true})),
        false,
        now,
        4400,
    );
    assert_eq!(tr.terminal("t1").unwrap()["keep"], true);

    // 7. size
    tr.handle_message_at(
        &ev_msg(20, "size", "t1", json!({"cols": 120, "rows": 40})),
        false,
        now,
        4500,
    );
    assert_eq!(tr.terminal("t1").unwrap()["cols"], 120);
    assert_eq!(tr.terminal("t1").unwrap()["rows"], 40);

    // 8. foreground + terminal_cwd preference (must mark bar dirty so Top Bar icons/titles update)
    assert_eq!(tr.terminal_cwd("t1").as_deref(), Some("/home/me"));
    let fg_acts = tr.handle_message_at(
        &ev_msg(
            21,
            "foreground",
            "t1",
            json!({"name": "cargo", "argv": ["cargo", "test"], "cwd": "/home/me/app"}),
        ),
        false,
        now,
        4600,
    );
    assert!(fg_acts.contains(&EventAction::UiDirty { bar: true }));
    assert_eq!(tr.terminal_cwd("t1").as_deref(), Some("/home/me/app"));
    assert_eq!(tr.terminal("t1").unwrap()["foreground"]["name"], "cargo");

    // 9. lost -> state="live", pid=null, foreground removed, reason/finished_ms set, bar dirty
    let lost_acts = tr.handle_message_at(
        &ev_msg(
            22,
            "lost",
            "t1",
            json!({"reason": "disconnect", "finished_ms": 4700}),
        ),
        false,
        now,
        4700,
    );
    assert!(lost_acts.contains(&EventAction::UiDirty { bar: true }));
    let t1_lost = tr.terminal("t1").unwrap();
    assert_eq!(t1_lost["state"], "live");
    assert!(t1_lost["pid"].is_null());
    assert!(t1_lost.get("foreground").is_none());
    assert_eq!(t1_lost["reason"], "disconnect");
    assert_eq!(t1_lost["finished_ms"], 4700);
    assert_eq!(tr.terminal_cwd("t1").as_deref(), Some("/home/me"));

    // 10. restarted -> replaces full record + emits Restarted + bar dirty
    let r_acts = tr.handle_message_at(
        &ev_msg(
            23,
            "restarted",
            "t1",
            json!({
                "address": "t1",
                "state": "live",
                "pid": 999,
                "rm": true,
                "cwd": "/home/me",
                "labels": {"kitty_session": "dev2"}
            }),
        ),
        false,
        now,
        4800,
    );
    assert!(r_acts.contains(&EventAction::Restarted("t1".to_owned())));
    assert!(r_acts.contains(&EventAction::UiDirty { bar: true }));
    assert_eq!(tr.terminal("t1").unwrap()["pid"], 999);

    // 11. finished -> state="finished", no Attention emitted
    tr.handle_message_at(
        &ev_msg(
            24,
            "foreground",
            "t2",
            json!({"name": "make", "cwd": "/proj/sub"}),
        ),
        false,
        now,
        4900,
    );
    let fin_acts = tr.handle_message_at(
        &ev_msg(
            25,
            "finished",
            "t2",
            json!({
                "reason": "exit",
                "exit_code": 2,
                "signal": null,
                "finished_ms": 5000
            }),
        ),
        false,
        now,
        5000,
    );
    assert!(
        !fin_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );
    let t2_fin = tr.terminal("t2").unwrap();
    assert_eq!(t2_fin["state"], "finished");
    assert_eq!(t2_fin["exit_code"], 2);
    assert_eq!(t2_fin["reason"], "exit");
    assert_eq!(t2_fin["finished_ms"], 5000);
    assert!(t2_fin.get("foreground").is_none());

    // 12. doc -> emits DocChanged
    let doc_msg = json!({
        "jsonrpc": "2.0",
        "method": "event",
        "params": {
            "seq": 26,
            "type": "doc",
            "machine": "vps",
            "data": {"name": "kitty-sessions", "version": 9}
        }
    });
    let doc_acts = tr.handle_message_at(&doc_msg, false, now, 5100);
    assert!(doc_acts.contains(&EventAction::DocChanged {
        name: "kitty-sessions".to_owned(),
        machine: Some("vps".to_owned()),
        version: Some(9),
    }));

    // 13. removed -> deletes terminal from RAM
    tr.handle_message_at(&ev_msg(27, "removed", "t2", json!({})), false, now, 5200);
    assert!(tr.terminal("t2").is_none());
    assert!(!tr.seen_watermarks().contains_key("t2"));
}

#[test]
fn live_listing_normalizes_parent_for_local_and_remote_machines() {
    let mut tr = EventTracker::default();
    tr.set_hello(&json!({
        "generation": 1,
        "framed": true,
        "core": {"id": "core-local-id", "name": "workstation"}
    }));
    tr.set_machines(vec![
        json!({"name": "vps", "id": "m-vps-1", "host": "vps.example.com", "state": "connected"}),
        json!({"name": "gpu-a", "id": "m-gpu-a", "host": "shared.internal", "state": "connected"}),
        json!({"name": "gpu-b", "id": "m-gpu-b", "host": "shared.internal", "state": "connected"}),
        json!({"name": "solo", "id": "m-solo", "host": "solo.internal", "state": "connected"}),
    ]);

    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 1,
            "terminals": [
                {"address": "t1", "state": "live", "parent": "core-local-id/t0"},
                {"address": "t2", "state": "live", "parent": "workstation/t0"},
                {"address": "vps/t3", "state": "live", "parent": "m-vps-1/t1"},
                {"address": "vps/t4", "state": "live", "parent": "vps/t1"},
                {"address": "solo/t5", "state": "live", "parent": "solo.internal/t9"},
                {"address": "gpu-a/t6", "state": "live", "parent": "shared.internal/t8"},
            ]
        }
    });
    tr.handle_message_at(&sub, false, Instant::now(), 1000);

    let listing = tr.live_listing();
    let by_addr: HashMap<String, &Value> = listing["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["address"].as_str().unwrap().to_owned(), t))
        .collect();

    assert_eq!(by_addr["t1"]["parent"], "t0");
    assert_eq!(by_addr["t2"]["parent"], "t0");
    assert_eq!(by_addr["vps/t3"]["parent"], "vps/t1");
    assert_eq!(by_addr["vps/t4"]["parent"], "vps/t1");
    assert_eq!(by_addr["solo/t5"]["parent"], "solo/t9");
    // Ambiguous host shared by gpu-a and gpu-b is left untouched.
    assert_eq!(by_addr["gpu-a/t6"]["parent"], "shared.internal/t8");
    assert_eq!(listing["machines"].as_array().unwrap().len(), 4);
}

#[test]
fn mark_seen_only_fires_for_unseen_attention_states() {
    let mut tr = EventTracker::default();
    let now = Instant::now();
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 5,
            "terminals": [
                {
                    "address": "t_done",
                    "state": "live",
                    "status": {"state": "done"},
                    "status_ms": 5000,
                    "labels": {"herdr.seen": "4000"}
                },
                {
                    "address": "t_work",
                    "state": "live",
                    "status": {"state": "working"},
                    "status_ms": 5000,
                    "labels": {}
                }
            ]
        }
    });
    let seed_acts = tr.handle_message_at(&sub, false, now, 6000);
    // Seed must NOT emit Attention toast even when unseen.
    assert!(
        !seed_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );
    assert_eq!(tr.unseen_attention_count(), 1);

    // working is not an attention state -> None.
    assert_eq!(tr.mark_seen_at("t_work", 6000), None);
    // done with status_since_ms (5000) > seen (4000) -> bumps to max(now_ms, status_since_ms).
    assert_eq!(tr.mark_seen_at("t_done", 6000), Some(6000));
    assert_eq!(tr.unseen_attention_count(), 0);
    assert_eq!(tr.seen_watermarks().get("t_done"), Some(&6000));
    assert_eq!(
        tr.terminal("t_done").unwrap()["labels"]["herdr.seen"],
        "6000"
    );
    // Already seen -> None.
    assert_eq!(tr.mark_seen_at("t_done", 7000), None);

    // New error status at 8000 makes it unseen again; clock skew now_ms < status_since_ms clamps to status_since_ms.
    let err_acts = tr.handle_message_at(
        &ev_msg(
            6,
            "status",
            "t_done",
            json!({"status": {"state": "error"}, "status_ms": 8000}),
        ),
        false,
        now,
        7500,
    );
    assert!(
        err_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(ev) if ev.addr == "t_done" && ev.state == "error"))
    );
    assert_eq!(tr.mark_seen_at("t_done", 7500), Some(8000));
    assert_eq!(tr.mark_seen_at("t_done", 8000), None);
}

#[test]
fn attention_events_and_pick_next_attention_priority_and_exclude() {
    let mut tr = EventTracker::default();
    let now = Instant::now();
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 1,
            "terminals": [
                {
                    "address": "t_done_new",
                    "state": "live",
                    "status": {"state": "done", "app": "task", "title": "build"},
                    "status_ms": 9000,
                    "labels": {"kitty_session": "local"}
                },
                {
                    "address": "vps/t_err",
                    "state": "live",
                    "status": {"state": "error", "app": "codex", "msg": "failed"},
                    "status_ms": 5000,
                    "labels": {"kitty_session": "dev"}
                },
                {
                    "address": "t_dead",
                    "state": "finished",
                    "status": {"state": "blocked"},
                    "status_ms": 99999,
                    "labels": {"kitty_session": "local"}
                }
            ]
        }
    });
    let seed_acts = tr.handle_message_at(&sub, false, now, 10000);
    assert!(
        !seed_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );
    assert_eq!(tr.unseen_attention_count(), 2);

    // error beats done even though done is newer.
    assert_eq!(
        tr.pick_next_attention(None),
        Some(AttentionTarget {
            addr: "vps/t_err".to_owned(),
            session: "vps:dev".to_owned(),
            state: "error".to_owned(),
            unseen_count: 2,
        })
    );
    // Excluding vps/t_err falls through to t_done_new.
    assert_eq!(
        tr.pick_next_attention(Some("vps/t_err")),
        Some(AttentionTarget {
            addr: "t_done_new".to_owned(),
            session: "local".to_owned(),
            state: "done".to_owned(),
            unseen_count: 2,
        })
    );

    // Created live terminal with unseen blocked status emits Attention with resolved remote session.
    let created_acts = tr.handle_message_at(
        &ev_msg(
            2,
            "created",
            "vps/t_blk_a",
            json!({
                "address": "vps/t_blk_a",
                "state": "live",
                "title": "Claude",
                "status": {"state": "blocked", "kind": "permission", "app": "claude", "msg": "Run tests?"},
                "status_ms": 11000,
                "labels": {"kitty_session": "api"}
            }),
        ),
        false,
        now,
        11000,
    );
    assert!(
        created_acts.contains(&EventAction::Attention(AttentionEvent {
            addr: "vps/t_blk_a".to_owned(),
            state: "blocked".to_owned(),
            kind: "permission".to_owned(),
            app: "claude".to_owned(),
            session: "vps:api".to_owned(),
            title: "Claude".to_owned(),
            msg: "Run tests?".to_owned(),
            unseen_count: 3,
        }))
    );

    // Second blocked terminal with same timestamp: tie-breaks by addr ("t_blk_0" < "vps/t_blk_a").
    tr.handle_message_at(
        &ev_msg(
            3,
            "created",
            "t_blk_0",
            json!({
                "address": "t_blk_0",
                "state": "live",
                "status": {"state": "blocked"},
                "status_ms": 11000,
                "labels": {"kitty_session": "local"}
            }),
        ),
        false,
        now,
        11000,
    );
    assert_eq!(
        tr.pick_next_attention(None).map(|t| t.addr),
        Some("t_blk_0".to_owned())
    );

    // Newer blocked beats older blocked.
    tr.handle_message_at(
        &ev_msg(
            4,
            "status",
            "vps/t_blk_a",
            json!({"status": {"state": "blocked", "msg": "New prompt"}, "status_ms": 12000}),
        ),
        false,
        now,
        12000,
    );
    assert_eq!(
        tr.pick_next_attention(None).map(|t| t.addr),
        Some("vps/t_blk_a".to_owned())
    );

    // Mark all others seen; excluding the only unseen pane falls back to still-active
    // attention panes (`t_blk_0` is still blocked) while preserving accurate unseen_count.
    tr.mark_seen_at("t_done_new", 13000);
    tr.mark_seen_at("vps/t_err", 13000);
    tr.mark_seen_at("t_blk_0", 13000);
    assert_eq!(tr.unseen_attention_count(), 1);
    assert_eq!(
        tr.pick_next_attention(Some("vps/t_blk_a")),
        Some(AttentionTarget {
            addr: "t_blk_0".to_owned(),
            session: "local".to_owned(),
            state: "blocked".to_owned(),
            unseen_count: 1,
        })
    );

    // Leaving attention state and returning re-fires Attention.
    let work_acts = tr.handle_message_at(
        &ev_msg(
            5,
            "status",
            "vps/t_blk_a",
            json!({"status": {"state": "working"}, "status_ms": 14000}),
        ),
        false,
        now,
        14000,
    );
    assert!(
        !work_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );
    assert_eq!(tr.unseen_attention_count(), 0);
    let again_acts = tr.handle_message_at(
        &ev_msg(
            6,
            "status",
            "vps/t_blk_a",
            json!({"status": {"state": "done", "app": "claude", "msg": "All set"}, "status_ms": 15000}),
        ),
        false,
        now,
        15000,
    );
    assert!(again_acts.iter().any(|a| {
        matches!(a, EventAction::Attention(ev) if ev.addr == "vps/t_blk_a" && ev.state == "done" && ev.unseen_count == 1)
    }));
}

#[test]
fn keyed_records_and_same_state_re_reports_trigger_attention_and_jump() {
    let mut tr = EventTracker::default();
    let now = Instant::now();
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 1,
            "terminals": [{
                "address": "t1",
                "state": "live",
                "pid": 100,
                "labels": {"kitty_session": "dev"}
            }]
        }
    });
    tr.handle_message_at(&sub, false, now, 1000);

    // 1. Keyed record (`oscrun -i build sleep 2`) without root status fires Attention on done.
    let work_acts = tr.handle_message_at(
        &ev_msg(
            2,
            "status",
            "t1",
            json!({
                "status": null,
                "records": {"build": {"state": "working", "app": "sleep", "msg": "sleep 2"}},
                "reported": true,
                "status_ms": null
            }),
        ),
        false,
        now,
        2000,
    );
    assert!(
        !work_acts
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );

    let done_acts = tr.handle_message_at(
        &ev_msg(
            3,
            "status",
            "t1",
            json!({
                "status": null,
                "records": {"build": {"state": "done", "app": "sleep", "msg": "sleep 2 (2.0s)"}},
                "reported": true,
                "status_ms": null
            }),
        ),
        false,
        now,
        4000,
    );
    assert!(done_acts.contains(&EventAction::Attention(AttentionEvent {
        addr: "t1".to_owned(),
        state: "done".to_owned(),
        kind: String::new(),
        app: "sleep".to_owned(),
        session: "dev".to_owned(),
        title: String::new(),
        msg: "sleep 2 (2.0s)".to_owned(),
        unseen_count: 1,
    })));
    assert_eq!(tr.unseen_attention_count(), 1);
    assert_eq!(
        tr.pick_next_attention(None),
        Some(AttentionTarget {
            addr: "t1".to_owned(),
            session: "dev".to_owned(),
            state: "done".to_owned(),
            unseen_count: 1,
        })
    );

    // 2. After marking seen, active fallback still lets another pane jump to t1 (`unseen_count: 0`),
    //    while focusing t1 (`exclude_addr: Some("t1")`) returns None.
    assert_eq!(tr.mark_seen_at("t1", 5000), Some(5000));
    assert_eq!(tr.unseen_attention_count(), 0);
    assert_eq!(
        tr.pick_next_attention(Some("t2")),
        Some(AttentionTarget {
            addr: "t1".to_owned(),
            session: "dev".to_owned(),
            state: "done".to_owned(),
            unseen_count: 0,
        })
    );
    assert_eq!(tr.pick_next_attention(Some("t1")), None);

    // 3. Same-state re-report with stale status_ms (`oscrun --emit done -m "second run"`)
    //    advances status_since_ms past seen watermark and re-fires Attention.
    let replay_same = tr.handle_message_at(
        &ev_msg(
            4,
            "status",
            "t1",
            json!({
                "status": null,
                "records": {"build": {"state": "done", "app": "sleep", "msg": "sleep 2 (2.0s)"}},
                "reported": true,
                "status_ms": 4000
            }),
        ),
        false,
        now,
        6000,
    );
    assert!(
        !replay_same
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_))),
        "identical replay of seen status must not re-fire Attention"
    );

    let fresh_done = tr.handle_message_at(
        &ev_msg(
            5,
            "status",
            "t1",
            json!({
                "status": {"state": "done", "app": "sleep", "msg": "second run"},
                "records": {},
                "reported": true,
                "status_ms": 4000
            }),
        ),
        false,
        now,
        7000,
    );
    assert_eq!(tr.status_since_map().get("t1"), Some(&7000));
    assert!(fresh_done.iter().any(|a| {
        matches!(a, EventAction::Attention(ev) if ev.addr == "t1" && ev.msg == "second run")
    }));

    // 4. Shell-return status reset (`herdr-core` watch_foreground clears status to null ~500ms
    //    after `oscrun` exits back to fish/bash) retains unseen `done`/`error` directly on the
    //    terminal record so Hub, Bar, and `ctrl+;` all keep seeing it until visited.
    tr.handle_message_at(
        &ev_msg(
            6,
            "status",
            "t1",
            json!({"status": null, "records": {}, "reported": true, "status_ms": 8000}),
        ),
        false,
        now,
        8000,
    );
    assert_eq!(tr.unseen_attention_count(), 1);
    assert_eq!(
        tr.terminal("t1")
            .and_then(|t| t.get("status"))
            .and_then(|s| s.get("msg"))
            .and_then(Value::as_str),
        Some("second run"),
        "retained unseen done record must remain on terminal for Hub & Bar snapshots"
    );
    assert_eq!(
        tr.pick_next_attention(Some("t2")),
        Some(AttentionTarget {
            addr: "t1".to_owned(),
            session: "dev".to_owned(),
            state: "done".to_owned(),
            unseen_count: 1,
        })
    );
    assert_eq!(tr.pick_next_attention(Some("t1")), None);

    // Unrelated label update (full record with null status) preserves retained unseen outcome.
    tr.handle_message_at(
        &ev_msg(
            7,
            "labels",
            "t1",
            json!({
                "labels": {"kitty_session": "dev", "herdr.seen": "5000", "tag": "x"},
                "record": {
                    "address": "t1",
                    "state": "live",
                    "pid": 1,
                    "status": null,
                    "records": null,
                    "labels": {"kitty_session": "dev", "herdr.seen": "5000", "tag": "x"}
                }
            }),
        ),
        false,
        now,
        8500,
    );
    assert_eq!(
        tr.terminal("t1")
            .and_then(|t| t.get("status"))
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str),
        Some("done"),
        "unrelated label update must not wipe retained unseen done"
    );

    // Visiting/marking seen clears the retained status from the terminal (Hub, Bar, & ctrl+;).
    assert_eq!(tr.mark_seen_at("t1", 9000), Some(9000));
    assert_eq!(tr.unseen_attention_count(), 0);
    assert_eq!(tr.pick_next_attention(None), None);
    assert!(
        tr.terminal("t1").and_then(|t| t.get("status")).is_none(),
        "mark_seen must clear retained outcome record from terminal"
    );

    // 5. Clearing transient states (`working`, `blocked`) on shell-return reset must NOT retain.
    for (seq, st, ts) in [(8, "working", 10000u64), (10, "blocked", 11200u64)] {
        tr.handle_message_at(
            &ev_msg(
                seq,
                "status",
                "t1",
                json!({"status": {"state": st, "app": "sleep"}, "status_ms": ts}),
            ),
            false,
            now,
            ts,
        );
        tr.handle_message_at(
            &ev_msg(
                seq + 1,
                "status",
                "t1",
                json!({"status": null, "records": {}, "reported": true, "status_ms": ts + 500}),
            ),
            false,
            now,
            ts + 500,
        );
        assert_eq!(tr.unseen_attention_count(), 0);
        assert_eq!(tr.pick_next_attention(None), None);
        assert!(tr.terminal("t1").and_then(|t| t.get("status")).is_none());
    }

    // 6. Mixed root `working` + keyed `error` drops transient `working` and retains only `error`.
    tr.handle_message_at(
        &ev_msg(
            12,
            "status",
            "t1",
            json!({
                "status": {"state": "working", "app": "shell"},
                "records": {
                    "build": {"state": "error", "app": "cargo", "msg": "exit 1"},
                    "lint": {"state": "working", "app": "ruff"}
                },
                "status_ms": 12000
            }),
        ),
        false,
        now,
        12000,
    );
    tr.handle_message_at(
        &ev_msg(
            13,
            "status",
            "t1",
            json!({"status": null, "records": {}, "reported": true, "status_ms": 12500}),
        ),
        false,
        now,
        12500,
    );
    assert!(tr.terminal("t1").and_then(|t| t.get("status")).is_none());
    let recs = tr
        .terminal("t1")
        .and_then(|t| t.get("records"))
        .and_then(Value::as_object)
        .expect("retained error record");
    assert_eq!(recs.len(), 1);
    assert!(recs.contains_key("build"));
    assert_eq!(
        tr.pick_next_attention(None).map(|t| t.state),
        Some("error".to_owned())
    );

    // New `working` status supersedes a retained unseen `error` cleanly.
    tr.handle_message_at(
        &ev_msg(
            14,
            "status",
            "t1",
            json!({"status": {"state": "working", "app": "sleep"}, "status_ms": 13000}),
        ),
        false,
        now,
        13000,
    );
    assert_eq!(tr.pick_next_attention(None), None);
    assert!(tr.terminal("t1").and_then(|t| t.get("records")).is_none());
}

#[test]
fn remote_pane_mark_seen_and_rerun_survives_lagging_remote_clock() {
    use crate::daemon::snapshot::build_status_snapshot;

    let mut tr = EventTracker::default();
    let now = Instant::now();
    // Remote host clock (~1_000_000) lags local host clock (~1_300_000) by 5 minutes.
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 1,
            "terminals": [{
                "address": "vps/t1",
                "state": "live",
                "pid": 42,
                "labels": {"kitty_session": "dev"}
            }]
        }
    });
    tr.handle_message_at(&sub, false, now, 1_300_000);

    // Shot 1: OpenCode working -> blocked (root + child record pair).
    tr.handle_message_at(
        &ev_msg(
            2,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "working", "app": "opencode", "title": "Fix bug"},
                "records": {"ses_1": {"state": "working", "app": "opencode", "title": "Fix bug"}},
                "status_ms": 1_000_001
            }),
        ),
        false,
        now,
        1_300_001,
    );
    let shot1_root = tr.handle_message_at(
        &ev_msg(
            3,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "Fix bug", "msg": "Run cargo test"},
                "records": {"ses_1": {"state": "working", "app": "opencode", "title": "Fix bug"}},
                "status_ms": 1_000_005
            }),
        ),
        false,
        now,
        1_300_005,
    );
    assert!(shot1_root.iter().any(|a| matches!(
        a,
        EventAction::Attention(ev) if ev.addr == "vps/t1" && ev.state == "blocked"
    )));
    // Child mirror arriving immediately after root must NOT double-fire.
    let shot1_child = tr.handle_message_at(
        &ev_msg(
            4,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "Fix bug", "msg": "Run cargo test"},
                "records": {"ses_1": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "Fix bug", "msg": "Run cargo test"}},
                "status_ms": 1_000_005
            }),
        ),
        false,
        now,
        1_300_006,
    );
    assert!(
        !shot1_child
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_)))
    );
    assert_eq!(tr.unseen_attention_count(), 1);

    // User switches to the remote pane: watermark must stay in remote clock domain (1_000_005),
    // NOT jump to local wall clock (1_305_000).
    assert_eq!(tr.mark_seen_at("vps/t1", 1_305_000), Some(1_000_005));
    assert_eq!(tr.unseen_attention_count(), 0);
    assert_eq!(
        tr.terminal("vps/t1").unwrap()["labels"]["herdr.seen"],
        "1000005"
    );

    // User approves & reruns on the remote pane: working -> blocked at remote clock 1_000_015
    // (still far behind local clock 1_305_015!).
    tr.handle_message_at(
        &ev_msg(
            5,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "working", "app": "opencode", "title": "Fix bug"},
                "records": {"ses_1": {"state": "working", "app": "opencode", "title": "Fix bug"}},
                "status_ms": 1_000_010
            }),
        ),
        false,
        now,
        1_305_010,
    );
    let shot2 = tr.handle_message_at(
        &ev_msg(
            6,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "Fix bug", "msg": "Run cargo test"},
                "records": {"ses_1": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "Fix bug", "msg": "Run cargo test"}},
                "status_ms": 1_000_015
            }),
        ),
        false,
        now,
        1_305_015,
    );
    assert!(shot2.iter().any(|a| matches!(
        a,
        EventAction::Attention(ev) if ev.addr == "vps/t1" && ev.state == "blocked" && ev.unseen_count == 1
    )));
    assert_eq!(tr.unseen_attention_count(), 1);

    // Hub snapshot must also mark the remote pane unseen (dot visible).
    let listing = tr.live_listing();
    let empty_open = HashSet::new();
    let empty_wins = HashMap::new();
    let empty_hidden = HashSet::new();
    let snap = build_status_snapshot(crate::daemon::snapshot::SnapshotInputs {
        open_sessions: &empty_open,
        win_by_hc_id: &empty_wins,
        hc_listing: Some(&listing),
        session_tabs: HashMap::new(),
        error: String::new(),
        status_since_by_addr: Some(tr.status_since_map()),
        seen_watermarks: Some(tr.seen_watermarks()),
        hidden_sessions: &empty_hidden,
        show_hidden: false,
    });
    let entry = snap
        .entries
        .iter()
        .find(|e| e.section == "osc" && e.hc_id == "vps/t1")
        .expect("remote osc entry");
    assert_eq!(entry.state, "blocked");
    assert!(
        entry.unseen,
        "Hub snapshot must show unseen dot on remote rerun"
    );
}

#[test]
fn remote_pane_with_poisoned_future_seen_watermark_recovers_on_rerun_and_resync() {
    use crate::daemon::snapshot::{SnapshotInputs, build_status_snapshot};

    let mut tr = EventTracker::default();
    let now = Instant::now();
    // Seed remote terminal whose `herdr.seen` was previously poisoned by a faster local clock
    // (1_305_000) while the remote host clock is at 1_000_000.
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 10,
            "terminals": [{
                "address": "vps/t1",
                "state": "live",
                "pid": 42,
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "Old prompt"},
                "status_ms": 1_000_000,
                "labels": {"kitty_session": "dev", "herdr.seen": "1305000"}
            }]
        }
    });
    tr.handle_message_at(&sub, false, now, 1_306_000);
    assert_eq!(tr.unseen_attention_count(), 0);

    // Live rerun: working -> blocked with remote status_ms still behind poisoned watermark.
    tr.handle_message_at(
        &ev_msg(
            11,
            "status",
            "vps/t1",
            json!({"status": {"state": "working", "app": "opencode"}, "status_ms": 1_000_010}),
        ),
        false,
        now,
        1_306_010,
    );
    let rerun = tr.handle_message_at(
        &ev_msg(
            12,
            "status",
            "vps/t1",
            json!({"status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "New prompt"}, "status_ms": 1_000_015}),
        ),
        false,
        now,
        1_306_015,
    );
    assert!(rerun.iter().any(|a| matches!(
        a,
        EventAction::Attention(ev) if ev.addr == "vps/t1" && ev.msg == "New prompt"
    )));
    assert_eq!(tr.status_since_map().get("vps/t1"), Some(&1_305_001));
    assert_eq!(tr.unseen_attention_count(), 1);

    // A missed resync carrying the lagging wire status_ms must preserve the bumped unseen state.
    let missed = json!({
        "jsonrpc": "2.0",
        "method": "missed",
        "params": {
            "seq": 15,
            "terminals": [{
                "address": "vps/t1",
                "state": "live",
                "pid": 42,
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "New prompt"},
                "status_ms": 1_000_015,
                "labels": {"kitty_session": "dev", "herdr.seen": "1305000"}
            }]
        }
    });
    tr.handle_message_at(&missed, false, now, 1_306_020);
    assert_eq!(tr.unseen_attention_count(), 1);

    let listing = tr.live_listing();
    let empty_open = HashSet::new();
    let empty_wins = HashMap::new();
    let empty_hidden = HashSet::new();
    let snap = build_status_snapshot(SnapshotInputs {
        open_sessions: &empty_open,
        win_by_hc_id: &empty_wins,
        hc_listing: Some(&listing),
        session_tabs: HashMap::new(),
        error: String::new(),
        status_since_by_addr: Some(tr.status_since_map()),
        seen_watermarks: Some(tr.seen_watermarks()),
        hidden_sessions: &empty_hidden,
        show_hidden: false,
    });
    let entry = snap
        .entries
        .iter()
        .find(|e| e.section == "osc" && e.hc_id == "vps/t1")
        .expect("remote osc entry");
    assert!(entry.unseen);

    // Mark seen, then verify reverse skew (remote clock ahead of local now_ms) on same-state
    // `blocked -> blocked` prompt change still advances past watermark and fires Attention.
    assert_eq!(tr.mark_seen_at("vps/t1", 1_306_030), Some(1_305_001));
    assert_eq!(tr.unseen_attention_count(), 0);
    let same_state_skew = tr.handle_message_at(
        &ev_msg(
            16,
            "status",
            "vps/t1",
            json!({"status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "Second queued prompt"}, "status_ms": 1_000_015}),
        ),
        false,
        now,
        1_200_000, // local now_ms behind watermark 1_305_001
    );
    assert!(same_state_skew.iter().any(|a| matches!(
        a,
        EventAction::Attention(ev) if ev.addr == "vps/t1" && ev.msg == "Second queued prompt"
    )));
    assert_eq!(tr.status_since_map().get("vps/t1"), Some(&1_305_002));
    assert_eq!(tr.unseen_attention_count(), 1);
}

#[test]
fn opencode_second_blocked_session_fires_attention_without_double_firing_single_session() {
    let mut tr = EventTracker::default();
    let now = Instant::now();
    let sub = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "seq": 1,
            "terminals": [{
                "address": "vps/t1",
                "state": "live",
                "pid": 42,
                "labels": {"kitty_session": "dev"}
            }]
        }
    });
    tr.handle_message_at(&sub, false, now, 10_000);

    // Session 1 blocks: root report then child report.
    let root1 = tr.handle_message_at(
        &ev_msg(
            2,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S1", "msg": "Allow ls"},
                "records": {
                    "ses_1": {"state": "working", "app": "opencode", "title": "S1"},
                    "ses_2": {"state": "working", "app": "opencode", "title": "S2"}
                },
                "status_ms": 10_100
            }),
        ),
        false,
        now,
        10_100,
    );
    assert_eq!(
        root1
            .iter()
            .filter(|a| matches!(a, EventAction::Attention(_)))
            .count(),
        1
    );
    let child1 = tr.handle_message_at(
        &ev_msg(
            3,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S1", "msg": "Allow ls"},
                "records": {
                    "ses_1": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S1", "msg": "Allow ls"},
                    "ses_2": {"state": "working", "app": "opencode", "title": "S2"}
                },
                "status_ms": 10_100
            }),
        ),
        false,
        now,
        10_101,
    );
    assert_eq!(
        child1
            .iter()
            .filter(|a| matches!(a, EventAction::Attention(_)))
            .count(),
        0,
        "single-session child report matching root must not double-fire"
    );

    // Session 2 also blocks while Session 1 is still blocked (root word stays `blocked`,
    // so herdr-core keeps `status_ms` unchanged at 10_100).
    let root2 = tr.handle_message_at(
        &ev_msg(
            4,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "2 sessions need input"},
                "records": {
                    "ses_1": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S1", "msg": "Allow ls"},
                    "ses_2": {"state": "working", "app": "opencode", "title": "S2"}
                },
                "status_ms": 10_100
            }),
        ),
        false,
        now,
        10_200,
    );
    assert_eq!(
        root2
            .iter()
            .filter(|a| matches!(a, EventAction::Attention(_)))
            .count(),
        0
    );
    let child2 = tr.handle_message_at(
        &ev_msg(
            5,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "msg": "2 sessions need input"},
                "records": {
                    "ses_1": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S1", "msg": "Allow ls"},
                    "ses_2": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S2", "msg": "Allow rm"}
                },
                "status_ms": 10_100
            }),
        ),
        false,
        now,
        10_201,
    );
    assert!(child2.iter().any(|a| matches!(
        a,
        EventAction::Attention(ev) if ev.addr == "vps/t1" && ev.msg == "2 sessions need input"
    )));

    // Clearing Session 1 (leaving Session 2 blocked) must NOT spuriously re-fire Attention.
    let cleared1 = tr.handle_message_at(
        &ev_msg(
            6,
            "status",
            "vps/t1",
            json!({
                "status": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S2", "msg": "Allow rm"},
                "records": {
                    "ses_2": {"state": "blocked", "kind": "permission", "app": "opencode", "title": "S2", "msg": "Allow rm"}
                },
                "status_ms": 10_100
            }),
        ),
        false,
        now,
        10_300,
    );
    assert!(
        !cleared1
            .iter()
            .any(|a| matches!(a, EventAction::Attention(_))),
        "removing a blocked session while another stays blocked must not re-fire"
    );
}
