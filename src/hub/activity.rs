use crate::hub::model::{MACHINE_LOCAL, PrimaryOscIndex, entry_machine};
use crate::hub::search::SearchEngine;
use crate::protocol::{StatusEntry, StatusSnapshot};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::style::Color;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActivityGroupKind {
    Error = 0,
    Blocked = 1,
    Working = 2,
    Done = 3,
}

impl ActivityGroupKind {
    pub fn from_state(state: &str) -> Option<Self> {
        match state {
            "error" => Some(Self::Error),
            "blocked" => Some(Self::Blocked),
            "working" => Some(Self::Working),
            "done" => Some(Self::Done),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Blocked => "Blocked",
            Self::Working => "Working",
            Self::Done => "Done",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Self::Error => T::RED,
            Self::Blocked => T::YELLOW,
            Self::Working => T::BLUE,
            Self::Done => T::GREEN,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActivityItem {
    pub key: String,
    pub entry: StatusEntry,
    pub machine: String,
    pub is_current_session: bool,
    pub group: ActivityGroupKind,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityState {
    pub input: tui_input::Input,
    pub items: Vec<ActivityItem>,
    pub sel_idx: usize,
    pub scroll: usize,
    pub reveal_selection: bool,
}

impl ActivityState {
    pub fn new() -> Self {
        Self {
            input: tui_input::Input::default(),
            items: Vec::new(),
            sel_idx: 0,
            scroll: 0,
            reveal_selection: true,
        }
    }

    pub fn selected(&self) -> Option<&ActivityItem> {
        self.items.get(self.sel_idx)
    }
}

/// Build status-grouped Activity items across all connected machines (`Error -> Blocked -> Working -> Done`),
/// optionally filtered live by `raw_query` via `nucleo-matcher`.
pub fn build_activity_items(
    engine: &mut SearchEngine,
    raw_query: &str,
    snapshot: &StatusSnapshot,
) -> Vec<ActivityItem> {
    let osc_index = PrimaryOscIndex::build(&snapshot.entries);
    let tucked_sessions: HashSet<&str> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "session" && e.is_tucked_hidden())
        .map(|e| e.session.as_str())
        .collect();
    let cur_machine = if snapshot.current_session.is_empty() {
        MACHINE_LOCAL
    } else {
        split_session_display(&snapshot.current_session)
            .0
            .unwrap_or(MACHINE_LOCAL)
    };
    let has_positive = engine.has_positive_atoms(raw_query);

    let mut buckets: [Vec<ActivityItem>; 4] = Default::default();
    for entry in osc_index.entries {
        let Some(group) = ActivityGroupKind::from_state(&entry.state) else {
            continue;
        };
        let is_tucked = tucked_sessions.contains(entry.session.as_str());
        if is_tucked
            && !snapshot.show_hidden
            && !has_positive
            && group == ActivityGroupKind::Working
        {
            continue;
        }
        let machine = entry_machine(entry);
        let host_label = if machine.is_empty() { "local" } else { machine };
        let (_, short_sess) = split_session_display(&entry.session);
        let host_slug = format!("{host_label}:{short_sess}");
        if !raw_query.trim().is_empty() {
            let short_cwd = if entry.cwd.is_empty() {
                String::new()
            } else {
                T::short_cwd(&entry.cwd, 64, !machine.is_empty())
            };
            let fields = [
                (20, entry.app.as_str(), false),
                (18, entry.msg.as_str(), false),
                (16, entry.title.as_str(), false),
                (14, short_sess, false),
                (12, host_slug.as_str(), false),
                (10, host_label, false),
                (8, entry.state.as_str(), false),
                (4, short_cwd.as_str(), true),
            ];
            if engine.eval_query_on_fields(raw_query, &fields).is_none() {
                continue;
            }
        }
        let is_current_session =
            !snapshot.current_session.is_empty() && entry.session == snapshot.current_session;
        buckets[group as usize].push(ActivityItem {
            key: entry.key.clone(),
            entry: entry.clone(),
            machine: machine.to_owned(),
            is_current_session,
            group,
        });
    }

    // Within Done, unseen completions come first; within each bucket, current machine stays prominent on ties.
    for (idx, bucket) in buckets.iter_mut().enumerate() {
        bucket.sort_by_key(|it| {
            let unseen_rank = if idx == ActivityGroupKind::Done as usize {
                u8::from(!it.entry.is_unseen_attention())
            } else {
                0
            };
            let host_rank = u8::from(it.machine != cur_machine);
            (unseen_rank, host_rank)
        });
    }

    let mut out = Vec::new();
    for bucket in buckets {
        out.extend(bucket);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osc(
        key: &str,
        state: &str,
        app: &str,
        session: &str,
        msg: &str,
        unseen: bool,
    ) -> StatusEntry {
        StatusEntry {
            key: key.into(),
            section: "osc".into(),
            state: state.into(),
            app: app.into(),
            title: app.into(),
            msg: msg.into(),
            session: session.into(),
            hc_id: format!("hc-{key}"),
            unseen,
            ..Default::default()
        }
    }

    #[test]
    fn groups_by_status_and_orders_done_unseen_first() {
        let snap = StatusSnapshot {
            current_session: "box:still-cedar".into(),
            entries: vec![
                osc("d1", "done", "cargo", "local-a", "old done", false),
                osc("w1", "working", "claude", "remote:run", "training", false),
                osc("b1", "blocked", "claude", "box:api", "approve?", true),
                osc("e1", "error", "cargo", "remote:ci", "2 failed", true),
                osc("d2", "done", "cargo", "box:still-cedar", "142 passed", true),
            ],
            ..Default::default()
        };
        let mut engine = SearchEngine::default();
        let items = build_activity_items(&mut engine, "", &snap);
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, vec!["e1", "b1", "w1", "d2", "d1"]);
        assert!(items[3].is_current_session);
        assert!(!items[0].is_current_session);
    }

    #[test]
    fn filters_activity_by_app_msg_host_state_or_cwd() {
        let mut w1 = osc("w1", "working", "claude", "local-dev", "refactoring", false);
        w1.cwd = "/srv/repos/billing-service".into();
        let snap = StatusSnapshot {
            current_session: "box:still-cedar".into(),
            entries: vec![
                osc("e1", "error", "cargo", "remote:ci", "2 failed", true),
                osc(
                    "b1",
                    "blocked",
                    "claude",
                    "box:api",
                    "approve prisma?",
                    true,
                ),
                w1,
            ],
            ..Default::default()
        };
        let mut engine = SearchEngine::default();
        let by_msg = build_activity_items(&mut engine, "prisma", &snap);
        assert_eq!(by_msg.len(), 1);
        assert_eq!(by_msg[0].key, "b1");

        let by_host = build_activity_items(&mut engine, "remote", &snap);
        assert_eq!(by_host.len(), 1);
        assert_eq!(by_host[0].key, "e1");

        let by_state = build_activity_items(&mut engine, "working", &snap);
        assert_eq!(by_state.len(), 1);
        assert_eq!(by_state[0].key, "w1");

        let by_cwd = build_activity_items(&mut engine, "billing", &snap);
        assert_eq!(by_cwd.len(), 1);
        assert_eq!(by_cwd[0].key, "w1");
    }
}
