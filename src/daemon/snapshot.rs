use crate::daemon::store::{
    listing_machine_states, listing_terms_by_addr, osc_state_urgency, term_cwd, term_seen_ms,
    term_session_name,
};
use crate::icons::SHELL_WRAPPERS;
use crate::protocol::{
    SplitNode, StatusEntry, StatusSnapshot, TabInfo, addr_machine, hidden_osc_is_attention,
    is_attention_state, path_basename,
};
use crate::session::{display_session, split_session_display};
use crate::theme::short_cwd;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const OSC_STATE_ORDER: [&str; 5] = ["blocked", "error", "done", "working", "idle"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct OpenWinInfo {
    pub window_id: i64,
    #[serde(default)]
    pub tab_title: String,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub session: String,
}

fn osc_urgency(state: &str) -> i32 {
    i32::from(osc_state_urgency(state))
}

fn osc_bucket(urg: i32) -> i32 {
    if urg >= 3 {
        0
    } else if urg == 1 {
        1
    } else {
        2
    }
}

fn session_sort_key(session: &str) -> (i32, String, String) {
    if session.is_empty() {
        return (2, String::new(), String::new());
    }
    let (machine, name) = split_session_display(session);
    match machine {
        Some(m) => (1, m.to_owned(), name.to_owned()),
        None => (0, String::new(), name.to_owned()),
    }
}

fn format_cmd(term: &Value) -> String {
    if let Some(fg) = term.get("foreground").and_then(Value::as_object) {
        if let Some(arr) = fg.get("argv").and_then(Value::as_array)
            && !arr.is_empty()
        {
            let mut parts: Vec<String> = arr
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| x.to_string())
                })
                .collect();
            parts[0] = path_basename(&parts[0]).to_owned();
            return parts.join(" ");
        }
        if let Some(name) = fg.get("name").and_then(Value::as_str)
            && !name.is_empty()
        {
            return name.to_owned();
        }
    }
    if let Some(arr) = term.get("argv").and_then(Value::as_array)
        && !arr.is_empty()
    {
        let mut parts: Vec<String> = arr
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| x.to_string())
            })
            .collect();
        if parts.len() >= 3
            && SHELL_WRAPPERS.contains(&path_basename(&parts[0]))
            && matches!(parts[1].as_str(), "-c" | "-lc")
        {
            return parts[2].clone();
        }
        parts[0] = path_basename(&parts[0]).to_owned();
        return parts.join(" ");
    }
    term.get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn hc_term_osc_records(term: &Value) -> Vec<(String, &serde_json::Map<String, Value>)> {
    let mut records = Vec::new();
    let mut has_root = false;
    if let Some(root) = term.get("status").and_then(Value::as_object)
        && root
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    {
        records.push((String::new(), root));
        has_root = true;
    }
    if let Some(sub) = term.get("records").and_then(Value::as_object) {
        for (rid, rec) in sub {
            if rid.is_empty() && has_root {
                continue;
            }
            if let Some(obj) = rec.as_object()
                && obj
                    .get("state")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            {
                records.push((rid.clone(), obj));
            }
        }
    }
    records
}

fn resolve_app(rid: &str, app_by_id: &HashMap<&str, &str>) -> String {
    let mut cur = rid;
    loop {
        if let Some(&app) = app_by_id.get(cur) {
            return app.to_owned();
        }
        if cur.is_empty() {
            return String::new();
        }
        cur = match cur.rsplit_once('/') {
            Some((parent, _)) => parent,
            None => "",
        };
    }
}

#[derive(Clone, Copy)]
struct OscGroupCtx<'a> {
    key_prefix: &'a str,
    session: &'a str,
    cwd: &'a str,
    window_id: Option<i64>,
    hc_id: &'a str,
    fallback_title: &'a str,
    status_since_ms: u64,
    seen_watermark: u64,
}

