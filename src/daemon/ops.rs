use super::{
    BossRequest, STARTUP_REMOTE_DOC_TIMEOUT, Shared, enqueue_snapshot_change, extract_machines,
    notify_ui_dirty, refresh_machines_now,
};
use crate::daemon::events::now_epoch_ms;
use crate::daemon::get::{GetFileParams, get_file, stat_remote};
use crate::daemon::plan::{
    DEFAULT_ENABLED_LAYOUTS, DEFAULT_LAYOUT, build_session_plan, classify_startup_plan,
    collect_startup_candidates, pick_host_replacement, pick_new_session_name,
    rank_best_startup_candidate, single_created_session_plan,
};
use crate::daemon::put::put_files;
use crate::daemon::snapshot::{
    OpenWinInfo, SnapshotInputs, build_status_snapshot, build_status_snapshot_preindexed,
    tab_info_from_snap,
};
use crate::daemon::store::{
    SESSIONS_DOC, extract_hidden_sessions, is_machine_connected_or_unlisted,
    is_session_entry_hidden, listing_machine_states, listing_terms_by_addr, parse_sessions_doc,
    qualify_all_snapshots, rewrite_snapshot_addresses, session_addresses, term_cwd,
    term_is_live_with_pid, term_is_lost, term_is_restorable, term_session_name,
};
use crate::daemon::terminal::TerminalRun;
use crate::daemon::transport::{DEFAULT_CALL_TIMEOUT, RpcError};
use crate::protocol::{
    StatusSnapshot, TabInfo, addr_machine, term_window_titles, term_window_titles_with_argv,
};
use crate::session::{display_session, split_session_display, validate_session_name};
use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tokio::time::timeout;

async fn op_terminal_rm(shared: &Shared, terminal: &str) -> Result<Value, RpcError> {
    match shared
        .rpc("terminal.rm", json!({"terminal": terminal}))
        .await
    {
        Ok(_) => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "not_found" => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "live" => Ok(Value::Null),
        Err(err) => Err(err),
    }
}

async fn op_terminal_kill(shared: &Shared, terminal: &str) -> Result<Value, RpcError> {
    match shared
        .rpc("terminal.kill", json!({"terminal": terminal}))
        .await
    {
        Ok(val) if val.get("state").and_then(Value::as_str) == Some("finished") => {
            op_terminal_rm(shared, terminal).await
        }
        Ok(_) => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "not_found" => {
            shared.events.borrow_mut().apply_local_removed(terminal);
            Ok(Value::Null)
        }
        Err(err) if err.class == "rpc" && err.kind == "finished" => {
            op_terminal_rm(shared, terminal).await
        }
        Err(err) => Err(err),
    }
}

async fn op_terminal_kill_many(shared: &Shared, terminals: &[String]) -> Result<Value, RpcError> {
    let mut seen = HashSet::new();
    let unique: Vec<&str> = terminals
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect();
    if unique.is_empty() {
        return Ok(Value::Null);
    }
    let results = join_all(
        unique
            .into_iter()
            .map(|addr| op_terminal_kill(shared, addr)),
    )
    .await;
    for res in results {
        res?;
    }
    Ok(Value::Null)
}

fn tab_snapshot(addresses: &[&str]) -> Value {
    let windows: Vec<_> = addresses
        .iter()
        .map(|addr| json!({"hc_id": addr, "kitty_window_id": 0}))
        .collect();
    json!({
        "title": "",
        "layout": DEFAULT_LAYOUT,
        "enabled_layouts": DEFAULT_ENABLED_LAYOUTS,
        "layout_state": null,
        "active_hc_id": addresses.first(),
        "windows": windows,
    })
}

fn save_detached_tabs(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    tabs: &[Value],
    reset_hidden: bool,
) {
    let mut snapshot = json!({
        "active_tab_index": tabs.len().saturating_sub(1),
        "tabs": tabs,
        "updated_ms": now_epoch_ms(),
    });
    if reset_hidden && let Some(obj) = snapshot.as_object_mut() {
        obj.insert("hidden".to_owned(), Value::Bool(false));
    }
    enqueue_snapshot_change(shared, machine, name, Some((&snapshot, true)), None);
    if reset_hidden && let Some(obj) = snapshot.as_object_mut() {
        obj.remove("hidden");
    }
    shared
        .detached_cache
        .borrow_mut()
        .upsert(machine, name, snapshot, Instant::now());
}

