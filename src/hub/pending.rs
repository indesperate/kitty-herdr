use crate::protocol::{HubAction, StatusEntry, StatusSnapshot};
use crate::session::{display_session, split_session_display};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
pub(super) struct PendingChanges {
    notes: HashMap<u64, String>,
    // Request IDs increase in input order. Only unresolved optimistic edits
    // belong here; e.g. NewPane needs a reply but has nothing to replay.
    patches: BTreeMap<u64, HubAction>,
    base: Option<StatusSnapshot>,
}

impl PendingChanges {
    pub(super) fn start(
        &mut self,
        snapshot: &mut StatusSnapshot,
        id: u64,
        action: &HubAction,
        note: String,
    ) -> bool {
        self.notes.insert(id, note);
        if matches!(action, HubAction::NewPane { .. }) {
            return false;
        }
        self.base.get_or_insert_with(|| snapshot.clone());
        self.patches.insert(id, action.clone());
        apply_patch(snapshot, action)
    }

    pub(super) fn rebase(&mut self, snapshot: &mut StatusSnapshot) {
        if self.patches.is_empty() {
            return;
        }
        self.base = Some(snapshot.clone());
        for action in self.patches.values() {
            apply_patch(snapshot, action);
        }
    }

    pub(super) fn finish(
        &mut self,
        snapshot: &mut StatusSnapshot,
        id: u64,
        failed: bool,
    ) -> Option<String> {
        let note = self.notes.remove(&id)?;
        if failed {
            if self.patches.remove(&id).is_some()
                && let Some(base) = self.base.take()
            {
                *snapshot = base;
                self.rebase(snapshot);
            }
        } else {
            self.commit(id);
        }
        Some(note)
    }

    fn commit(&mut self, id: u64) {
        let Some(action) = self.patches.remove(&id) else {
            return;
        };
        // A successful rename/removal also consumes the source name. If
        // its creator replies later, replaying it would resurrect that name.
        if let HubAction::Rename { session, .. } | HubAction::Rm { session } = &action
            && let Some((&source, _)) = self
                .patches
                .range(..id)
                .rev()
                .find(|(_, prior)| resulting_session(prior).as_ref() == Some(session))
        {
            self.commit(source);
        }
        if self.patches.is_empty() {
            self.base = None;
        } else if let Some(base) = &mut self.base {
            apply_patch(base, &action);
        }
    }
}

pub(super) fn resulting_session(action: &HubAction) -> Option<String> {
    match action {
        HubAction::Create { session, .. } => Some(session.clone()),
        HubAction::Rename { session, new_name } => {
            Some(display_session(split_session_display(session).0, new_name))
        }
        _ => None,
    }
}

fn apply_patch(snapshot: &mut StatusSnapshot, action: &HubAction) -> bool {
    match action {
        HubAction::RmTerminal { hc_id } => prune_terminal(snapshot, hc_id),
        HubAction::Rm { session } if !session.is_empty() => {
            snapshot.entries.retain(|e| e.session != *session);
            snapshot.session_panes.remove(session);
            snapshot.session_tabs.remove(session);
            true
        }
        HubAction::Create { session, .. } if !session.is_empty() => {
            if !snapshot
                .entries
                .iter()
                .any(|e| e.section == "session" && e.session == *session)
            {
                snapshot.entries.push(StatusEntry {
                    key: format!("session:{session}"),
                    section: "session".to_owned(),
                    state: "detached".to_owned(),
                    session: session.clone(),
                    ..StatusEntry::default()
                });
            }
            snapshot.session_panes.entry(session.clone()).or_default();
            true
        }
        HubAction::Rename { session, new_name } if !session.is_empty() && !new_name.is_empty() => {
            let new_sess = display_session(split_session_display(session).0, new_name);
            if new_sess == *session {
                return false;
            }
            // An event-driven snapshot may already contain the destination.
            // Prefer its real row and layout over a replayed Create stub.
            let mut has_destination = snapshot
                .entries
                .iter()
                .any(|e| e.section == "session" && e.session == new_sess);
            snapshot.entries.retain_mut(|entry| {
                if entry.session != *session {
                    return true;
                }
                if entry.section == "session" {
                    if has_destination {
                        return false;
                    }
                    entry.key = format!("session:{new_sess}");
                    has_destination = true;
                }
                entry.session.clone_from(&new_sess);
                true
            });
            if snapshot.current_session == *session {
                snapshot.current_session.clone_from(&new_sess);
            }
            if let Some(mut panes) = snapshot.session_panes.remove(session)
                && snapshot
                    .session_panes
                    .get(&new_sess)
                    .is_none_or(Vec::is_empty)
            {
                for pane in &mut panes {
                    pane.session.clone_from(&new_sess);
                }
                snapshot.session_panes.insert(new_sess.clone(), panes);
            }
            if let Some(tabs) = snapshot.session_tabs.remove(session)
                && snapshot
                    .session_tabs
                    .get(&new_sess)
                    .is_none_or(Vec::is_empty)
            {
                snapshot.session_tabs.insert(new_sess, tabs);
            }
            true
        }
        HubAction::SetHidden { session, hidden } if !session.is_empty() => {
            let mut changed = false;
            for entry in &mut snapshot.entries {
                if entry.section == "session"
                    && entry.session == *session
                    && entry.hidden != *hidden
                {
                    entry.hidden = *hidden;
                    changed = true;
                }
            }
            if *hidden {
                let before = snapshot.entries.len();
                snapshot.entries.retain(|e| {
                    e.section != "osc"
                        || e.session != *session
                        || crate::protocol::hidden_osc_is_attention(&e.state, e.unseen)
                });
                if snapshot.entries.len() != before {
                    changed = true;
                }
            }
            changed
        }
        HubAction::SetShowHidden { show_hidden } if snapshot.show_hidden != *show_hidden => {
            snapshot.show_hidden = *show_hidden;
            true
        }
        _ => false,
    }
}

fn prune_terminal(snapshot: &mut StatusSnapshot, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    snapshot
        .entries
        .retain(|e| e.section == "session" || e.hc_id != target);
    let mut emptied: HashSet<String> = HashSet::new();
    snapshot.session_panes.retain(|sess, panes| {
        let had = !panes.is_empty();
        panes.retain(|p| p.hc_id != target);
        if had && panes.is_empty() {
            emptied.insert(sess.clone());
            false
        } else {
            true
        }
    });
    snapshot.session_tabs.retain(|sess, tabs| {
        if emptied.contains(sess) {
            return false;
        }
        for tab in tabs.iter_mut() {
            // The tile planner prunes missing leaves. Keep the rest of the
            // split topology intact while waiting for the new layout.
            tab.panes.retain(|id| id != target);
            if tab.active_hc_id == target {
                tab.active_hc_id = tab.panes.first().cloned().unwrap_or_default();
            }
        }
        tabs.retain(|t| !t.panes.is_empty());
        !tabs.is_empty()
    });
    if !emptied.is_empty() {
        snapshot
            .entries
            .retain(|e| !(e.section == "session" && emptied.contains(&e.session)));
    }
    true
}