fn build_osc_group(
    records: &[(String, &serde_json::Map<String, Value>)],
    ctx: OscGroupCtx<'_>,
) -> (i32, i32, Vec<StatusEntry>) {
    let urg = records
        .iter()
        .map(|(_, r)| osc_urgency(r.get("state").and_then(Value::as_str).unwrap_or("idle")))
        .max()
        .unwrap_or(0);
    let bucket_ord = osc_bucket(urg);

    let mut app_by_id: HashMap<&str, &str> = HashMap::new();
    for (rid, rec) in records {
        if let Some(app) = rec.get("app").and_then(Value::as_str)
            && !app.is_empty()
        {
            app_by_id.insert(rid.as_str(), app);
        }
    }

    let mut entries: Vec<StatusEntry> = records
        .iter()
        .map(|(rid, rec)| {
            let entry_since = rec
                .get("status_ms")
                .and_then(Value::as_u64)
                .filter(|&ms| ms > 0)
                .unwrap_or(ctx.status_since_ms);
            StatusEntry {
                key: format!("osc:{}:{rid}", ctx.key_prefix),
                section: "osc".to_owned(),
                state: rec
                    .get("state")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("idle")
                    .to_owned(),
                kind: rec
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                progress: rec.get("progress").and_then(Value::as_i64),
                app: resolve_app(rid, &app_by_id),
                record_id: rid.clone(),
                title: rec
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                msg: rec
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                session: ctx.session.to_owned(),
                cwd: ctx.cwd.to_owned(),
                window_id: ctx.window_id,
                hc_id: ctx.hc_id.to_owned(),
                status_counts: Vec::new(),
                status_since_ms: entry_since,
                unseen: false,
                hidden: false,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        (!a.record_id.is_empty())
            .cmp(&(!b.record_id.is_empty()))
            .then_with(|| osc_urgency(&b.state).cmp(&osc_urgency(&a.state)))
            .then_with(|| a.record_id.cmp(&b.record_id))
    });

    if entries.len() > 1 && entries[0].record_id.is_empty() {
        let best_urg = osc_urgency(&entries[1].state);
        if best_urg > osc_urgency(&entries[0].state) {
            let best_state = entries[1].state.clone();
            let best_kind = if best_state == "blocked" {
                entries[1].kind.clone()
            } else {
                entries[0].kind.clone()
            };
            entries[0].state = best_state;
            entries[0].kind = best_kind;
        }
    }
    for entry in &mut entries {
        entry.unseen =
            is_attention_state(&entry.state) && entry.status_since_ms > ctx.seen_watermark;
    }
    if !ctx.fallback_title.is_empty()
        && let Some(first) = entries.first_mut()
        && first.app.is_empty()
        && first.title.is_empty()
    {
        first.title = ctx.fallback_title.to_owned();
    }

    (bucket_ord, urg, entries)
}

fn session_cwd(panes: &[StatusEntry]) -> String {
    type CwdRank = (i32, usize, usize);
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut best: HashMap<String, (CwdRank, String)> = HashMap::new();

    for (idx, pane) in panes.iter().enumerate() {
        let short = short_cwd(&pane.cwd, 32, pane.session.contains(':'));
        if short.is_empty() {
            continue;
        }
        *counts.entry(short.clone()).or_insert(0) += 1;
        let rank = (
            if pane.is_open() { 0 } else { 1 },
            pane.cwd.trim_end_matches('/').len(),
            idx,
        );
        match best.get(&short) {
            Some((cur_rank, _)) if rank >= *cur_rank => {}
            _ => {
                best.insert(short, (rank, pane.cwd.clone()));
            }
        }
    }

    counts
        .into_iter()
        .min_by(|(s1, c1), (s2, c2)| c2.cmp(c1).then_with(|| best[s1].0.cmp(&best[s2].0)))
        .map(|(winner, _)| best[&winner].1.clone())
        .unwrap_or_default()
}

fn resolve_term_session(
    addr: &str,
    terms_by_addr: &HashMap<String, &Value>,
    open_info: Option<&OpenWinInfo>,
) -> String {
    if let Some(info) = open_info
        && !info.session.is_empty()
    {
        return info.session.clone();
    }
    if let Some(sess_name) = term_session_name(addr, terms_by_addr) {
        return display_session(addr_machine(addr), &sess_name);
    }
    String::new()
}

fn rewrite_split_node(node: &Value, id_to_hc: &HashMap<i64, String>) -> Option<SplitNode> {
    if let Some(id) = node.as_i64() {
        return id_to_hc.get(&id).cloned().map(SplitNode::Leaf);
    }
    let obj = node.as_object()?;
    let one = obj.get("one").and_then(|v| rewrite_split_node(v, id_to_hc));
    let two = obj.get("two").and_then(|v| rewrite_split_node(v, id_to_hc));
    match (one, two) {
        (None, two) => two,
        (one, None) => one,
        (Some(one), Some(two)) => Some(SplitNode::Branch {
            h: obj
                .get("horizontal")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            bias: obj.get("bias").and_then(Value::as_f64).unwrap_or(0.5),
            one: Box::new(one),
            two: Box::new(two),
        }),
    }
}

pub fn tab_info_from_snap(
    tab_snap: &Value,
    live_hc_ids: Option<&HashSet<String>>,
) -> Option<TabInfo> {
    let raw_windows = tab_snap.get("windows").and_then(Value::as_array)?;
    let windows: Vec<&Value> = raw_windows
        .iter()
        .filter(|w| {
            let Some(hc_id) = w
                .get("hc_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return false;
            };
            live_hc_ids.is_none_or(|live| live.contains(hc_id))
        })
        .collect();
    if windows.is_empty() {
        return None;
    }

    let panes: Vec<String> = windows
        .iter()
        .filter_map(|w| w.get("hc_id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let mut active_hc = tab_snap
        .get("active_hc_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if !panes.contains(&active_hc) {
        active_hc = panes[0].clone();
    }

    let mut splits = None;
    if let Some(lstate) = tab_snap.get("layout_state").and_then(Value::as_object) {
        let pairs = lstate.get("pairs").filter(|v| v.is_object()).or_else(|| {
            lstate
                .get("other_layouts")
                .and_then(|o| o.get("splits"))
                .and_then(|s| s.get("pairs"))
                .filter(|v| v.is_object())
        });
        if let Some(pairs) = pairs {
            let mut wid_to_hc: HashMap<i64, String> = HashMap::new();
            for w in &windows {
                if let Some(wid) = w.get("kitty_window_id").and_then(Value::as_i64)
                    && wid != 0
                    && let Some(hc) = w.get("hc_id").and_then(Value::as_str)
                {
                    wid_to_hc.insert(wid, hc.to_owned());
                }
            }
            let mut id_to_hc = wid_to_hc.clone();
            if let Some(groups) = lstate
                .get("all_windows")
                .and_then(|a| a.get("window_groups"))
                .and_then(Value::as_array)
            {
                for grp in groups {
                    let Some(gid) = grp.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    if let Some(wids) = grp.get("window_ids").and_then(Value::as_array) {
                        for wid in wids.iter().filter_map(Value::as_i64) {
                            if let Some(hc) = wid_to_hc.get(&wid) {
                                id_to_hc.insert(gid, hc.clone());
                                break;
                            }
                        }
                    }
                }
            }
            splits = rewrite_split_node(pairs, &id_to_hc);
        }
    }

    Some(TabInfo {
        panes,
        active_hc_id: active_hc,
        splits,
    })
}

pub struct SnapshotInputs<'a> {
    pub open_sessions: &'a HashSet<String>,
    pub win_by_hc_id: &'a HashMap<String, OpenWinInfo>,
    pub hc_listing: Option<&'a Value>,
    pub session_tabs: HashMap<String, Vec<TabInfo>>,
    pub error: String,
    pub status_since_by_addr: Option<&'a HashMap<String, u64>>,
    pub seen_watermarks: Option<&'a HashMap<String, u64>>,
    pub hidden_sessions: &'a HashSet<String>,
    pub show_hidden: bool,
}

pub fn build_status_snapshot(inputs: SnapshotInputs<'_>) -> StatusSnapshot {
    let SnapshotInputs {
        open_sessions,
        win_by_hc_id,
        hc_listing,
        session_tabs,
        error,
        status_since_by_addr,
        seen_watermarks,
        hidden_sessions,
        show_hidden,
    } = inputs;
    let terms_by_addr = listing_terms_by_addr(hc_listing);

    type SessionSortKey = (i32, String, String);
    type InboxGroup = (i32, i32, SessionSortKey, i32, String, Vec<StatusEntry>);

    let mut session_osc: HashMap<String, HashMap<&'static str, usize>> = HashMap::new();
    let mut inbox_groups: Vec<InboxGroup> = Vec::new();
    let mut session_panes: HashMap<String, Vec<StatusEntry>> = HashMap::new();
    let mut sess_live_counts: HashMap<String, usize> = HashMap::new();

    for (addr, term) in &terms_by_addr {
        if term.get("state").and_then(Value::as_str) != Some("live") {
            continue;
        }
        let cwd = term_cwd(term);
        let open_info = win_by_hc_id.get(addr);
        let session = resolve_term_session(addr, &terms_by_addr, open_info);

        let tab_title = open_info.map(|o| o.tab_title.as_str()).unwrap_or("");
        let open_wid = open_info.map(|o| o.window_id);
        let cmd = format_cmd(term);

        let status_since_ms = status_since_by_addr
            .and_then(|m| m.get(addr).copied())
            .filter(|&ms| ms > 0)
            .or_else(|| term.get("status_ms").and_then(Value::as_u64))
            .unwrap_or(0);
        let seen_watermark = seen_watermarks
            .and_then(|m| m.get(addr).copied())
            .into_iter()
            .chain(term_seen_ms(term))
            .max()
            .unwrap_or(0);

        let hc_recs = hc_term_osc_records(term);
        let mut primary_osc: Option<StatusEntry> = None;
        if !hc_recs.is_empty() {
            let key_prefix = open_wid
                .map(|w| w.to_string())
                .unwrap_or_else(|| addr.clone());
            let fallback = if cmd.is_empty() {
                tab_title
            } else {
                cmd.as_str()
            };
            let (mut b_ord, mut urg, mut grp) = build_osc_group(
                &hc_recs,
                OscGroupCtx {
                    key_prefix: &key_prefix,
                    session: &session,
                    cwd: &cwd,
                    window_id: open_wid,
                    hc_id: addr,
                    fallback_title: fallback,
                    status_since_ms,
                    seen_watermark,
                },
            );
            if let Some(first) = grp.first() {
                if !session.is_empty()
                    && let Some(&known) = OSC_STATE_ORDER.iter().find(|&&s| s == first.state)
                {
                    *session_osc
                        .entry(session.clone())
                        .or_default()
                        .entry(known)
                        .or_insert(0) += 1;
                }
                primary_osc = Some(first.clone());
            }
            if !session.is_empty() && hidden_sessions.contains(&session) {
                grp.retain(|e| hidden_osc_is_attention(&e.state, e.unseen));
                if let Some(first) = grp.first() {
                    urg = osc_urgency(&first.state);
                    b_ord = osc_bucket(urg);
                }
            }
            if !grp.is_empty() {
                let sort_id = open_wid
                    .map(|w| format!("{w:08}"))
                    .unwrap_or_else(|| addr.clone());
                inbox_groups.push((
                    b_ord,
                    -urg,
                    session_sort_key(&session),
                    if open_wid.is_some() { 0 } else { 1 },
                    sort_id,
                    grp,
                ));
            }
        }

        if !session.is_empty() {
            *sess_live_counts.entry(session.clone()).or_insert(0) += 1;

            let state = primary_osc
                .as_ref()
                .filter(|p| !p.state.is_empty())
                .map(|p| p.state.clone())
                .unwrap_or_else(|| "live".to_owned());
            let kind = primary_osc.as_ref().and_then(|p| p.kind.clone());
            let progress = primary_osc.as_ref().and_then(|p| p.progress);
            let osc_app = primary_osc.as_ref().map(|p| p.app.as_str()).unwrap_or("");
            let app = if !osc_app.is_empty() {
                osc_app.to_owned()
            } else if primary_osc.is_some()
                && !cmd.is_empty()
                && !crate::icons::is_shell_program(&cmd)
            {
                cmd.clone()
            } else {
                String::new()
            };
            let msg = primary_osc
                .as_ref()
                .map(|p| p.msg.clone())
                .unwrap_or_default();
            let pane_since = primary_osc.as_ref().map(|p| p.status_since_ms).unwrap_or(0);
            let pane_unseen = primary_osc.as_ref().is_some_and(|p| p.unseen);
            let osc_title = primary_osc
                .as_ref()
                .map(|p| p.title.as_str())
                .filter(|s| !s.is_empty());
            let title = if let Some(ot) = osc_title {
                ot.to_owned()
            } else if !cmd.is_empty() {
                cmd
            } else if let Some(wt) = open_info.filter(|o| !o.window_title.is_empty()) {
                wt.window_title.clone()
            } else {
                addr.clone()
            };
            session_panes
                .entry(session.clone())
                .or_default()
                .push(StatusEntry {
                    key: format!("pane:{addr}"),
                    section: "pane".to_owned(),
                    state,
                    kind,
                    progress,
                    app,
                    title,
                    msg,
                    session,
                    cwd,
                    window_id: open_wid,
                    hc_id: addr.clone(),
                    status_since_ms: pane_since,
                    unseen: pane_unseen,
                    ..Default::default()
                });
        }
    }

    for panes in session_panes.values_mut() {
        panes.sort_by(|a, b| {
            let ta = win_by_hc_id
                .get(&a.hc_id)
                .map(|o| o.tab_title.as_str())
                .unwrap_or("");
            let tb = win_by_hc_id
                .get(&b.hc_id)
                .map(|o| o.tab_title.as_str())
                .unwrap_or("");
            (!a.is_open())
                .cmp(&(!b.is_open()))
                .then_with(|| ta.cmp(tb))
                .then_with(|| a.hc_id.cmp(&b.hc_id))
        });
    }

    inbox_groups.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.4.cmp(&b.4))
    });
    let mut entries: Vec<StatusEntry> = inbox_groups
        .into_iter()
        .flat_map(|(_, _, _, _, _, grp)| grp)
        .collect();

    let mut all_session_names: HashSet<String> = open_sessions.clone();
    all_session_names.extend(sess_live_counts.keys().cloned());

    type SessionRank = (i32, i32, i32, i32, isize, String);
    let mut ranked_sessions: Vec<(SessionRank, StatusEntry)> = Vec::new();
    for sname in all_session_names {
        let osc = session_osc.get(&sname);
        let get_osc = |k: &str| osc.and_then(|m| m.get(k)).copied().unwrap_or(0);

        let is_open = open_sessions.contains(&sname);
        let is_hidden = hidden_sessions.contains(&sname);
        let is_tucked = is_hidden && !is_open;
        let total_live = sess_live_counts.get(&sname).copied().unwrap_or(0) as isize;
        let blocked = get_osc("blocked");
        let errors = get_osc("error");
        let done = get_osc("done");
        let working = get_osc("working");
        let idle = get_osc("idle");

        let counts_by_state = [
            ("blocked", blocked),
            ("error", errors),
            ("done", done),
            ("working", working),
            ("idle", idle),
        ];
        let status_counts: Vec<(String, usize)> = counts_by_state
            .into_iter()
            .filter(|(_, c)| *c > 0)
            .map(|(st, c)| (st.to_owned(), c))
            .collect();
        let has_urgent = blocked > 0 || errors > 0;
        let (machine_key, _) = split_session_display(&sname);
        let scwd = session_panes
            .get(&sname)
            .map(|p| session_cwd(p))
            .unwrap_or_default();

        ranked_sessions.push((
            (
                if is_tucked { 1 } else { 0 },
                if has_urgent { 0 } else { 1 },
                if is_open { 0 } else { 1 },
                if machine_key.is_none() { 0 } else { 1 },
                -total_live,
                sname.clone(),
            ),
            StatusEntry {
                key: format!("session:{sname}"),
                section: "session".to_owned(),
                state: if is_open { "open" } else { "detached" }.to_owned(),
                session: sname,
                cwd: scwd,
                status_counts,
                hidden: is_hidden,
                ..Default::default()
            },
        ));
    }

    ranked_sessions.sort_by(|a, b| a.0.cmp(&b.0));
    entries.extend(ranked_sessions.into_iter().map(|(_, e)| e));

    let mut machines: Vec<(String, String)> =
        listing_machine_states(hc_listing).into_iter().collect();
    machines.sort_by(|a, b| {
        let ao = if a.1 == "connected" { 0 } else { 1 };
        let bo = if b.1 == "connected" { 0 } else { 1 };
        ao.cmp(&bo).then_with(|| a.0.cmp(&b.0))
    });

    StatusSnapshot {
        entries,
        session_panes,
        session_tabs,
        machines,
        error,
        current_session: String::new(),
        show_hidden,
    }
}