async fn op_create_session(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let clean = validate_session_name(name).map_err(RpcError::value)?;
    let disp = display_session(machine, &clean);
    if open_sessions.iter().any(|s| s == &disp) {
        return Err(RpcError::value(format!("Session {disp:?} already exists.")));
    }
    let listing = current_listing(shared).await?;
    let terms = listing_terms_by_addr(Some(&listing));
    let has_existing = terms.iter().any(|(addr, info)| {
        addr_machine(addr) == machine
            && term_is_restorable(info)
            && term_session_name(addr, &terms).as_deref() == Some(clean.as_str())
    });
    if has_existing {
        return Err(RpcError::value(format!("Session {disp:?} already exists.")));
    }

    let created = shared
        .run_terminal(
            TerminalRun::shell(machine, &clean, None),
            DEFAULT_CALL_TIMEOUT,
        )
        .await?;
    let addr = created["address"].as_str().unwrap_or_default();
    save_detached_tabs(shared, machine, &clean, &[tab_snapshot(&[addr])], true);
    Ok(json!({ "address": addr }))
}

async fn op_spawn_detached_tab(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    cwd: Option<&str>,
) -> Result<Value, RpcError> {
    let created = shared
        .run_terminal(TerminalRun::shell(machine, name, cwd), DEFAULT_CALL_TIMEOUT)
        .await?;
    let addr = created["address"].as_str().unwrap_or_default();

    let cached_snap = shared
        .detached_cache
        .borrow()
        .get(machine, Instant::now())
        .and_then(|m| m.get(name))
        .cloned()
        .or_else(|| {
            shared
                .mirror
                .borrow()
                .cached_sessions(machine)
                .and_then(|s| s.get(name))
                .map(|v| rewrite_snapshot_addresses(v, machine, true))
        });
    let existing = match cached_snap {
        Some(v) => v,
        None => op_store_get(shared, machine, name)
            .await
            .unwrap_or(Value::Null),
    };
    let mut tabs: Vec<Value> = existing
        .get("tabs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if tabs.is_empty()
        && let Ok(listing) = current_listing(shared).await
    {
        let terms = listing_terms_by_addr(Some(&listing));
        let mut prior: Vec<&str> = terms
            .iter()
            .filter(|(a, info)| {
                a.as_str() != addr
                    && addr_machine(a) == machine
                    && term_is_restorable(info)
                    && term_session_name(a, &terms).as_deref() == Some(name)
            })
            .map(|(a, _)| a.as_str())
            .collect();
        prior.sort_unstable();
        if !prior.is_empty() {
            tabs.push(tab_snapshot(&prior));
        }
    }
    tabs.push(tab_snapshot(&[addr]));
    save_detached_tabs(shared, machine, name, &tabs, false);
    Ok(json!({ "address": addr }))
}

async fn fetch_sessions_doc(
    shared: &Shared,
    machine: Option<&str>,
) -> Result<Map<String, Value>, RpcError> {
    if !shared.mirror.borrow().is_busy(machine)
        && let Some(cached) = shared.mirror.borrow().cached_sessions(machine).cloned()
    {
        return Ok(cached);
    }
    let gen_before = shared.mirror.borrow().invalidation_gen(machine);
    let doc = shared
        .rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}))
        .await?;
    let (sessions, version) = parse_sessions_doc(&doc);
    if !shared.mirror.borrow().is_busy(machine) {
        shared
            .mirror
            .borrow_mut()
            .set_cached_doc(machine, sessions.clone(), version, gen_before);
    }
    Ok(sessions)
}

async fn op_store_get(
    shared: &Shared,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let sessions = fetch_sessions_doc(shared, machine).await?;
    Ok(sessions
        .get(name)
        .map(|s| rewrite_snapshot_addresses(s, machine, true))
        .unwrap_or(Value::Null))
}

async fn op_store_drop_sync(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let (tx, rx) = oneshot::channel();
    enqueue_snapshot_change(shared, machine, name, None, Some(tx));
    rx.await
        .unwrap_or_else(|_| Err(RpcError::connection("mirror flush cancelled")))
}

async fn current_listing(shared: &Rc<Shared>) -> Result<Value, RpcError> {
    if shared.events.borrow().is_seeded() {
        if !shared.events.borrow().machines_loaded() {
            refresh_machines_now(shared).await;
        }
        return Ok(shared.events.borrow().live_listing());
    }
    shared.rpc("terminal.list", json!({"all": true})).await
}

