use crate::daemon::store::{
    display_session, listing_machine_states, listing_terms_by_addr, term_cwd, term_is_restorable,
    term_is_task, term_label_session, term_session_name,
};
use crate::hub::model::random_session_name;
use crate::protocol::{addr_machine, split_session_display};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const WRAPPER_BIN_NAMES: [&str; 6] = [
    "hc",
    "herdr-core",
    "herdr-hc-wrap",
    "herdr-hc-task",
    "herdr-hc-peek",
    "kitty-herdr",
];
const SHELL_BIN_NAMES: [&str; 6] = ["sh", "bash", "zsh", "fish", "dash", "ash"];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PanePlan {
    pub hc_id: String,
    pub is_task: bool,
    pub cwd: String,
    pub serialized_id: i64,
    pub default_title: String,
    pub initial_title: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TabPlan {
    pub title: String,
    pub layout: String,
    pub enabled_layouts: Vec<String>,
    pub layout_state: Option<Value>,
    pub active_window_idx: usize,
    pub panes: Vec<PanePlan>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionPlan {
    pub session: String,
    pub machine: Option<String>,
    pub name: String,
    pub active_tab_index: usize,
    pub tabs: Vec<TabPlan>,
    pub pane_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CandidateKey {
    pub machine: Option<String>,
    pub name: String,
}

impl CandidateKey {
    pub fn display(&self) -> String {
        display_session(self.machine.as_deref(), &self.name)
    }
}

fn collapse_ws(raw: &str) -> String {
    let mut out = String::new();
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn basename(s: &str) -> &str {
    Path::new(s)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(s)
}

fn value_to_trimmed_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Null => String::new(),
        other => other.to_string().trim().to_owned(),
    }
}

pub fn argv_program_title(argv: Option<&[Value]>) -> String {
    let Some(items) = argv else {
        return String::new();
    };
    let parts: Vec<String> = items
        .iter()
        .map(value_to_trimmed_string)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    let prog = basename(&parts[0]).trim_start_matches('-');
    if SHELL_BIN_NAMES.contains(&prog)
        && parts.len() >= 3
        && matches!(parts[1].as_str(), "-c" | "-lc")
    {
        let cmd_line = collapse_ws(&parts[2]);
        if !cmd_line.is_empty() {
            return cmd_line.chars().take(40).collect();
        }
    }
    if WRAPPER_BIN_NAMES.contains(&prog) {
        return String::new();
    }
    prog.to_owned()
}

pub fn term_window_titles(term: Option<&Value>, fallback: &str) -> (String, String) {
    let live_title = term
        .and_then(|t| t.get("title"))
        .and_then(Value::as_str)
        .map(collapse_ws)
        .unwrap_or_default();
    let fg_argv = term
        .and_then(|t| t.get("foreground"))
        .and_then(|fg| fg.get("argv"))
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    let root_argv = term
        .and_then(|t| t.get("argv"))
        .and_then(Value::as_array)
        .map(Vec::as_slice);

    let fg_prog = argv_program_title(fg_argv);
    let root_prog = argv_program_title(root_argv);
    let fb_clean = collapse_ws(fallback);

    let default_title = if !root_prog.is_empty() {
        root_prog
    } else if !fg_prog.is_empty() {
        fg_prog.clone()
    } else {
        fb_clean
    };
    let initial_title = if !live_title.is_empty() {
        live_title
    } else if !fg_prog.is_empty() {
        fg_prog
    } else {
        default_title.clone()
    };
    (default_title, initial_title)
}

fn pane_plan_from_term(hc_id: &str, info: &Value, serialized_id: i64, fallback: &str) -> PanePlan {
    let (default_title, initial_title) = term_window_titles(Some(info), fallback);
    PanePlan {
        hc_id: hc_id.to_owned(),
        is_task: term_is_task(info),
        cwd: term_cwd(info),
        serialized_id,
        default_title,
        initial_title,
    }
}

fn value_as_i64_lossy(v: Option<&Value>) -> i64 {
    let Some(v) = v else {
        return 0;
    };
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_f64().map(|f| f as i64))
        .unwrap_or(0)
}

pub fn build_session_plan(
    machine: Option<&str>,
    name: &str,
    snapshot: Option<&Value>,
    terms_by_addr: &HashMap<String, &Value>,
) -> SessionPlan {
    let norm_machine = machine.filter(|m| !m.is_empty());
    let disp = display_session(norm_machine, name);

    let mut used_addrs: HashSet<String> = HashSet::new();
    let mut tabs: Vec<TabPlan> = Vec::new();
    let mut pane_count = 0usize;
    let mut active_tab_index = 0usize;
    let saved_active_tab_idx = snapshot
        .and_then(|s| s.get("active_tab_index"))
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);

    if let Some(raw_tabs) = snapshot
        .and_then(|s| s.get("tabs"))
        .and_then(Value::as_array)
    {
        for (raw_idx, tab_spec) in raw_tabs.iter().enumerate() {
            let Some(raw_wins) = tab_spec.get("windows").and_then(Value::as_array) else {
                continue;
            };
            let mut surviving: Vec<(&str, i64, &Value)> = Vec::new();
            for w in raw_wins {
                let Some(hc_id) = w
                    .get("hc_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                if used_addrs.contains(hc_id) {
                    continue;
                }
                let Some(&info) = terms_by_addr.get(hc_id) else {
                    continue;
                };
                if !term_is_restorable(info) {
                    continue;
                }
                used_addrs.insert(hc_id.to_owned());
                let old_wid = w
                    .get("kitty_window_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                surviving.push((hc_id, old_wid, info));
            }
            if surviving.is_empty() {
                continue;
            }

            let layout = tab_spec
                .get("layout")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("splits")
                .to_owned();
            let mut enabled_layouts: Vec<String> = tab_spec
                .get("enabled_layouts")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if enabled_layouts.is_empty() {
                enabled_layouts = vec!["splits".to_owned(), "stack".to_owned()];
            }
            if !enabled_layouts.iter().any(|l| l == &layout) {
                enabled_layouts.push(layout.clone());
            }

            let raw_layout_state = tab_spec.get("layout_state").filter(|v| !v.is_null());
            let has_layout_state =
                raw_layout_state.is_some() && surviving.iter().all(|(_, wid, _)| *wid != 0);

            let active_hc = tab_spec
                .get("active_hc_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut active_window_idx = 0usize;
            let mut panes = Vec::with_capacity(surviving.len());
            for (idx, (hc_id, old_wid, info)) in surviving.into_iter().enumerate() {
                let sid = if has_layout_state { old_wid } else { 0 };
                panes.push(pane_plan_from_term(hc_id, info, sid, &disp));
                if !active_hc.is_empty() && hc_id == active_hc {
                    active_window_idx = idx;
                }
            }
            pane_count += panes.len();
            tabs.push(TabPlan {
                title: tab_spec
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                layout,
                enabled_layouts,
                layout_state: if has_layout_state {
                    raw_layout_state.cloned()
                } else {
                    None
                },
                active_window_idx,
                panes,
            });
            if raw_idx == saved_active_tab_idx {
                active_tab_index = tabs.len() - 1;
            }
        }
    }

    let mut orphans: Vec<(&str, &Value)> = terms_by_addr
        .iter()
        .filter(|(addr, info)| {
            !used_addrs.contains(addr.as_str())
                && addr_machine(addr) == norm_machine
                && term_is_restorable(info)
                && term_session_name(addr, terms_by_addr).as_deref() == Some(name)
        })
        .map(|(addr, info)| (addr.as_str(), *info))
        .collect();

    orphans.sort_by(|(a1, i1), (a2, i2)| {
        (term_is_task(i1) as u8)
            .cmp(&(term_is_task(i2) as u8))
            .then_with(|| {
                value_as_i64_lossy(i1.get("created_ms"))
                    .cmp(&value_as_i64_lossy(i2.get("created_ms")))
            })
            .then_with(|| a1.cmp(a2))
    });

    if !orphans.is_empty() {
        let panes: Vec<PanePlan> = orphans
            .into_iter()
            .map(|(addr, info)| pane_plan_from_term(addr, info, 0, &disp))
            .collect();
        pane_count += panes.len();
        tabs.push(TabPlan {
            title: String::new(),
            layout: "splits".to_owned(),
            enabled_layouts: vec!["splits".to_owned(), "stack".to_owned()],
            layout_state: None,
            active_window_idx: 0,
            panes,
        });
    }

    SessionPlan {
        session: disp,
        machine: norm_machine.map(str::to_owned),
        name: name.to_owned(),
        active_tab_index,
        tabs,
        pane_count,
    }
}

/// Build a single-pane `SessionPlan` for a freshly created shell terminal.
pub fn single_created_session_plan(
    machine: Option<&str>,
    name: &str,
    created: &Value,
) -> SessionPlan {
    let norm_machine = machine.filter(|m| !m.is_empty());
    let disp = display_session(norm_machine, name);
    let addr = created.get("address").and_then(Value::as_str).unwrap_or("");
    let pane = pane_plan_from_term(addr, created, 0, &disp);
    SessionPlan {
        session: disp,
        machine: norm_machine.map(str::to_owned),
        name: name.to_owned(),
        active_tab_index: 0,
        tabs: vec![TabPlan {
            title: String::new(),
            layout: "splits".to_owned(),
            enabled_layouts: vec!["splits".to_owned(), "stack".to_owned()],
            layout_state: None,
            active_window_idx: 0,
            panes: vec![pane],
        }],
        pane_count: 1,
    }
}

/// Pick an unused random session name for `machine`.
pub fn pick_new_session_name(
    machine: Option<&str>,
    open_sessions: &[String],
    terms_by_addr: &HashMap<String, &Value>,
) -> String {
    let norm_machine = machine.filter(|m| !m.is_empty());
    let mut used: HashSet<String> = HashSet::new();
    for disp in open_sessions {
        let (m, sname) = split_session_display(disp);
        if m == norm_machine && !sname.is_empty() {
            used.insert(sname.to_owned());
        }
    }
    for (addr, info) in terms_by_addr {
        if addr_machine(addr) == norm_machine
            && let Some(sname) = term_label_session(info)
        {
            used.insert(sname.to_owned());
        }
    }
    for _ in 0..32 {
        let cand = random_session_name();
        if !used.contains(&cand) {
            return cand;
        }
    }
    format!("{}-{:04x}", random_session_name(), fastrand::u16(..))
}

/// Pick the best detached restorable session to host the floating Hub when the last open OS window closes.
pub fn pick_host_replacement(
    closing_session: Option<&str>,
    open_sessions: &[String],
    listing: &Value,
) -> Option<String> {
    let terms_by_addr = listing_terms_by_addr(Some(listing));
    let machines = listing_machine_states(Some(listing));
    let open_set: HashSet<&str> = open_sessions.iter().map(String::as_str).collect();
    let closing = closing_session.filter(|s| !s.is_empty());

    let mut seen: HashSet<String> = HashSet::new();
    let mut candidates: Vec<(u8, String)> = Vec::new();
    for (addr, info) in &terms_by_addr {
        if !term_is_restorable(info) {
            continue;
        }
        let Some(sname) = term_session_name(addr, &terms_by_addr) else {
            continue;
        };
        let m = addr_machine(addr);
        if let Some(mname) = m
            && machines
                .get(mname)
                .map(String::as_str)
                .unwrap_or("connected")
                != "connected"
        {
            continue;
        }
        let disp = display_session(m, &sname);
        if closing == Some(disp.as_str()) || open_set.contains(disp.as_str()) {
            continue;
        }
        if seen.insert(disp.clone()) {
            candidates.push((if m.is_none() { 0 } else { 1 }, disp));
        }
    }
    candidates.sort();
    candidates.into_iter().next().map(|(_, disp)| disp)
}

/// Collect candidate detached sessions for startup restore along with fallback activity timestamps.
pub fn collect_startup_candidates(listing: &Value) -> HashMap<CandidateKey, i64> {
    let terms_by_addr = listing_terms_by_addr(Some(listing));
    let machines = listing_machine_states(Some(listing));
    let mut candidates: HashMap<CandidateKey, i64> = HashMap::new();

    for (addr, term) in &terms_by_addr {
        let machine = addr_machine(addr);
        if let Some(mname) = machine
            && machines
                .get(mname)
                .map(String::as_str)
                .unwrap_or("connected")
                != "connected"
        {
            continue;
        }
        if !term_is_restorable(term) {
            continue;
        }
        let Some(sess_name) = term_session_name(addr, &terms_by_addr) else {
            continue;
        };
        let key = CandidateKey {
            machine: machine.map(str::to_owned),
            name: sess_name,
        };
        let entry = candidates.entry(key).or_insert(0);
        for ts_key in ["status_ms", "finished_ms", "created_ms"] {
            let ts = value_as_i64_lossy(term.get(ts_key));
            if ts > *entry {
                *entry = ts;
            }
        }
    }
    candidates
}

/// Pick the highest-ranked startup candidate given per-machine session snapshots.
pub fn rank_best_startup_candidate(
    candidates: &HashMap<CandidateKey, i64>,
    snaps_by_machine: &HashMap<Option<String>, HashMap<String, Value>>,
) -> Option<CandidateKey> {
    candidates
        .iter()
        .max_by(|(k1, fb1), (k2, fb2)| {
            let u1 = snaps_by_machine
                .get(&k1.machine)
                .and_then(|m| m.get(&k1.name))
                .map(|s| value_as_i64_lossy(s.get("updated_ms")))
                .unwrap_or(0);
            let u2 = snaps_by_machine
                .get(&k2.machine)
                .and_then(|m| m.get(&k2.name))
                .map(|s| value_as_i64_lossy(s.get("updated_ms")))
                .unwrap_or(0);
            u1.cmp(&u2)
                .then_with(|| fb1.cmp(fb2))
                .then_with(|| k1.display().cmp(&k2.display()))
        })
        .map(|(k, _)| k.clone())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StartupClaim {
    Single {
        session: String,
        machine: Option<String>,
        name: String,
        pane: PanePlan,
    },
    MultiDirect {
        session: String,
        machine: Option<String>,
        name: String,
        first_pane: PanePlan,
        first_tab_title: String,
        rest_plan: SessionPlan,
    },
    Multi {
        session: String,
        machine: Option<String>,
        name: String,
        plan: SessionPlan,
    },
}

/// Classify a `SessionPlan` into the fastest possible Kitty cold-start strategy.
pub fn classify_startup_plan(plan: SessionPlan) -> Option<StartupClaim> {
    if plan.pane_count == 0 || plan.tabs.is_empty() {
        return None;
    }
    if plan.pane_count == 1
        && plan.tabs.len() == 1
        && plan.tabs[0].title.is_empty()
        && !plan.tabs[0].panes[0].is_task
    {
        return Some(StartupClaim::Single {
            session: plan.session,
            machine: plan.machine,
            name: plan.name,
            pane: plan.tabs[0].panes[0].clone(),
        });
    }
    if plan.tabs.len() > 1
        && plan.active_tab_index == 0
        && plan.tabs[0].panes.len() == 1
        && !plan.tabs[0].panes[0].is_task
        && plan.tabs[0].layout == "splits"
        && plan.tabs[0].layout_state.is_none()
    {
        let mut iter = plan.tabs.into_iter();
        let first_tab = iter.next()?;
        let first_pane = first_tab.panes.into_iter().next()?;
        let rest_tabs: Vec<TabPlan> = iter.collect();
        let rest_pane_count: usize = rest_tabs.iter().map(|t| t.panes.len()).sum();
        let rest_plan = SessionPlan {
            session: plan.session.clone(),
            machine: plan.machine.clone(),
            name: plan.name.clone(),
            active_tab_index: 0,
            tabs: rest_tabs,
            pane_count: rest_pane_count,
        };
        return Some(StartupClaim::MultiDirect {
            session: plan.session,
            machine: plan.machine,
            name: plan.name,
            first_pane,
            first_tab_title: first_tab.title,
            rest_plan,
        });
    }
    Some(StartupClaim::Multi {
        session: plan.session.clone(),
        machine: plan.machine.clone(),
        name: plan.name.clone(),
        plan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn title_heuristics_match_shell_c_wrapper_and_live_title() {
        let sh_task = json!({
            "argv": ["/bin/sh", "-c", "cargo   test --all-targets"],
            "title": ""
        });
        assert_eq!(
            term_window_titles(Some(&sh_task), "dev"),
            (
                "cargo test --all-targets".into(),
                "cargo test --all-targets".into()
            )
        );

        let wrapped = json!({
            "argv": ["/usr/bin/hc", "attach", "t1"],
            "foreground": {"argv": ["/usr/bin/nvim", "src/main.rs"]},
            "title": "main.rs - nvim"
        });
        assert_eq!(
            term_window_titles(Some(&wrapped), "dev"),
            ("nvim".into(), "main.rs - nvim".into())
        );

        let login_shell = json!({
            "argv": ["-zsh"],
            "foreground": {"argv": ["cargo", "build"]},
            "title": ""
        });
        assert_eq!(
            term_window_titles(Some(&login_shell), "dev"),
            ("zsh".into(), "cargo".into())
        );
    }

    #[test]
    fn build_session_plan_reconciles_saved_tabs_layout_state_and_sorted_orphans() {
        let listing = json!({
            "terminals": [
                {"address": "t1", "state": "live", "rm": true, "cwd": "/repo", "argv": ["zsh"], "created_ms": 100, "labels": {"kitty_session": "dev"}},
                {"address": "t2", "state": "live", "rm": true, "cwd": "/repo", "argv": ["nvim"], "created_ms": 200, "labels": {"kitty_session": "dev"}},
                {"address": "t3", "state": "live", "rm": false, "cwd": "/repo", "argv": ["sh", "-c", "make test"], "created_ms": 50, "labels": {"kitty_session": "dev"}},
                {"address": "t4", "state": "live", "rm": true, "cwd": "/repo", "argv": ["fish"], "created_ms": 300, "labels": {"kitty_session": "dev"}},
                {"address": "t_dead", "state": "finished", "rm": true, "cwd": "/repo", "labels": {"kitty_session": "dev"}},
            ]
        });
        let terms = listing_terms_by_addr(Some(&listing));
        let snap = json!({
            "active_tab_index": 1,
            "tabs": [
                {
                    "title": "gone",
                    "layout": "splits",
                    "enabled_layouts": ["splits"],
                    "layout_state": null,
                    "active_hc_id": "t_dead",
                    "windows": [{"hc_id": "t_dead", "kitty_window_id": 1}]
                },
                {
                    "title": "code",
                    "layout": "stack",
                    "enabled_layouts": ["splits"],
                    "layout_state": {"pairs": 1},
                    "active_hc_id": "t2",
                    "windows": [
                        {"hc_id": "t1", "kitty_window_id": 10},
                        {"hc_id": "t2", "kitty_window_id": 11}
                    ]
                }
            ]
        });

        let plan = build_session_plan(None, "dev", Some(&snap), &terms);
        assert_eq!(plan.session, "dev");
        assert_eq!(plan.pane_count, 4);
        assert_eq!(plan.tabs.len(), 2);
        // Dead tab 0 skipped, so saved active_tab_index 1 remapped to 0.
        assert_eq!(plan.active_tab_index, 0);
        assert_eq!(plan.tabs[0].title, "code");
        assert_eq!(plan.tabs[0].layout, "stack");
        assert!(plan.tabs[0].enabled_layouts.contains(&"stack".to_owned()));
        assert!(plan.tabs[0].layout_state.is_some());
        assert_eq!(plan.tabs[0].active_window_idx, 1);
        assert_eq!(plan.tabs[0].panes[0].serialized_id, 10);
        assert_eq!(plan.tabs[0].panes[1].serialized_id, 11);

        // Orphans tab: non-task t4 sorted before task t3 even though t3 has smaller created_ms.
        assert_eq!(plan.tabs[1].panes.len(), 2);
        assert_eq!(plan.tabs[1].panes[0].hc_id, "t4");
        assert_eq!(plan.tabs[1].panes[1].hc_id, "t3");
        assert!(plan.tabs[1].panes[1].is_task);
    }

    #[test]
    fn classify_startup_plan_handles_single_multi_direct_and_multi() {
        let listing = json!({
            "terminals": [
                {"address": "t1", "state": "live", "rm": true, "cwd": "/a", "argv": ["zsh"], "labels": {"kitty_session": "s"}},
                {"address": "t2", "state": "live", "rm": true, "cwd": "/b", "argv": ["nvim"], "labels": {"kitty_session": "s"}},
            ]
        });
        let terms = listing_terms_by_addr(Some(&listing));

        // 2 tabs, active tab 0 has single non-task shell in splits -> MultiDirect (0 placeholder!)
        let snap_direct = json!({
            "active_tab_index": 0,
            "tabs": [
                {"title": "main", "layout": "splits", "enabled_layouts": ["splits", "stack"], "layout_state": null, "active_hc_id": "t1", "windows": [{"hc_id": "t1", "kitty_window_id": 1}]},
                {"title": "edit", "layout": "splits", "enabled_layouts": ["splits", "stack"], "layout_state": null, "active_hc_id": "t2", "windows": [{"hc_id": "t2", "kitty_window_id": 2}]}
            ]
        });
        let plan_direct = build_session_plan(None, "s", Some(&snap_direct), &terms);
        match classify_startup_plan(plan_direct) {
            Some(StartupClaim::MultiDirect {
                first_pane,
                first_tab_title,
                rest_plan,
                ..
            }) => {
                assert_eq!(first_pane.hc_id, "t1");
                assert_eq!(first_tab_title, "main");
                assert_eq!(rest_plan.tabs.len(), 1);
                assert_eq!(rest_plan.tabs[0].panes[0].hc_id, "t2");
            }
            other => panic!("expected MultiDirect, got {other:?}"),
        }

        // Active tab 1 -> Multi (needs placeholder so Kitty builds tabs in exact order & focuses tab 1)
        let snap_tab1 = json!({
            "active_tab_index": 1,
            "tabs": [
                {"title": "main", "layout": "splits", "enabled_layouts": ["splits", "stack"], "layout_state": null, "active_hc_id": "t1", "windows": [{"hc_id": "t1", "kitty_window_id": 1}]},
                {"title": "edit", "layout": "splits", "enabled_layouts": ["splits", "stack"], "layout_state": null, "active_hc_id": "t2", "windows": [{"hc_id": "t2", "kitty_window_id": 2}]}
            ]
        });
        let plan_tab1 = build_session_plan(None, "s", Some(&snap_tab1), &terms);
        assert!(matches!(
            classify_startup_plan(plan_tab1),
            Some(StartupClaim::Multi { .. })
        ));
    }

    #[test]
    fn host_replacement_prefers_local_over_remote_and_skips_disconnected() {
        let listing = json!({
            "machines": [
                {"name": "down", "state": "disconnected"},
                {"name": "up", "state": "connected"}
            ],
            "terminals": [
                {"address": "down/t1", "state": "live", "rm": true, "labels": {"kitty_session": "a"}},
                {"address": "up/t2", "state": "live", "rm": true, "labels": {"kitty_session": "b"}},
                {"address": "t3", "state": "live", "rm": true, "labels": {"kitty_session": "cur"}},
                {"address": "t4", "state": "live", "rm": true, "labels": {"kitty_session": "zeta"}}
            ]
        });
        assert_eq!(
            pick_host_replacement(Some("cur"), &["cur".to_owned()], &listing).as_deref(),
            Some("zeta")
        );
        assert_eq!(
            pick_host_replacement(
                Some("cur"),
                &["cur".to_owned(), "zeta".to_owned()],
                &listing
            )
            .as_deref(),
            Some("up:b")
        );
    }

    #[test]
    fn startup_candidate_ranking_prefers_snapshot_updated_ms_then_fallback_ms() {
        let listing = json!({
            "machines": [{"name": "vps", "state": "connected"}, {"name": "off", "state": "disconnected"}],
            "terminals": [
                {"address": "t1", "state": "live", "rm": true, "created_ms": 100, "labels": {"kitty_session": "local-a"}},
                {"address": "vps/t2", "state": "live", "rm": true, "status_ms": 500, "labels": {"kitty_session": "remote-b"}},
                {"address": "off/t3", "state": "live", "rm": true, "status_ms": 9999, "labels": {"kitty_session": "ignored"}}
            ]
        });
        let cands = collect_startup_candidates(&listing);
        assert_eq!(cands.len(), 2);
        let mut snaps = HashMap::new();
        snaps.insert(
            None,
            HashMap::from([("local-a".into(), json!({"updated_ms": 900}))]),
        );
        snaps.insert(
            Some("vps".into()),
            HashMap::from([("remote-b".into(), json!({"updated_ms": 400}))]),
        );
        let best = rank_best_startup_candidate(&cands, &snaps).unwrap();
        assert_eq!(best.display(), "local-a");
    }
}
