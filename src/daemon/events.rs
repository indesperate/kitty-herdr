use crate::daemon::store::{
    qualify_address, term_is_live_with_pid, term_is_task, term_label_session, term_root_state,
};
use crate::protocol::addr_machine;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const RECENT_RESTART_TTL: Duration = Duration::from_secs(5);

fn is_urgent_state(state: &str) -> bool {
    matches!(state, "blocked" | "error")
}

fn is_bar_status_event(etype: &str) -> bool {
    matches!(
        etype,
        "created" | "status" | "finished" | "removed" | "labels"
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum EventAction {
    Bell(String),
    Restarted(String),
    Resync,
    UiDirty {
        bar: bool,
    },
    DocChanged {
        name: String,
        machine: Option<String>,
    },
    DocsMissed,
    AutoLabel {
        addr: String,
        session: String,
    },
}

#[derive(Default)]
pub struct EventTracker {
    task_addrs: HashSet<String>,
    session_by_addr: HashMap<String, String>,
    last_urgent: HashMap<String, String>,
    lost_at: HashMap<String, Instant>,
    recently_restarted: HashMap<String, Instant>,
    pub pending_recovery: bool,
}

impl EventTracker {
    pub fn session_for_addr(&self, addr: &str) -> Option<&str> {
        self.session_by_addr.get(addr).map(String::as_str)
    }

    pub fn is_lost_or_restarted(&mut self, addr: &str, now: Instant) -> bool {
        if self.lost_at.contains_key(addr) {
            return true;
        }
        if let Some(&ts) = self.recently_restarted.get(addr) {
            if now.duration_since(ts) <= RECENT_RESTART_TTL {
                return true;
            }
            self.recently_restarted.remove(addr);
        }
        false
    }

    fn forget_addr(&mut self, addr: &str, include_recent: bool) {
        self.task_addrs.remove(addr);
        self.session_by_addr.remove(addr);
        self.last_urgent.remove(addr);
        self.lost_at.remove(addr);
        if include_recent {
            self.recently_restarted.remove(addr);
        }
    }

    fn note_restart(&mut self, addr: &str, now: Instant, out: &mut Vec<EventAction>) {
        self.recently_restarted
            .retain(|_, ts| now.duration_since(*ts) <= RECENT_RESTART_TTL);
        self.lost_at.remove(addr);
        self.recently_restarted.insert(addr.to_owned(), now);
        out.push(EventAction::Restarted(addr.to_owned()));
    }

    fn check_urgent(&mut self, addr: &str, data: &Value, out: &mut Vec<EventAction>) {
        let state = term_root_state(data);
        if is_urgent_state(state) {
            if self.last_urgent.get(addr).map(String::as_str) != Some(state) {
                self.last_urgent.insert(addr.to_owned(), state.to_owned());
                out.push(EventAction::Bell(addr.to_owned()));
            }
        } else {
            self.last_urgent.remove(addr);
        }
    }

    fn seed_terminal(&mut self, term: &Value, track_urgent: bool) {
        let Some(addr) = term
            .get("address")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty())
        else {
            return;
        };
        if term_is_task(term) {
            self.task_addrs.insert(addr.to_owned());
        } else {
            self.task_addrs.remove(addr);
        }
        if let Some(sess) = term_label_session(term) {
            self.session_by_addr
                .insert(addr.to_owned(), sess.to_owned());
        } else {
            self.session_by_addr.remove(addr);
        }
        if track_urgent {
            let state = term_root_state(term);
            if is_urgent_state(state) {
                self.last_urgent.insert(addr.to_owned(), state.to_owned());
            } else {
                self.last_urgent.remove(addr);
            }
        }
    }

    fn seed_snapshot(
        &mut self,
        terminals: &[Value],
        is_resync: bool,
        now: Instant,
        out: &mut Vec<EventAction>,
    ) {
        let mut live_addrs = HashSet::new();
        let mut present_addrs = HashSet::new();
        let mut restarted = Vec::new();

        for term in terminals {
            let Some(addr) = term
                .get("address")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty())
            else {
                continue;
            };
            present_addrs.insert(addr.to_owned());
            self.seed_terminal(term, true);
            if term.get("state").and_then(Value::as_str) == Some("live") {
                live_addrs.insert(addr.to_owned());
                if term.get("pid").is_some_and(|p| !p.is_null()) && self.lost_at.contains_key(addr)
                {
                    restarted.push(addr.to_owned());
                }
            }
        }

        let mut tracked: HashSet<String> = HashSet::new();
        tracked.extend(self.session_by_addr.keys().cloned());
        tracked.extend(self.task_addrs.iter().cloned());
        tracked.extend(self.last_urgent.keys().cloned());
        tracked.extend(self.lost_at.keys().cloned());
        for stale in tracked {
            if !present_addrs.contains(&stale) {
                self.forget_addr(&stale, false);
            }
        }

        for addr in restarted {
            self.note_restart(&addr, now, out);
        }
        if is_resync && !live_addrs.is_empty() {
            out.push(EventAction::Resync);
        }
    }

    pub fn handle_message(
        &mut self,
        msg: &Value,
        is_reconnect: bool,
        now: Instant,
    ) -> Vec<EventAction> {
        let mut out = Vec::new();
        if msg.get("result").is_some() && msg.get("id").and_then(Value::as_u64) == Some(1) {
            let terms = msg
                .get("result")
                .and_then(|r| r.get("terminals"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if is_reconnect {
                out.push(EventAction::DocsMissed);
            }
            self.seed_snapshot(terms, is_reconnect, now, &mut out);
            if is_reconnect {
                out.push(EventAction::UiDirty { bar: true });
            }
            return out;
        }

        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params");
        if method == "missed" {
            let terms = params
                .and_then(|p| p.get("terminals"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            out.push(EventAction::DocsMissed);
            self.seed_snapshot(terms, true, now, &mut out);
            out.push(EventAction::UiDirty { bar: true });
            return out;
        }
        if method != "event" {
            return out;
        }

        let etype = params
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let addr = params
            .and_then(|p| p.get("terminal"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let empty = Value::Object(Default::default());
        let data = params
            .and_then(|p| p.get("data"))
            .filter(|v| v.is_object())
            .unwrap_or(&empty);

        let mut recovered = false;
        match etype {
            "doc" => {
                let doc_name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let machine = params
                    .and_then(|p| p.get("machine"))
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned);
                if !doc_name.is_empty() {
                    out.push(EventAction::DocChanged {
                        name: doc_name,
                        machine,
                    });
                }
            }
            "created" => {
                self.seed_terminal(data, false);
                if term_label_session(data).is_none()
                    && let Some(raw_parent) = data
                        .get("parent")
                        .and_then(Value::as_str)
                        .filter(|p| !p.is_empty())
                {
                    let parent_addr = qualify_address(raw_parent, addr_machine(addr));
                    if let Some(parent_sess) = self.session_by_addr.get(&parent_addr).cloned() {
                        self.session_by_addr
                            .insert(addr.to_owned(), parent_sess.clone());
                        out.push(EventAction::AutoLabel {
                            addr: addr.to_owned(),
                            session: parent_sess,
                        });
                    }
                }
                self.check_urgent(addr, data, &mut out);
                if addr_machine(addr).is_some()
                    && self.pending_recovery
                    && term_is_live_with_pid(data)
                {
                    self.note_restart(addr, now, &mut out);
                    recovered = true;
                }
            }
            "labels" => {
                if let Some(sess) = term_label_session(data) {
                    self.session_by_addr
                        .insert(addr.to_owned(), sess.to_owned());
                } else {
                    self.session_by_addr.remove(addr);
                }
            }
            "status" => {
                self.check_urgent(addr, data, &mut out);
            }
            "lost" => {
                self.lost_at.insert(addr.to_owned(), now);
            }
            "restarted" => {
                self.seed_terminal(data, false);
                self.note_restart(addr, now, &mut out);
                recovered = true;
            }
            "finished" => {
                let was_task = self.task_addrs.contains(addr);
                self.lost_at.remove(addr);
                self.last_urgent.remove(addr);
                let exit_code = data.get("exit_code").and_then(Value::as_i64);
                if was_task && !matches!(exit_code, None | Some(0)) {
                    out.push(EventAction::Bell(addr.to_owned()));
                }
            }
            "removed" => {
                self.forget_addr(addr, true);
            }
            _ => {}
        }

        if !recovered
            && addr_machine(addr).is_some()
            && matches!(etype, "foreground" | "status" | "title" | "size")
            && self.pending_recovery
        {
            out.push(EventAction::Resync);
        }

        out.push(EventAction::UiDirty {
            bar: is_bar_status_event(etype),
        });
        out
    }
}