async fn op_store_rename(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    old_name: &str,
    new_name: &str,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let clean_new = validate_session_name(new_name).map_err(RpcError::value)?;
    if clean_new == old_name {
        return Ok(Value::String(clean_new));
    }
    let new_disp = display_session(machine, &clean_new);
    if open_sessions.iter().any(|s| s == &new_disp) {
        return Err(RpcError::value(format!(
            "Session {new_disp:?} already exists."
        )));
    }

    let listing = current_listing(shared).await?;
    let terms = listing_terms_by_addr(Some(&listing));
    if !session_addresses(machine, &clean_new, &terms).is_empty() {
        return Err(RpcError::value(format!(
            "Session {new_disp:?} already exists."
        )));
    }
    let addrs = session_addresses(machine, old_name, &terms);

    let doc_fut = shared.cas_update_sessions_doc(machine, false, |mut sessions| {
        if let Some(moved) = sessions.remove(old_name) {
            sessions.insert(clean_new.clone(), moved);
            (sessions, true, true)
        } else {
            (sessions, false, false)
        }
    });
    let label_futs = join_all(
        addrs
            .iter()
            .map(|addr| shared.set_terminal_session(addr, &clean_new)),
    );

    let (doc_res, label_results) = tokio::join!(doc_fut, label_futs);
    doc_res?;
    for res in label_results {
        res?;
    }
    notify_ui_dirty(shared, true);
    Ok(Value::String(clean_new))
}