pub fn snapshot_counts(snapshot: &StatusSnapshot) -> [usize; 4] {
    let mut errors = 0usize;
    let mut blocked = 0usize;
    let mut working = 0usize;
    let mut done = 0usize;

    for e in crate::protocol::primary_osc_entries(&snapshot.entries) {
        match e.state.as_str() {
            "error" => errors += 1,
            "blocked" => blocked += 1,
            "working" => working += 1,
            "done" if e.unseen => done += 1,
            _ => {}
        }
    }
    [errors, blocked, working, done]
}

/// Extract per-pane `[app, osc_title, cwd]` hints keyed by `hc_id` so Boss Top Bar
/// never has to parse `snapshot_json` or scan `/proc`.
pub fn snapshot_pane_meta(snapshot: &StatusSnapshot) -> HashMap<String, [String; 3]> {
    let primary_osc = crate::protocol::primary_osc_entries(&snapshot.entries);
    let osc_hcs: HashSet<&str> = primary_osc
        .iter()
        .map(|e| e.hc_id.as_str())
        .filter(|hc| !hc.is_empty())
        .collect();
    let mut meta: HashMap<String, [String; 3]> = HashMap::new();
    for panes in snapshot.session_panes.values() {
        for pane in panes {
            if pane.hc_id.is_empty() {
                continue;
            }
            let app = if !pane.app.is_empty() {
                pane.app.as_str()
            } else if !osc_hcs.contains(pane.hc_id.as_str())
                && !pane.title.is_empty()
                && pane.title != pane.hc_id
            {
                pane.title.as_str()
            } else {
                ""
            };
            let osc_title = if !osc_hcs.contains(pane.hc_id.as_str())
                && !pane.app.is_empty()
                && !pane.title.is_empty()
                && pane.title != pane.hc_id
                && !pane.title.eq_ignore_ascii_case(&pane.app)
            {
                pane.title.as_str()
            } else {
                ""
            };
            if !app.is_empty() || !osc_title.is_empty() || !pane.cwd.is_empty() {
                let slot = meta.entry(pane.hc_id.clone()).or_default();
                if !app.is_empty() {
                    slot[0] = app.to_owned();
                }
                if !osc_title.is_empty() {
                    slot[1] = osc_title.to_owned();
                }
                if !pane.cwd.is_empty() {
                    slot[2] = pane.cwd.clone();
                }
            }
        }
    }
    for entry in primary_osc {
        if entry.hc_id.is_empty() {
            continue;
        }
        let osc_title = if !entry.title.is_empty()
            && entry.title != entry.hc_id
            && !entry.title.eq_ignore_ascii_case(&entry.app)
        {
            entry.title.as_str()
        } else {
            ""
        };
        if !entry.app.is_empty() || !osc_title.is_empty() || !entry.cwd.is_empty() {
            let slot = meta.entry(entry.hc_id.clone()).or_default();
            if slot[0].is_empty() && !entry.app.is_empty() {
                slot[0] = entry.app.clone();
            }
            if !osc_title.is_empty() {
                slot[1] = osc_title.to_owned();
            }
            if slot[2].is_empty() && !entry.cwd.is_empty() {
                slot[2] = entry.cwd.clone();
            }
        }
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn populates_status_since_ms_and_unseen_and_ignores_finished_terminals() {
        let listing = json!({
            "machines": [],
            "terminals": [
                {
                    "address": "t_unseen",
                    "state": "live",
                    "pid": 1,
                    "rm": true,
                    "labels": {"kitty_session": "dev", "herdr.seen": "4000"},
                    "status": {"state": "done", "app": "claude"},
                    "status_ms": 5000
                },
                {
                    "address": "t_seen",
                    "state": "live",
                    "pid": 2,
                    "rm": true,
                    "labels": {"kitty_session": "dev", "herdr.seen": "5000"},
                    "status": {"state": "blocked", "app": "claude"},
                    "status_ms": 5000
                },
                {
                    "address": "t_working",
                    "state": "live",
                    "pid": 3,
                    "rm": true,
                    "labels": {"kitty_session": "dev"},
                    "status": {"state": "working", "app": "claude"},
                    "status_ms": 9000
                },
                {
                    "address": "t_seen_done",
                    "state": "live",
                    "pid": 4,
                    "rm": true,
                    "labels": {"kitty_session": "dev", "herdr.seen": "6000"},
                    "status": {"state": "done", "app": "claude"},
                    "status_ms": 5000
                },
                {
                    "address": "t_finished",
                    "state": "finished",
                    "rm": false,
                    "exit_code": 1,
                    "labels": {"kitty_session": "dev"}
                }
            ]
        });

        let open: HashSet<String> = ["dev".to_owned()].into_iter().collect();
        let empty_wins = HashMap::new();
        let empty_hidden = HashSet::new();
        let snap = build_status_snapshot(SnapshotInputs {
            open_sessions: &open,
            win_by_hc_id: &empty_wins,
            hc_listing: Some(&listing),
            session_tabs: HashMap::new(),
            error: String::new(),
            status_since_by_addr: None,
            seen_watermarks: None,
            hidden_sessions: &empty_hidden,
            show_hidden: false,
        });

        // t_unseen (unseen done) counts toward Bar done badge; t_seen_done does not.
        assert_eq!(snapshot_counts(&snap), [0, 1, 1, 1]);

        let by_hc: HashMap<&str, &StatusEntry> = snap
            .entries
            .iter()
            .filter(|e| e.section == "osc")
            .map(|e| (e.hc_id.as_str(), e))
            .collect();

        assert_eq!(by_hc["t_unseen"].status_since_ms, 5000);
        assert!(by_hc["t_unseen"].unseen);

        assert_eq!(by_hc["t_seen_done"].status_since_ms, 5000);
        assert!(!by_hc["t_seen_done"].unseen);

        assert_eq!(by_hc["t_seen"].status_since_ms, 5000);
        assert!(!by_hc["t_seen"].unseen);

        assert_eq!(by_hc["t_working"].status_since_ms, 9000);
        assert!(!by_hc["t_working"].unseen);

        let panes_by_hc: HashMap<&str, &StatusEntry> = snap.session_panes["dev"]
            .iter()
            .map(|p| (p.hc_id.as_str(), p))
            .collect();
        assert_eq!(panes_by_hc.len(), 4);
        assert!(!panes_by_hc.contains_key("t_finished"));
        assert!(panes_by_hc["t_unseen"].unseen);
        assert_eq!(panes_by_hc["t_unseen"].status_since_ms, 5000);
        assert!(!panes_by_hc["t_seen_done"].unseen);
        assert!(!panes_by_hc["t_seen"].unseen);
        assert!(!panes_by_hc["t_working"].unseen);
    }

    #[test]
    fn hidden_session_quiets_working_and_seen_done_but_surfaces_attention() {
        let listing = json!({
            "machines": [],
            "terminals": [
                {
                    "address": "t_work",
                    "state": "live",
                    "pid": 1,
                    "rm": true,
                    "labels": {"kitty_session": "daemon"},
                    "status": {"state": "working", "app": "oscrun", "title": "cargo watch"},
                    "status_ms": 5000
                },
                {
                    "address": "t_seen_err",
                    "state": "live",
                    "pid": 2,
                    "rm": true,
                    "labels": {"kitty_session": "daemon", "herdr.seen": "6000"},
                    "status": {"state": "error", "app": "oscrun"},
                    "status_ms": 5000
                },
                {
                    "address": "t_unseen_err",
                    "state": "live",
                    "pid": 3,
                    "rm": true,
                    "labels": {"kitty_session": "daemon", "herdr.seen": "4000"},
                    "status": {"state": "error", "app": "oscrun"},
                    "status_ms": 5000
                },
                {
                    "address": "t_blocked",
                    "state": "live",
                    "pid": 4,
                    "rm": true,
                    "labels": {"kitty_session": "daemon", "herdr.seen": "9000"},
                    "status": {"state": "blocked", "app": "claude"},
                    "status_ms": 5000
                }
            ]
        });
        let empty_open = HashSet::new();
        let empty_wins = HashMap::new();
        let hidden: HashSet<String> = ["daemon".to_owned()].into_iter().collect();
        let snap = build_status_snapshot(SnapshotInputs {
            open_sessions: &empty_open,
            win_by_hc_id: &empty_wins,
            hc_listing: Some(&listing),
            session_tabs: HashMap::new(),
            error: String::new(),
            status_since_by_addr: None,
            seen_watermarks: None,
            hidden_sessions: &hidden,
            show_hidden: true,
        });
        assert!(snap.show_hidden);
        // Only t_unseen_err (1 error) and t_blocked (1 blocked) count; working & seen error omitted!
        assert_eq!(snapshot_counts(&snap), [1, 1, 0, 0]);
        let osc_ids: HashSet<&str> = snap
            .entries
            .iter()
            .filter(|e| e.section == "osc")
            .map(|e| e.hc_id.as_str())
            .collect();
        assert_eq!(osc_ids, HashSet::from(["t_unseen_err", "t_blocked"]));
        // Session row carries hidden=true and still retains full per-session status_counts for Peek/Panes.
        let sess = snap
            .entries
            .iter()
            .find(|e| e.section == "session" && e.session == "daemon")
            .unwrap();
        assert!(sess.hidden);
        assert!(
            snap.session_panes["daemon"]
                .iter()
                .any(|p| p.hc_id == "t_work" && p.state == "working")
        );
    }

    #[test]
    fn snapshot_pane_meta_extracts_app_osc_title_and_cwd_without_raw_addr() {
        let listing = json!({
            "machines": [],
            "terminals": [
                {
                    "address": "t1",
                    "state": "live",
                    "cwd": "/home/u/kitty-herdr",
                    "labels": {"kitty_session": "dev"},
                    "status": {"state": "working", "app": "codex", "title": "Fix auth", "progress": 65},
                    "foreground": {"argv": ["fish"]}
                },
                {
                    "address": "t2",
                    "state": "live",
                    "cwd": "/home/u/kitty-herdr",
                    "labels": {"kitty_session": "dev"},
                    "foreground": {"argv": ["/usr/bin/nvim", "src/main.rs"], "cwd": "/home/u/app"}
                },
                {
                    "address": "t3",
                    "state": "live",
                    "labels": {"kitty_session": "dev"}
                },
                {
                    "address": "t4",
                    "state": "live",
                    "cwd": "/srv/remote/app",
                    "status": {"state": "done", "app": "opencode"}
                },
                {
                    "address": "t5",
                    "state": "live",
                    "cwd": "/home/u/kitty-herdr",
                    "labels": {"kitty_session": "dev"},
                    "status": {"state": "working", "title": "Running tests"},
                    "foreground": {"argv": ["cargo", "test"]}
                },
                {
                    "address": "t6",
                    "state": "live",
                    "cwd": "/home/u/kitty-herdr",
                    "labels": {"kitty_session": "dev"},
                    "status": {"state": "working", "title": "Deploying"},
                    "foreground": {"argv": ["fish"]}
                }
            ]
        });
        let open: HashSet<String> = ["dev".to_owned()].into_iter().collect();
        let empty_wins = HashMap::new();
        let empty_hidden = HashSet::new();
        let snap = build_status_snapshot(SnapshotInputs {
            open_sessions: &open,
            win_by_hc_id: &empty_wins,
            hc_listing: Some(&listing),
            session_tabs: HashMap::new(),
            error: String::new(),
            status_since_by_addr: None,
            seen_watermarks: None,
            hidden_sessions: &empty_hidden,
            show_hidden: false,
        });
        let meta = snapshot_pane_meta(&snap);
        assert_eq!(
            meta.get("t1"),
            Some(&[
                "codex".to_owned(),
                "Fix auth".to_owned(),
                "/home/u/kitty-herdr".to_owned()
            ])
        );
        assert_eq!(
            meta.get("t2"),
            Some(&[
                "nvim src/main.rs".to_owned(),
                String::new(),
                "/home/u/app".to_owned()
            ])
        );
        assert!(!meta.contains_key("t3"));
        assert_eq!(
            meta.get("t4"),
            Some(&[
                "opencode".to_owned(),
                String::new(),
                "/srv/remote/app".to_owned()
            ])
        );
        assert_eq!(
            meta.get("t5"),
            Some(&[
                "cargo test".to_owned(),
                "Running tests".to_owned(),
                "/home/u/kitty-herdr".to_owned()
            ])
        );
        assert_eq!(
            meta.get("t6"),
            Some(&[
                String::new(),
                "Deploying".to_owned(),
                "/home/u/kitty-herdr".to_owned()
            ])
        );

        let t1_pane = snap.session_panes["dev"]
            .iter()
            .find(|p| p.hc_id == "t1")
            .unwrap();
        assert_eq!(t1_pane.title, "Fix auth");
        assert_eq!(t1_pane.progress, Some(65));

        let t5_pane = snap.session_panes["dev"]
            .iter()
            .find(|p| p.hc_id == "t5")
            .unwrap();
        assert_eq!(t5_pane.app, "cargo test");
        assert_eq!(t5_pane.title, "Running tests");

        let t6_pane = snap.session_panes["dev"]
            .iter()
            .find(|p| p.hc_id == "t6")
            .unwrap();
        assert_eq!(t6_pane.app, "");
        assert_eq!(t6_pane.title, "Deploying");
    }
}