async fn op_store_delete(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let (snap_res, listing_res) =
        tokio::join!(op_store_get(shared, machine, name), current_listing(shared));
    let snap = snap_res?;
    let listing = listing_res?;
    let terms = listing_terms_by_addr(Some(&listing));

    let mut handled = HashSet::new();
    let mut to_remove: Vec<(String, bool)> = Vec::new();
    for addr in session_addresses(machine, name, &terms) {
        let is_live = terms
            .get(&addr)
            .and_then(|t| t.get("state"))
            .and_then(Value::as_str)
            == Some("live");
        to_remove.push((addr.clone(), is_live));
        handled.insert(addr);
    }
    if let Some(tabs) = snap.get("tabs").and_then(Value::as_array) {
        for tab in tabs {
            if let Some(wins) = tab.get("windows").and_then(Value::as_array) {
                for w in wins {
                    if let Some(hc) = w
                        .get("hc_id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        && handled.insert(hc.to_owned())
                    {
                        to_remove.push((hc.to_owned(), false));
                    }
                }
            }
        }
    }

    let remove_futs = join_all(to_remove.iter().map(|(addr, is_live)| async move {
        if *is_live {
            op_terminal_kill(shared, addr).await
        } else {
            op_terminal_rm(shared, addr).await
        }
    }));
    let drop_fut = op_store_drop_sync(shared, machine, name);
    let (remove_results, drop_res) = tokio::join!(remove_futs, drop_fut);
    for res in remove_results {
        res?;
    }
    drop_res?;
    notify_ui_dirty(shared, true);
    Ok(Value::Null)
}

async fn fetch_qualified_snaps_with_cap(
    shared: &Shared,
    machine: Option<String>,
    remote_cap: Option<Duration>,
) -> (Option<String>, HashMap<String, Value>) {
    if !shared.mirror.borrow().is_busy(machine.as_deref())
        && let Some(sessions) = shared.mirror.borrow().cached_sessions(machine.as_deref())
    {
        return (
            machine.clone(),
            qualify_all_snapshots(sessions, machine.as_deref()),
        );
    }
    if let Some(snaps) = shared
        .detached_cache
        .borrow()
        .get(machine.as_deref(), Instant::now())
        .cloned()
    {
        return (machine, snaps);
    }
    let gen_before = shared.mirror.borrow().invalidation_gen(machine.as_deref());
    let rpc_fut = shared.rpc("doc.get", json!({"name": SESSIONS_DOC, "on": machine}));
    let fetched = match (machine.as_ref(), remote_cap) {
        (Some(_), Some(cap)) => match timeout(cap, rpc_fut).await {
            Ok(res) => res,
            Err(_) => Err(RpcError::timeout("remote doc.get startup cap exceeded")),
        },
        _ => rpc_fut.await,
    };
    let snaps = match fetched {
        Ok(doc_val) => {
            let (sessions, version) = parse_sessions_doc(&doc_val);
            let mut qualified = qualify_all_snapshots(&sessions, machine.as_deref());
            let mut mirror = shared.mirror.borrow_mut();
            if !mirror.is_busy(machine.as_deref()) {
                mirror.set_cached_doc(machine.as_deref(), sessions, version, gen_before);
            } else {
                mirror.apply_pending_to_qualified(machine.as_deref(), &mut qualified);
            }
            drop(mirror);
            shared.detached_cache.borrow_mut().put(
                machine.as_deref(),
                qualified.clone(),
                Instant::now(),
            );
            qualified
        }
        Err(_) => shared
            .detached_cache
            .borrow()
            .get_stale(machine.as_deref())
            .cloned()
            .unwrap_or_default(),
    };
    (machine, snaps)
}

async fn op_lookup_machine(shared: &Rc<Shared>, name: &str) -> Result<Value, RpcError> {
    if name.is_empty() {
        return Ok(Value::Null);
    }
    if !shared.events.borrow().machines_loaded() {
        refresh_machines_now(shared).await;
    }
    Ok(shared
        .events
        .borrow()
        .machine(name)
        .cloned()
        .unwrap_or(Value::Null))
}

async fn op_terminal_info(
    shared: &Shared,
    addr: &str,
    fallback_title: &str,
) -> Result<Value, RpcError> {
    if addr.is_empty() {
        return Ok(Value::Null);
    }
    let term = if let Some(t) = shared.events.borrow().terminal(addr).cloned() {
        Some(t)
    } else {
        shared
            .transport
            .call(
                "terminal.get",
                json!({"terminal": addr}),
                Duration::from_secs(2),
            )
            .await
            .ok()
    };
    let Some(t) = term else {
        return Ok(Value::Null);
    };
    let (default_title, initial_title) = term_window_titles(Some(&t), fallback_title);
    Ok(json!({
        "cwd": term_cwd(&t),
        "default_title": default_title,
        "initial_title": initial_title,
    }))
}

async fn op_is_stream_loss(
    shared: &Shared,
    machine: Option<&str>,
    addr: &str,
) -> Result<Value, RpcError> {
    if let Some(ans) = shared
        .events
        .borrow_mut()
        .is_stream_loss(machine, addr, Instant::now())
    {
        return Ok(Value::Bool(ans));
    }
    if let Some(m) = machine {
        return match shared.rpc("terminal.list", json!({"all": true})).await {
            Ok(listing) => {
                let machines = listing_machine_states(Some(&listing));
                if machines.get(m).map(String::as_str) != Some("connected") {
                    return Ok(Value::Bool(true));
                }
                let terms = listing_terms_by_addr(Some(&listing));
                Ok(Value::Bool(
                    terms.get(addr).is_some_and(|t| term_is_lost(t)),
                ))
            }
            Err(_) => Ok(Value::Bool(true)),
        };
    }
    match shared
        .transport
        .call(
            "terminal.get",
            json!({"terminal": addr}),
            Duration::from_secs(2),
        )
        .await
    {
        Ok(term) => Ok(Value::Bool(term_is_lost(&term))),
        Err(err) if err.class == "rpc" => Ok(Value::Bool(false)),
        Err(_) => Ok(Value::Bool(true)),
    }
}

async fn op_pick_new_session_key(
    shared: &Shared,
    machine: Option<&str>,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let listing = if shared.events.borrow().is_seeded() {
        Some(shared.events.borrow().live_listing())
    } else {
        shared.rpc("terminal.list", json!({"all": true})).await.ok()
    };
    let terms = listing_terms_by_addr(listing.as_ref());
    let name = pick_new_session_name(machine, open_sessions, &terms);
    let disp = display_session(machine, &name);
    Ok(json!({
        "machine": machine,
        "name": name,
        "session": disp,
    }))
}

async fn op_set_session_hidden(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
    hidden: bool,
) -> Result<Value, RpcError> {
    let clean = validate_session_name(name).map_err(RpcError::value)?;
    shared
        .cas_update_sessions_doc(machine, false, |mut sessions| {
            if hidden {
                match sessions.get_mut(&clean) {
                    Some(val) if is_session_entry_hidden(val) => (sessions, false, ()),
                    Some(val) => {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("hidden".to_owned(), Value::Bool(true));
                        } else {
                            *val = json!({"hidden": true});
                        }
                        (sessions, true, ())
                    }
                    None => {
                        sessions.insert(clean.clone(), json!({"hidden": true}));
                        (sessions, true, ())
                    }
                }
            } else {
                match sessions.get_mut(&clean) {
                    Some(val) if is_session_entry_hidden(val) => {
                        let drop_stub = if let Some(obj) = val.as_object_mut() {
                            obj.remove("hidden");
                            !obj.contains_key("tabs")
                        } else {
                            true
                        };
                        if drop_stub {
                            sessions.remove(&clean);
                        }
                        (sessions, true, ())
                    }
                    _ => (sessions, false, ()),
                }
            }
        })
        .await?;
    notify_ui_dirty(shared, true);
    Ok(Value::Bool(hidden))
}

fn cached_or_snap_hidden_for_machine(
    shared: &Shared,
    machine: Option<&str>,
    snaps: Option<&HashMap<String, Value>>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(doc) = shared.mirror.borrow().cached_sessions(machine) {
        out.extend(extract_hidden_sessions(doc, machine));
    }
    if let Some(snaps) = snaps {
        let norm_m = machine.filter(|m| !m.is_empty());
        for (name, snap) in snaps {
            if is_session_entry_hidden(snap) {
                out.insert(display_session(norm_m, name));
            }
        }
    }
    out
}

async fn op_plan_host_replacement(
    shared: &Rc<Shared>,
    closing_session: Option<&str>,
    open_sessions: &[String],
) -> Result<Value, RpcError> {
    let listing = current_listing(shared).await?;
    let terms_by_addr = listing_terms_by_addr(Some(&listing));
    let machine_states = listing_machine_states(Some(&listing));
    let mut machines: HashSet<Option<String>> = HashSet::new();
    for (addr, info) in &terms_by_addr {
        if !term_is_restorable(info) {
            continue;
        }
        let m = addr_machine(addr);
        if is_machine_connected_or_unlisted(&machine_states, m) {
            machines.insert(m.map(str::to_owned));
        }
    }
    let fetched = join_all(machines.into_iter().map(|m| async move {
        let _ = fetch_qualified_snaps_with_cap(shared, m.clone(), Some(STARTUP_REMOTE_DOC_TIMEOUT))
            .await;
        cached_or_snap_hidden_for_machine(shared, m.as_deref(), None)
    }))
    .await;
    let mut hidden_sessions = HashSet::new();
    for set in fetched {
        hidden_sessions.extend(set);
    }
    let picked = pick_host_replacement(closing_session, open_sessions, &listing, &hidden_sessions);
    Ok(json!({"session": picked}))
}

async fn op_plan_open_session(
    shared: &Rc<Shared>,
    machine: Option<&str>,
    name: &str,
) -> Result<Value, RpcError> {
    let (listing_res, doc_res) =
        tokio::join!(current_listing(shared), fetch_sessions_doc(shared, machine));
    let listing = listing_res?;
    let sessions_doc = doc_res.unwrap_or_default();
    let snapshot = sessions_doc
        .get(name)
        .map(|s| rewrite_snapshot_addresses(s, machine, true));
    let terms = listing_terms_by_addr(Some(&listing));
    let plan = build_session_plan(machine, name, snapshot.as_ref(), &terms);
    if plan.pane_count > 0 {
        return Ok(serde_json::to_value(plan).unwrap_or(Value::Null));
    }
    let created = shared
        .run_terminal(
            TerminalRun::shell(machine, name, None),
            DEFAULT_CALL_TIMEOUT,
        )
        .await?;
    notify_ui_dirty(shared, true);
    let plan = single_created_session_plan(machine, name, &created);
    Ok(serde_json::to_value(plan).unwrap_or(Value::Null))
}

async fn op_claim_startup(shared: &Rc<Shared>) -> Result<Value, RpcError> {
    let listing = match current_listing(shared).await {
        Ok(l) => l,
        Err(_) => return Ok(Value::Null),
    };
    if !shared.events.borrow().machines_loaded() {
        let machines = extract_machines(&listing);
        if !machines.is_empty() {
            shared.mirror.borrow_mut().observe_machines(&machines);
            shared.events.borrow_mut().set_machines(machines);
        }
    }
    let candidates = collect_startup_candidates(&listing);
    if candidates.is_empty() {
        return Ok(Value::Null);
    }
    let unique_machines: Vec<Option<String>> = candidates
        .keys()
        .map(|k| k.machine.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let fetched = join_all(
        unique_machines
            .into_iter()
            .map(|m| fetch_qualified_snaps_with_cap(shared, m, Some(STARTUP_REMOTE_DOC_TIMEOUT))),
    )
    .await;
    let snaps_by_machine: HashMap<Option<String>, HashMap<String, Value>> =
        fetched.into_iter().collect();
    let mut hidden_sessions = HashSet::new();
    for (m, snaps) in &snaps_by_machine {
        hidden_sessions.extend(cached_or_snap_hidden_for_machine(
            shared,
            m.as_deref(),
            Some(snaps),
        ));
    }
    let Some(best) = rank_best_startup_candidate(&candidates, &snaps_by_machine, &hidden_sessions)
    else {
        return Ok(Value::Null);
    };
    let best_snap = snaps_by_machine
        .get(&best.machine)
        .and_then(|m| m.get(&best.name));
    let terms = listing_terms_by_addr(Some(&listing));
    let plan = build_session_plan(best.machine.as_deref(), &best.name, best_snap, &terms);
    match classify_startup_plan(plan) {
        Some(claim) => Ok(serde_json::to_value(claim).unwrap_or(Value::Null)),
        None => Ok(Value::Null),
    }
}

pub(super) async fn build_hub_snapshot(
    shared: &Rc<Shared>,
    open_sessions: HashSet<String>,
    win_by_hc_id: HashMap<String, OpenWinInfo>,
    open_snaps: HashMap<String, Value>,
) -> StatusSnapshot {
    let show_hidden = shared.show_hidden.get();
    let is_seeded = shared.events.borrow().is_seeded();
    if is_seeded && !shared.events.borrow().machines_loaded() {
        refresh_machines_now(shared).await;
    }

    let fallback_listing = if shared.events.borrow().is_seeded() {
        None
    } else {
        match shared.rpc("terminal.list", json!({"all": true})).await {
            Ok(l) => Some(l),
            Err(err) => {
                let err_str = format!("hc: {}", err.display_message());
                let session_tabs = build_session_tabs(&open_snaps, None);
                let empty_hidden = HashSet::new();
                return build_status_snapshot(SnapshotInputs {
                    open_sessions: &open_sessions,
                    win_by_hc_id: &win_by_hc_id,
                    hc_listing: None,
                    session_tabs,
                    error: err_str,
                    status_since_by_addr: None,
                    seen_watermarks: None,
                    hidden_sessions: &empty_hidden,
                    show_hidden,
                });
            }
        }
    };

    let doc_machines = {
        let ev = shared.events.borrow();
        let seeded_view = fallback_listing
            .is_none()
            .then(|| ev.snapshot_terms_and_machines());
        let terms_by_addr: HashMap<String, &Value> = match (&seeded_view, &fallback_listing) {
            (Some((cow_terms, _)), _) => cow_terms
                .iter()
                .map(|(k, v)| (k.clone(), v.as_ref()))
                .collect(),
            (None, listing) => listing_terms_by_addr(listing.as_ref()),
        };
        let fallback_machines;
        let machine_states: &HashMap<String, String> = match (&seeded_view, &fallback_listing) {
            (Some((_, ms)), _) => ms,
            (None, listing) => {
                fallback_machines = listing_machine_states(listing.as_ref());
                &fallback_machines
            }
        };

        let mut doc_machines: Vec<Option<String>> = Vec::new();
        let mut seen_m: HashSet<Option<String>> = HashSet::new();
        let mut note_machine = |m: Option<String>| {
            if seen_m.insert(m.clone())
                && is_machine_connected_or_unlisted(machine_states, m.as_deref())
            {
                doc_machines.push(m);
            }
        };
        for s in &open_sessions {
            let (m, _) = split_session_display(s);
            note_machine(m.map(str::to_owned));
        }
        for (addr, info) in &terms_by_addr {
            if !term_is_restorable(info) {
                continue;
            }
            if term_session_name(addr, &terms_by_addr).is_some() {
                note_machine(addr_machine(addr).map(str::to_owned));
            }
        }
        doc_machines
    };

    let mut all_snaps = open_snaps;
    let mut hidden_sessions = HashSet::new();
    let fetched = join_all(
        doc_machines
            .into_iter()
            .map(|m| fetch_qualified_snaps_with_cap(shared, m, None)),
    )
    .await;
    for (m, snaps) in fetched {
        hidden_sessions.extend(cached_or_snap_hidden_for_machine(
            shared,
            m.as_deref(),
            Some(&snaps),
        ));
        for (name, snap) in snaps {
            let disp = display_session(m.as_deref(), &name);
            all_snaps.entry(disp).or_insert(snap);
        }
    }

    let ev = shared.events.borrow();
    let seeded_view = if ev.is_seeded() {
        Some(ev.snapshot_terms_and_machines())
    } else {
        None
    };
    let terms_by_addr: HashMap<String, &Value> = match (&seeded_view, &fallback_listing) {
        (Some((cow_terms, _)), _) => cow_terms
            .iter()
            .map(|(k, v)| (k.clone(), v.as_ref()))
            .collect(),
        (None, listing) => listing_terms_by_addr(listing.as_ref()),
    };
    let fallback_machines;
    let machine_states: &HashMap<String, String> = match (&seeded_view, &fallback_listing) {
        (Some((_, ms)), _) => ms,
        (None, listing) => {
            fallback_machines = listing_machine_states(listing.as_ref());
            &fallback_machines
        }
    };
    let restorable: HashSet<String> = terms_by_addr
        .iter()
        .filter(|(_, info)| term_is_restorable(info))
        .map(|(addr, _)| addr.clone())
        .collect();
    let session_tabs = build_session_tabs(&all_snaps, Some(&restorable));
    build_status_snapshot_preindexed(
        SnapshotInputs {
            open_sessions: &open_sessions,
            win_by_hc_id: &win_by_hc_id,
            hc_listing: None,
            session_tabs,
            error: String::new(),
            status_since_by_addr: Some(ev.status_since_map()),
            seen_watermarks: Some(ev.seen_watermarks()),
            hidden_sessions: &hidden_sessions,
            show_hidden,
        },
        &terms_by_addr,
        machine_states,
    )
}

fn build_session_tabs(
    all_snaps: &HashMap<String, Value>,
    live_hc_ids: Option<&HashSet<String>>,
) -> HashMap<String, Vec<TabInfo>> {
    let mut out = HashMap::new();
    for (sname, snap) in all_snaps {
        let Some(raw_tabs) = snap.get("tabs").and_then(Value::as_array) else {
            continue;
        };
        let tabs: Vec<TabInfo> = raw_tabs
            .iter()
            .filter_map(|t| tab_info_from_snap(t, live_hc_ids))
            .collect();
        if !tabs.is_empty() {
            out.insert(sname.clone(), tabs);
        }
    }
    out
}

async fn op_terminal_run(shared: &Rc<Shared>, req: &BossRequest) -> Result<Value, RpcError> {
    let machine = req.machine.as_deref();
    let shell = TerminalRun::shell(machine, &req.name, req.cwd.as_deref());
    let run = TerminalRun {
        argv: &req.argv,
        size: req.cols.zip(req.rows),
        keep: req.keep.unwrap_or(shell.keep),
        rm: req.rm.unwrap_or(shell.rm),
        ..shell
    };
    let created = shared.run_terminal(run, req.timeout()).await?;
    notify_ui_dirty(shared, true);

    let address = created["address"].as_str().unwrap_or_default();
    let fallback = if req.session.is_empty() {
        display_session(machine, &req.name)
    } else {
        req.session.clone()
    };
    let fb_argv = if req.fallback_argv.is_empty() {
        &req.argv
    } else {
        &req.fallback_argv
    };
    let (default_title, initial_title) =
        term_window_titles_with_argv(Some(&created), fb_argv, &fallback);
    Ok(json!({
        "address": address,
        "default_title": default_title,
        "initial_title": initial_title,
    }))
}

async fn op_plan_recovery(
    shared: &Rc<Shared>,
    dropped_panes: &HashMap<String, Vec<String>>,
    dropped_sessions: &[String],
) -> Result<Value, RpcError> {
    let has_remote = dropped_panes
        .keys()
        .chain(dropped_sessions.iter())
        .any(|s| split_session_display(s).0.is_some());
    if has_remote {
        refresh_machines_now(shared).await;
    }

    let mut listing = current_listing(shared).await?;
    let machines = listing_machine_states(Some(&listing));
    if shared.events.borrow().is_seeded()
        && let Some(terms) = listing.get_mut("terminals").and_then(Value::as_array_mut)
    {
        for term in terms.iter_mut() {
            let needs_probe = term
                .get("address")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
                .and_then(|addr| {
                    let is_live = term.get("state").and_then(Value::as_str) == Some("live");
                    let missing_pid = term.get("pid").is_none_or(Value::is_null);
                    let m_ok = addr_machine(addr)
                        .is_none_or(|m| machines.get(m).map(String::as_str) == Some("connected"));
                    (is_live && missing_pid && m_ok).then(|| addr.to_owned())
                });
            if let Some(addr) = needs_probe
                && let Ok(fresh) = shared
                    .transport
                    .call(
                        "terminal.get",
                        json!({"terminal": addr}),
                        Duration::from_secs(2),
                    )
                    .await
                && term_is_live_with_pid(&fresh)
            {
                shared.events.borrow_mut().apply_local_created(&fresh);
                *term = fresh;
                if let Some(obj) = term.as_object_mut()
                    && let Some(raw_parent) = obj
                        .get("parent")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                {
                    let norm = shared.events.borrow().normalize_parent(&raw_parent);
                    if norm != raw_parent {
                        obj.insert("parent".to_owned(), Value::String(norm));
                    }
                }
            }
        }
    }

    let all_terms = listing_terms_by_addr(Some(&listing));

    let mut reattach = Vec::new();
    let mut pane_keys: Vec<&String> = dropped_panes.keys().collect();
    pane_keys.sort();
    for sess_disp in pane_keys {
        let (machine, _) = split_session_display(sess_disp);
        if machine.is_some_and(|m| machines.get(m).map(String::as_str) != Some("connected")) {
            continue;
        }
        if let Some(addrs) = dropped_panes.get(sess_disp) {
            for addr in addrs {
                if let Some(&info) = all_terms.get(addr.as_str())
                    && term_is_live_with_pid(info)
                {
                    let (default_title, initial_title) = term_window_titles(Some(info), sess_disp);
                    reattach.push(json!({
                        "session": sess_disp,
                        "addr": addr,
                        "default_title": default_title,
                        "initial_title": initial_title,
                    }));
                }
            }
        }
    }

    let mut reopen_sessions = Vec::new();
    for sess_disp in dropped_sessions {
        let (machine, name) = split_session_display(sess_disp);
        if machine.is_some_and(|m| machines.get(m).map(String::as_str) != Some("connected")) {
            continue;
        }
        let has_live = all_terms.iter().any(|(addr, info)| {
            addr_machine(addr) == machine
                && term_is_live_with_pid(info)
                && term_session_name(addr, &all_terms).as_deref() == Some(name)
        });
        if has_live {
            reopen_sessions.push(sess_disp.clone());
        }
    }

    Ok(json!({
        "reattach": reattach,
        "reopen_sessions": reopen_sessions,
    }))
}

pub(super) async fn execute_op(shared: Rc<Shared>, req: BossRequest) -> Result<Value, RpcError> {
    match req.op.as_str() {
        "set_terminal_session" => {
            let name = validate_session_name(&req.name).map_err(RpcError::value)?;
            let result = shared.set_terminal_session(&req.terminal, &name).await?;
            notify_ui_dirty(&shared, true);
            Ok(result)
        }
        "terminal_run" => op_terminal_run(&shared, &req).await,
        "terminal_kill" => {
            let r = op_terminal_kill(&shared, &req.terminal).await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "terminal_kill_many" => {
            let r = op_terminal_kill_many(&shared, &req.terminals).await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "create_session" => {
            let r = op_create_session(
                &shared,
                req.machine.as_deref(),
                &req.name,
                &req.open_sessions,
            )
            .await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "spawn_detached_tab" => {
            let r = op_spawn_detached_tab(
                &shared,
                req.machine.as_deref(),
                &req.name,
                req.cwd.as_deref(),
            )
            .await?;
            notify_ui_dirty(&shared, true);
            Ok(r)
        }
        "lookup_machine" => op_lookup_machine(&shared, &req.name).await,
        "terminal_info" => op_terminal_info(&shared, &req.addr, &req.session).await,
        "is_stream_loss" => op_is_stream_loss(&shared, req.machine.as_deref(), &req.addr).await,
        "pick_new_session_key" => {
            op_pick_new_session_key(&shared, req.machine.as_deref(), &req.open_sessions).await
        }
        "plan_host_replacement" => {
            let closing = if !req.session.is_empty() {
                Some(req.session.as_str())
            } else {
                None
            };
            op_plan_host_replacement(&shared, closing, &req.open_sessions).await
        }
        "plan_open_session" => {
            op_plan_open_session(&shared, req.machine.as_deref(), &req.name).await
        }
        "plan_recovery" => {
            op_plan_recovery(&shared, &req.dropped_panes, &req.dropped_sessions).await
        }
        "claim_startup" => op_claim_startup(&shared).await,
        "store_rename" => {
            op_store_rename(
                &shared,
                req.machine.as_deref(),
                &req.old_name,
                &req.new_name,
                &req.open_sessions,
            )
            .await
        }
        "store_delete" => op_store_delete(&shared, req.machine.as_deref(), &req.name).await,
        "set_session_hidden" => {
            op_set_session_hidden(&shared, req.machine.as_deref(), &req.name, req.hidden).await
        }
        "set_show_hidden" => {
            if shared.show_hidden.replace(req.show_hidden) != req.show_hidden {
                notify_ui_dirty(&shared, false);
            }
            Ok(Value::Bool(req.show_hidden))
        }
        "put_files" => {
            put_files(
                &shared,
                req.id.unwrap_or(0),
                &req.addr,
                &req.paths,
                req.cwd.as_deref(),
                req.unlink_after,
                req.stage_only,
            )
            .await
        }
        "stat_remote" => {
            stat_remote(&shared, req.machine.as_deref().unwrap_or(""), &req.path).await
        }
        "get_file" => {
            get_file(
                &shared,
                GetFileParams {
                    req_id: req.id.unwrap_or(0),
                    machine: req.machine.as_deref().unwrap_or(""),
                    remote_path: &req.path,
                    dest: &req.dest,
                    open_temp: req.open_temp,
                    expected_kind: req.expected_kind.as_deref(),
                    expected_size: req.expected_size,
                },
            )
            .await
        }
        other => Err(RpcError::value(format!("Unknown daemon op {other:?}"))),
    }
}
