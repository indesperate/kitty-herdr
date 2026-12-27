use crate::hub::model::{
    MACHINE_LOCAL, MachineItem, PrimaryOscIndex, entry_machine, inspector_pane_rank,
    session_highest_status,
};
use crate::protocol::{StatusEntry, StatusSnapshot, collapse_ws};
use crate::session::{display_session, split_session_display, validate_session_name};
use crate::theme as T;
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{Atom, CaseMatching, Normalization, Pattern},
};
use ratatui::{style::Color, text::Span};
use std::collections::{HashMap, HashSet};

const MAX_SEARCH_RESULTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateSpec {
    pub machine: Option<String>,
    pub name: String,
    pub explicit_host: bool,
}

impl CreateSpec {
    pub fn full_session(&self) -> String {
        display_session(self.machine.as_deref(), &self.name)
    }

    pub fn machine_key(&self) -> &str {
        self.machine.as_deref().unwrap_or(MACHINE_LOCAL)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchTarget {
    Session {
        session: String,
    },
    Pane {
        session: String,
        pane: Box<StatusEntry>,
    },
    /// Empty connected machine placeholder row: creates and opens a new random session on `machine`.
    NewOnMachine {
        machine: Option<String>,
    },
    Create(CreateSpec),
}

#[derive(Debug, Clone)]
pub struct SearchItem {
    pub key: String,
    pub target: SearchTarget,
    pub session_entry: StatusEntry,
    pub preview_pane: Option<StatusEntry>,
    pub pulsing: bool,
    score: i64,
}

impl SearchItem {
    fn session_name(&self) -> &str {
        match &self.target {
            SearchTarget::Session { session } | SearchTarget::Pane { session, .. } => session,
            SearchTarget::NewOnMachine { .. } => "",
            SearchTarget::Create(spec) => &spec.name,
        }
    }

    pub fn machine_key(&self) -> &str {
        match &self.target {
            SearchTarget::Session { .. } | SearchTarget::Pane { .. } => {
                entry_machine(&self.session_entry)
            }
            SearchTarget::NewOnMachine { machine } => machine.as_deref().unwrap_or(MACHINE_LOCAL),
            SearchTarget::Create(spec) => spec.machine_key(),
        }
    }

    pub fn is_create(&self) -> bool {
        matches!(self.target, SearchTarget::Create(_))
    }

    #[cfg(test)]
    pub fn is_deep_pane(&self) -> bool {
        matches!(self.target, SearchTarget::Pane { .. })
    }
}

/// Parse an inline create-by-typing specification from `raw_query`.
///
/// Supports either explicit `host:name` (locking the host when `host` matches `local` or any
/// connected machine) or plain `name` (targeting `target_machine`). Returns `None` when empty,
/// negative filter syntax (`!...`), invalid name, offline target machine, or exact duplicate.
fn parse_create_spec(
    raw_query: &str,
    target_machine: &str,
    machines: &[MachineItem],
    snapshot: &StatusSnapshot,
) -> Option<CreateSpec> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    let (machine, raw_name, explicit_host) =
        if let Some((host_raw, name_raw)) = trimmed.split_once(':') {
            let host_tok = host_raw.trim();
            let name_tok = name_raw.trim();
            if host_tok.is_empty() || name_tok.is_empty() || name_tok.contains(':') {
                return None;
            }
            let matched = machines.iter().find(|m| {
                m.state == "connected"
                    && (m.label.eq_ignore_ascii_case(host_tok)
                        || (!m.key.is_empty() && m.key.eq_ignore_ascii_case(host_tok)))
            })?;
            let mach = (!matched.key.is_empty()).then(|| matched.key.clone());
            (mach, name_tok, true)
        } else {
            let online = machines
                .iter()
                .find(|m| m.key == target_machine && m.state == "connected")
                .or_else(|| machines.iter().find(|m| m.state == "connected"));
            let mach = online
                .and_then(|m| (!m.key.is_empty()).then(|| m.key.clone()))
                .or_else(|| {
                    (!target_machine.is_empty()
                        && !snapshot
                            .machines
                            .iter()
                            .any(|(n, st)| n == target_machine && st != "connected"))
                    .then(|| target_machine.to_owned())
                });
            if let Some(ref m) = mach
                && snapshot
                    .machines
                    .iter()
                    .any(|(n, st)| n == m && st != "connected")
            {
                return None;
            }
            (mach, trimmed, false)
        };

    let valid_name = validate_session_name(raw_name).ok()?;
    let full = display_session(machine.as_deref(), &valid_name);
    let duplicate = snapshot
        .entries
        .iter()
        .any(|e| e.section == "session" && e.session.eq_ignore_ascii_case(&full));
    if duplicate {
        return None;
    }

    Some(CreateSpec {
        machine,
        name: valid_name,
        explicit_host,
    })
}

struct MatcherScratch {
    matcher: Matcher,
    char_buf: Vec<char>,
    idx_buf: Vec<u32>,
    sess_hits_buf: Vec<u32>,
}

impl Default for MatcherScratch {
    fn default() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            char_buf: Vec::with_capacity(128),
            idx_buf: Vec::with_capacity(32),
            sess_hits_buf: Vec::with_capacity(32),
        }
    }
}

#[derive(Default)]
pub struct SearchEngine {
    scratch: MatcherScratch,
    cached_pattern: Option<(String, Pattern, bool)>,
}

impl std::fmt::Debug for SearchEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchEngine").finish_non_exhaustive()
    }
}

fn urgency_bonus(state: &str, unseen: bool) -> i64 {
    match state {
        "blocked" => 50,
        "error" => 45,
        "done" if unseen => 35,
        "working" => 20,
        "done" => 8,
        _ => 0,
    }
}

/// Ordered panes for `session` following `session_tabs` layout order first, then any orphan live panes.
fn ordered_session_panes<'a>(
    session: &str,
    snapshot: &'a StatusSnapshot,
) -> Vec<(&'a StatusEntry, bool)> {
    let Some(panes) = snapshot.session_panes.get(session) else {
        return Vec::new();
    };
    let by_hc: HashMap<&str, &'a StatusEntry> = panes
        .iter()
        .filter(|p| !p.hc_id.is_empty())
        .map(|p| (p.hc_id.as_str(), p))
        .collect();
    let mut out = Vec::with_capacity(panes.len());
    let mut seen = HashSet::with_capacity(panes.len());
    if let Some(tabs) = snapshot.session_tabs.get(session) {
        for tab in tabs {
            for hc in &tab.panes {
                if let Some(&p) = by_hc.get(hc.as_str())
                    && seen.insert(hc.as_str())
                {
                    out.push((p, hc == &tab.active_hc_id));
                }
            }
        }
    }
    for p in panes {
        if !p.hc_id.is_empty() && seen.insert(p.hc_id.as_str()) {
            out.push((p, false));
        }
    }
    out
}

/// Pick the default Peek pane for a Session row using the same priority as `resolve_inspected_pane`.
pub fn default_session_pane<'a>(
    session: &str,
    snapshot: &'a StatusSnapshot,
    osc_by_hc: &HashMap<&str, &'a StatusEntry>,
) -> Option<&'a StatusEntry> {
    ordered_session_panes(session, snapshot)
        .into_iter()
        .min_by_key(|(pane, is_active)| {
            let osc = osc_by_hc.get(pane.hc_id.as_str()).copied();
            std::cmp::Reverse(inspector_pane_rank(osc, Some(pane), *is_active))
        })
        .map(|(pane, _)| pane)
}

fn effective_pane_app(pane: &StatusEntry) -> String {
    let app = collapse_ws(&pane.app);
    if !app.is_empty() {
        return app;
    }
    let title = collapse_ws(&pane.title);
    if !title.is_empty()
        && title != pane.hc_id
        && !T::is_shell_program(&title)
        && !T::is_title_dir_path(&title)
        && let Some(cmd) = T::first_command_token(&title)
    {
        return cmd.to_owned();
    }
    String::new()
}

impl MatcherScratch {
    fn score_atom_on_field(&mut self, atom: &Atom, text: &str, is_path: bool) -> Option<u16> {
        self.matcher.config = if is_path {
            Config::DEFAULT.match_paths()
        } else {
            Config::DEFAULT
        };
        let hay = Utf32Str::new(text, &mut self.char_buf);
        atom.score(hay, &mut self.matcher)
    }

    fn eval_atoms_on_fields(
        &mut self,
        atoms: &[Atom],
        fields: &[(i64, &str, bool)],
    ) -> Option<i64> {
        let mut total = 0i64;
        for atom in atoms {
            if atom.negative {
                let passes_all = fields.iter().filter(|(_, text, _)| !text.is_empty()).all(
                    |(_, text, is_path)| self.score_atom_on_field(atom, text, *is_path).is_some(),
                );
                if !passes_all {
                    return None;
                }
            } else {
                let mut best: Option<i64> = None;
                for &(weight, text, is_path) in fields {
                    if text.is_empty() {
                        continue;
                    }
                    if let Some(raw) = self.score_atom_on_field(atom, text, is_path) {
                        let weighted = i64::from(raw) + weight;
                        best = Some(best.map_or(weighted, |cur| cur.max(weighted)));
                    }
                }
                total += best?;
            }
        }
        Some(total)
    }

    fn negative_atom_hits_text(&mut self, atom: &Atom, text: &str, is_path: bool) -> bool {
        !text.is_empty() && self.score_atom_on_field(atom, text, is_path).is_none()
    }
}

impl SearchEngine {
    fn ensure_pattern(&mut self, raw_query: &str) {
        if self
            .cached_pattern
            .as_ref()
            .is_none_or(|(q, _, _)| q != raw_query)
        {
            let pattern = Pattern::parse(raw_query, CaseMatching::Smart, Normalization::Smart);
            let has_positive = pattern.atoms.iter().any(|a| !a.negative);
            self.cached_pattern = Some((raw_query.to_owned(), pattern, has_positive));
        }
    }

    fn search(&mut self, raw_query: &str, snapshot: &StatusSnapshot) -> Vec<SearchItem> {
        self.ensure_pattern(raw_query);
        let (_, pattern, has_positive) = self.cached_pattern.as_ref().expect("cached pattern");
        let has_positive = *has_positive;
        let atoms = &pattern.atoms;
        let scratch = &mut self.scratch;

        let offline_machines: HashSet<&str> = snapshot
            .machines
            .iter()
            .filter(|(_, st)| st != "connected")
            .map(|(m, _)| m.as_str())
            .collect();
        let osc_index = PrimaryOscIndex::build(&snapshot.entries);

        let mut items: Vec<SearchItem> = Vec::new();

        for sess in snapshot.entries.iter().filter(|e| e.section == "session") {
            let (machine_opt, short_name) = split_session_display(&sess.session);
            let is_remote = machine_opt.is_some();
            if machine_opt.is_some_and(|m| offline_machines.contains(m)) && sess.state != "open" {
                continue;
            }
            let is_open = sess.state == "open";
            let is_tucked_hidden = sess.is_tucked_hidden();
            let sess_st = session_highest_status(sess);
            let sess_pulsing = T::is_pulsing_state(sess_st);
            let sess_unseen = osc_index.unseen_sessions.contains(sess.session.as_str());
            let sess_urg = urgency_bonus(sess_st, sess_unseen);
            let def_pane = default_session_pane(&sess.session, snapshot, &osc_index.by_hc).cloned();

            if atoms.is_empty() {
                if is_tucked_hidden && !snapshot.show_hidden {
                    continue;
                }
                let open_bonus = if is_open { 12 } else { 0 };
                let current_offset = if !snapshot.current_session.is_empty()
                    && sess.session == snapshot.current_session
                {
                    -6
                } else {
                    0
                };
                let hidden_offset = if is_tucked_hidden { -15 } else { 0 };
                items.push(SearchItem {
                    key: format!("sess:{}", sess.session),
                    target: SearchTarget::Session {
                        session: sess.session.clone(),
                    },
                    session_entry: sess.clone(),
                    preview_pane: def_pane,
                    pulsing: sess_pulsing,
                    score: sess_urg + open_bonus + current_offset + hidden_offset,
                });
                continue;
            }

            // Purely negative query (e.g. `!deploy`) should still hide tucked daemons unless `.` is ON.
            if !has_positive && is_tucked_hidden && !snapshot.show_hidden {
                continue;
            }

            let host_label = machine_opt.unwrap_or("local");
            let host_slug = format!("{host_label}:{short_name}");
            let id_fields = [
                (24, short_name, false),
                (20, host_slug.as_str(), false),
                (16, host_label, false),
            ];
            let sess_id_score = scratch.eval_atoms_on_fields(atoms, &id_fields);

            let ordered_panes = ordered_session_panes(&sess.session, snapshot);
            let any_neg_hits_pane = atoms.iter().filter(|a| a.negative).any(|neg_atom| {
                ordered_panes.iter().any(|(p, _)| {
                    let eff_app = effective_pane_app(p);
                    let osc = osc_index.by_hc.get(p.hc_id.as_str()).copied();
                    let msg = osc.map_or(p.msg.as_str(), |o| o.msg.as_str());
                    let short_cwd = if p.cwd.is_empty() {
                        String::new()
                    } else {
                        T::short_cwd(&p.cwd, 64, is_remote)
                    };
                    scratch.negative_atom_hits_text(neg_atom, &eff_app, false)
                        || scratch.negative_atom_hits_text(neg_atom, &p.title, false)
                        || scratch.negative_atom_hits_text(neg_atom, msg, false)
                        || scratch.negative_atom_hits_text(neg_atom, &short_cwd, true)
                })
            });

            if let Some(id_score) = sess_id_score
                && !any_neg_hits_pane
            {
                let open_bonus = if is_open { 12 } else { 0 };
                let hidden_offset = if is_tucked_hidden { -8 } else { 0 };
                items.push(SearchItem {
                    key: format!("sess:{}", sess.session),
                    target: SearchTarget::Session {
                        session: sess.session.clone(),
                    },
                    session_entry: sess.clone(),
                    preview_pane: def_pane,
                    pulsing: sess_pulsing,
                    score: id_score + 25 + sess_urg + open_bonus + hidden_offset,
                });
                continue;
            }

            // Otherwise, evaluate deep panes across {Identity ∪ app ∪ title ∪ msg ∪ short_cwd}.
            for (pane, _) in ordered_panes {
                let osc = osc_index.by_hc.get(pane.hc_id.as_str()).copied();
                let eff_app = effective_pane_app(pane);
                let osc_title = osc.map_or("", |o| o.title.as_str());
                let msg = osc.map_or(pane.msg.as_str(), |o| o.msg.as_str());
                let short_cwd = if pane.cwd.is_empty() {
                    String::new()
                } else {
                    T::short_cwd(&pane.cwd, 64, is_remote)
                };
                let pane_fields = [
                    (24, short_name, false),
                    (20, host_slug.as_str(), false),
                    (16, host_label, false),
                    (14, eff_app.as_str(), false),
                    (10, pane.title.as_str(), false),
                    (10, osc_title, false),
                    (8, msg, false),
                    (4, short_cwd.as_str(), true),
                ];
                if let Some(pscore) = scratch.eval_atoms_on_fields(atoms, &pane_fields) {
                    let (p_state, p_unseen) = match osc {
                        Some(o) => (o.state.as_str(), o.is_unseen_attention()),
                        None => (pane.state.as_str(), pane.unseen),
                    };
                    let open_bonus = if is_open { 10 } else { 0 };
                    let hidden_offset = if is_tucked_hidden { -8 } else { 0 };
                    items.push(SearchItem {
                        key: format!("pane:{}", pane.hc_id),
                        target: SearchTarget::Pane {
                            session: sess.session.clone(),
                            pane: Box::new(pane.clone()),
                        },
                        session_entry: sess.clone(),
                        preview_pane: Some(pane.clone()),
                        pulsing: T::is_pulsing_state(p_state),
                        score: pscore
                            + urgency_bonus(p_state, p_unseen)
                            + open_bonus
                            + hidden_offset,
                    });
                }
            }
        }

        items.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.session_name().cmp(b.session_name()))
                .then_with(|| a.key.cmp(&b.key))
        });
        items.truncate(MAX_SEARCH_RESULTS);
        items
    }

    pub fn has_positive_atoms(&mut self, raw_query: &str) -> bool {
        if raw_query.trim().is_empty() {
            return false;
        }
        self.ensure_pattern(raw_query);
        self.cached_pattern
            .as_ref()
            .is_some_and(|(_, _, has_positive)| *has_positive)
    }

    pub fn eval_query_on_fields(
        &mut self,
        raw_query: &str,
        fields: &[(i64, &str, bool)],
    ) -> Option<i64> {
        if raw_query.trim().is_empty() {
            return Some(0);
        }
        self.ensure_pattern(raw_query);
        let (_, pattern, _) = self.cached_pattern.as_ref().expect("cached pattern");
        if pattern.atoms.is_empty() {
            return Some(0);
        }
        self.scratch.eval_atoms_on_fields(&pattern.atoms, fields)
    }

    /// Machine-grouped search results (`local`, then connected remote hosts) followed by an
    /// optional inline `SearchTarget::Create` row when `raw_query` names a non-existent session.
    /// Connected machines with zero visible sessions emit a `SearchTarget::NewOnMachine` row so
    /// every online host stays visible and actionable with at least one entry.
    pub fn search_grouped(
        &mut self,
        raw_query: &str,
        target_machine: &str,
        machines: &[MachineItem],
        snapshot: &StatusSnapshot,
    ) -> (Vec<SearchItem>, Option<CreateSpec>) {
        let raw_items = self.search(raw_query, snapshot);
        let machine_order: HashMap<&str, usize> = machines
            .iter()
            .enumerate()
            .map(|(i, m)| (m.key.as_str(), i))
            .collect();

        let mut grouped = raw_items;
        let query_empty = raw_query.trim().is_empty();
        let mut present_machines: HashSet<String> = grouped
            .iter()
            .map(|it| it.machine_key().to_owned())
            .collect();
        for m in machines.iter().filter(|m| m.state == "connected") {
            if present_machines.contains(m.key.as_str()) {
                continue;
            }
            let include = query_empty
                || self
                    .eval_query_on_fields(raw_query, &[(16, m.label.as_str(), false)])
                    .is_some();
            if include {
                present_machines.insert(m.key.clone());
                grouped.push(SearchItem {
                    key: format!("new:{}", m.key),
                    target: SearchTarget::NewOnMachine {
                        machine: (!m.key.is_empty()).then(|| m.key.clone()),
                    },
                    session_entry: StatusEntry::default(),
                    preview_pane: None,
                    pulsing: false,
                    score: 0,
                });
            }
        }

        grouped.sort_by(|a, b| {
            let ma = machine_order
                .get(a.machine_key())
                .copied()
                .unwrap_or(usize::MAX);
            let mb = machine_order
                .get(b.machine_key())
                .copied()
                .unwrap_or(usize::MAX);
            let ta = u8::from(a.session_entry.is_tucked_hidden());
            let tb = u8::from(b.session_entry.is_tucked_hidden());
            ma.cmp(&mb)
                .then_with(|| ta.cmp(&tb))
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| a.session_name().cmp(b.session_name()))
                .then_with(|| a.key.cmp(&b.key))
        });

        let create_spec = parse_create_spec(raw_query, target_machine, machines, snapshot);
        if let Some(ref spec) = create_spec {
            grouped.push(SearchItem {
                key: format!("create:{}", spec.full_session()),
                target: SearchTarget::Create(spec.clone()),
                session_entry: StatusEntry::default(),
                preview_pane: None,
                pulsing: false,
                score: i64::MIN,
            });
        }
        (grouped, create_spec)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HighlightStyle {
    pub normal_fg: Color,
    pub match_fg: Color,
    pub bg: Option<Color>,
    pub base_bold: bool,
}

impl SearchEngine {
    /// Build styled spans for `text`, highlighting characters matched by positive atoms in `raw_query`.
    pub fn highlight_spans(
        &mut self,
        raw_query: &str,
        text: &str,
        is_path: bool,
        style: HighlightStyle,
    ) -> Vec<Span<'static>> {
        if text.is_empty() {
            return Vec::new();
        }
        if raw_query.trim().is_empty() {
            return vec![T::span_styled(
                text.to_owned(),
                Some(style.normal_fg),
                style.bg,
                style.base_bold,
            )];
        }
        self.ensure_pattern(raw_query);
        let (_, pattern, has_positive) = self.cached_pattern.as_ref().expect("cached pattern");
        if !*has_positive {
            return vec![T::span_styled(
                text.to_owned(),
                Some(style.normal_fg),
                style.bg,
                style.base_bold,
            )];
        }
        let scratch = &mut self.scratch;
        scratch.idx_buf.clear();
        scratch.matcher.config = if is_path {
            Config::DEFAULT.match_paths()
        } else {
            Config::DEFAULT
        };
        for atom in pattern.atoms.iter().filter(|a| !a.negative) {
            let hay = Utf32Str::new(text, &mut scratch.char_buf);
            let _ = atom.indices(hay, &mut scratch.matcher, &mut scratch.idx_buf);
        }
        scratch.idx_buf.sort_unstable();
        scratch.idx_buf.dedup();
        spans_from_hit_indices(text, &scratch.idx_buf, style)
    }

    /// Highlight `sess` displayed without an inline `host:` prefix (under a machine header or in
    /// compact Activity rows) so single-slug queries spanning `host:session` (e.g. `"vapi"` on
    /// `vps:api`) still highlight `api`.
    pub fn highlight_session_under_host(
        &mut self,
        raw_query: &str,
        host_txt: &str,
        sess: &str,
        sess_style: HighlightStyle,
    ) -> Vec<Span<'static>> {
        if sess.is_empty() {
            return Vec::new();
        }
        if raw_query.trim().is_empty() {
            return vec![T::span_styled(
                sess.to_owned(),
                Some(sess_style.normal_fg),
                sess_style.bg,
                sess_style.base_bold,
            )];
        }
        self.ensure_pattern(raw_query);
        let (_, pattern, has_positive) = self.cached_pattern.as_ref().expect("cached pattern");
        if !*has_positive {
            return vec![T::span_styled(
                sess.to_owned(),
                Some(sess_style.normal_fg),
                sess_style.bg,
                sess_style.base_bold,
            )];
        }
        let scratch = &mut self.scratch;
        scratch.matcher.config = Config::DEFAULT;
        scratch.sess_hits_buf.clear();
        let mut combined: Option<(u32, String)> = None;

        for atom in pattern.atoms.iter().filter(|a| !a.negative) {
            scratch.idx_buf.clear();
            let h_hay = Utf32Str::new(host_txt, &mut scratch.char_buf);
            let h_ok = atom
                .indices(h_hay, &mut scratch.matcher, &mut scratch.idx_buf)
                .is_some();

            scratch.idx_buf.clear();
            let s_hay = Utf32Str::new(sess, &mut scratch.char_buf);
            let s_ok = atom
                .indices(s_hay, &mut scratch.matcher, &mut scratch.idx_buf)
                .is_some();
            if s_ok {
                scratch.sess_hits_buf.extend_from_slice(&scratch.idx_buf);
            }

            if !h_ok && !s_ok {
                let (host_chars, comb) = combined.get_or_insert_with(|| {
                    (
                        host_txt.chars().count() as u32,
                        format!("{host_txt}:{sess}"),
                    )
                });
                scratch.idx_buf.clear();
                let c_hay = Utf32Str::new(comb, &mut scratch.char_buf);
                if atom
                    .indices(c_hay, &mut scratch.matcher, &mut scratch.idx_buf)
                    .is_some()
                {
                    for &idx in &scratch.idx_buf {
                        if idx > *host_chars {
                            scratch.sess_hits_buf.push(idx - *host_chars - 1);
                        }
                    }
                }
            }
        }

        scratch.sess_hits_buf.sort_unstable();
        scratch.sess_hits_buf.dedup();
        spans_from_hit_indices(sess, &scratch.sess_hits_buf, sess_style)
    }
}

fn spans_from_hit_indices(text: &str, hits: &[u32], style: HighlightStyle) -> Vec<Span<'static>> {
    if text.is_empty() {
        return Vec::new();
    }
    if hits.is_empty() {
        return vec![T::span_styled(
            text.to_owned(),
            Some(style.normal_fg),
            style.bg,
            style.base_bold,
        )];
    }

    let mut spans = Vec::new();
    let mut cur_run = String::new();
    let mut cur_matched: Option<bool> = None;
    let mut hit_cursor = 0usize;

    for (c_idx, ch) in text.chars().enumerate() {
        while hit_cursor < hits.len() && (hits[hit_cursor] as usize) < c_idx {
            hit_cursor += 1;
        }
        let is_hit = hit_cursor < hits.len() && (hits[hit_cursor] as usize) == c_idx;
        if cur_matched == Some(is_hit) {
            cur_run.push(ch);
        } else {
            if let Some(prev_hit) = cur_matched
                && !cur_run.is_empty()
            {
                spans.push(T::span_styled(
                    std::mem::take(&mut cur_run),
                    Some(if prev_hit {
                        style.match_fg
                    } else {
                        style.normal_fg
                    }),
                    style.bg,
                    if prev_hit { true } else { style.base_bold },
                ));
            }
            cur_run.push(ch);
            cur_matched = Some(is_hit);
        }
    }
    if let Some(prev_hit) = cur_matched
        && !cur_run.is_empty()
    {
        spans.push(T::span_styled(
            cur_run,
            Some(if prev_hit {
                style.match_fg
            } else {
                style.normal_fg
            }),
            style.bg,
            if prev_hit { true } else { style.base_bold },
        ));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::TabInfo;

    fn sample_multi_machine_snapshot() -> StatusSnapshot {
        let mut session_panes = HashMap::new();
        session_panes.insert(
            "kitty-herdr".to_owned(),
            vec![
                StatusEntry {
                    key: "pane:t1".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "nvim src/hub/state.rs".into(),
                    session: "kitty-herdr".into(),
                    cwd: "/home/alice/code/kitty-herdr".into(),
                    window_id: Some(1),
                    hc_id: "t1".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:t2".into(),
                    section: "pane".into(),
                    state: "done".into(),
                    app: "cargo".into(),
                    title: "cargo test".into(),
                    session: "kitty-herdr".into(),
                    cwd: "/home/alice/code/kitty-herdr".into(),
                    window_id: Some(2),
                    hc_id: "t2".into(),
                    unseen: true,
                    ..Default::default()
                },
            ],
        );
        session_panes.insert(
            "vps:api".to_owned(),
            vec![
                StatusEntry {
                    key: "pane:vps/t1".into(),
                    section: "pane".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "Fix OAuth refresh".into(),
                    msg: "Run migration?".into(),
                    session: "vps:api".into(),
                    cwd: "/srv/api-gateway".into(),
                    hc_id: "vps/t1".into(),
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "pane:vps/t2".into(),
                    section: "pane".into(),
                    state: "live".into(),
                    title: "btop".into(),
                    session: "vps:api".into(),
                    cwd: "/srv/api-gateway".into(),
                    hc_id: "vps/t2".into(),
                    ..Default::default()
                },
            ],
        );
        session_panes.insert(
            "vps:deploy".to_owned(),
            vec![StatusEntry {
                key: "pane:vps/t8".into(),
                section: "pane".into(),
                state: "live".into(),
                title: "lazygit".into(),
                session: "vps:deploy".into(),
                cwd: "/srv/infra".into(),
                hc_id: "vps/t8".into(),
                ..Default::default()
            }],
        );
        session_panes.insert(
            "redis-daemon".to_owned(),
            vec![StatusEntry {
                key: "pane:t9".into(),
                section: "pane".into(),
                state: "working".into(),
                app: "docker".into(),
                title: "docker compose up redis".into(),
                session: "redis-daemon".into(),
                cwd: "/home/alice/services/redis".into(),
                hc_id: "t9".into(),
                ..Default::default()
            }],
        );

        let mut session_tabs = HashMap::new();
        session_tabs.insert(
            "vps:api".to_owned(),
            vec![
                TabInfo {
                    panes: vec!["vps/t1".into()],
                    active_hc_id: "vps/t1".into(),
                    splits: None,
                },
                TabInfo {
                    panes: vec!["vps/t2".into()],
                    active_hc_id: "vps/t2".into(),
                    splits: None,
                },
            ],
        );

        StatusSnapshot {
            entries: vec![
                StatusEntry {
                    key: "osc:vps/t1:".into(),
                    section: "osc".into(),
                    state: "blocked".into(),
                    app: "claude".into(),
                    title: "Fix OAuth refresh".into(),
                    msg: "Run migration?".into(),
                    session: "vps:api".into(),
                    cwd: "/srv/api-gateway".into(),
                    hc_id: "vps/t1".into(),
                    unseen: true,
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:kitty-herdr".into(),
                    section: "session".into(),
                    state: "open".into(),
                    session: "kitty-herdr".into(),
                    cwd: "/home/alice/code/kitty-herdr".into(),
                    status_counts: vec![("done".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:api".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:api".into(),
                    cwd: "/srv/api-gateway".into(),
                    status_counts: vec![("blocked".into(), 1)],
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:vps:deploy".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "vps:deploy".into(),
                    cwd: "/srv/infra".into(),
                    ..Default::default()
                },
                StatusEntry {
                    key: "session:redis-daemon".into(),
                    section: "session".into(),
                    state: "detached".into(),
                    session: "redis-daemon".into(),
                    cwd: "/home/alice/services/redis".into(),
                    status_counts: vec![("working".into(), 1)],
                    hidden: true,
                    ..Default::default()
                },
            ],
            session_panes,
            session_tabs,
            machines: vec![("vps".into(), "connected".into())],
            error: String::new(),
            current_session: "kitty-herdr".into(),
            show_hidden: false,
        }
    }

    #[test]
    fn empty_query_shows_one_row_per_visible_session_and_tucks_hidden_daemons() {
        let snap = sample_multi_machine_snapshot();
        let mut engine = SearchEngine::default();
        let res = engine.search("", &snap);
        let keys: Vec<&str> = res.iter().map(|r| r.key.as_str()).collect();
        // Blocked `vps:api` ranks #1 ahead of open `kitty-herdr` and detached `vps:deploy`;
        // unattached hidden `redis-daemon` stays tucked when query is empty.
        assert_eq!(
            keys,
            vec!["sess:vps:api", "sess:kitty-herdr", "sess:vps:deploy"]
        );
        assert_eq!(
            res[0].preview_pane.as_ref().unwrap().hc_id,
            "vps/t1",
            "default session preview must pick the blocked pane"
        );
    }

    #[test]
    fn host_and_session_queries_collapse_to_single_session_row_without_pane_spam() {
        let snap = sample_multi_machine_snapshot();
        let mut engine = SearchEngine::default();

        let r_vps = engine.search("vp", &snap);
        assert_eq!(
            r_vps.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            vec!["sess:vps:api", "sess:vps:deploy"]
        );

        // `vps api` (and single-slug `vapi`) must return ONE Session row, never 2 pane rows!
        for q in ["vps api", "api vps", "vapi"] {
            let r_api = engine.search(q, &snap);
            assert_eq!(
                r_api.len(),
                1,
                "query {q:?} should collapse to 1 session row"
            );
            assert_eq!(r_api[0].key, "sess:vps:api");
            assert!(!r_api[0].is_deep_pane());
        }

        // Boundary initials `kh` matches `kitty-herdr` as 1 Session row.
        let r_kh = engine.search("kh", &snap);
        assert_eq!(r_kh[0].key, "sess:kitty-herdr");
        assert!(!r_kh[0].is_deep_pane());
    }

    #[test]
    fn deep_pane_queries_combine_host_session_app_title_cwd_and_fzf_negation() {
        let snap = sample_multi_machine_snapshot();
        let mut engine = SearchEngine::default();

        // `vps api btop` & `btop` pinpoint Tab 2 (`pane:vps/t2`).
        for q in ["btop", "vp btop", "vps api btop", "btop vp"] {
            let res = engine.search(q, &snap);
            assert_eq!(res.len(), 1, "query {q:?} should pinpoint pane:vps/t2");
            assert_eq!(res[0].key, "pane:vps/t2");
            assert!(res[0].is_deep_pane());
        }

        // `vp cl` / `cl vp` pinpoints Tab 1 (`pane:vps/t1`).
        for q in ["vp cl", "cl vp", "oauth"] {
            let res = engine.search(q, &snap);
            assert_eq!(res.len(), 1, "query {q:?} should pinpoint pane:vps/t1");
            assert_eq!(res[0].key, "pane:vps/t1");
        }

        // `state.rs` matches foreground command argv in `kitty-herdr` (`pane:t1`).
        let r_nvim = engine.search("herdr state.rs", &snap);
        assert_eq!(r_nvim.len(), 1);
        assert_eq!(r_nvim[0].key, "pane:t1");

        // fzf negation: `vp !deploy` excludes `vps:deploy` and keeps `sess:vps:api`.
        let r_neg_sess = engine.search("vp !deploy", &snap);
        assert_eq!(
            r_neg_sess
                .iter()
                .map(|r| r.key.as_str())
                .collect::<Vec<_>>(),
            vec!["sess:vps:api"]
        );

        // fzf negation on pane: `vps api !btop` excludes `vps/t2` and keeps `pane:vps/t1`.
        let r_neg_pane = engine.search("vps api !btop", &snap);
        assert_eq!(
            r_neg_pane
                .iter()
                .map(|r| r.key.as_str())
                .collect::<Vec<_>>(),
            vec!["pane:vps/t1"]
        );

        // Single token never scatters letters across unrelated fields.
        assert!(engine.search("vpbtopz", &snap).is_empty());
    }

    #[test]
    fn hidden_ghost_sessions_surface_on_query_match_without_toggling_dot() {
        let snap = sample_multi_machine_snapshot();
        let mut engine = SearchEngine::default();

        let r_redis = engine.search("redis", &snap);
        assert_eq!(r_redis.len(), 1);
        assert_eq!(r_redis[0].key, "sess:redis-daemon");
        assert!(r_redis[0].session_entry.hidden);

        // Deep pane match inside a hidden session (`compose`) also surfaces it!
        let r_compose = engine.search("compose", &snap);
        assert_eq!(r_compose.len(), 1);
        assert_eq!(r_compose[0].key, "pane:t9");
    }

    #[test]
    fn highlight_spans_marks_matched_graphemes_in_cyan() {
        let mut engine = SearchEngine::default();
        let spans = engine.highlight_spans(
            "kh",
            "kitty-herdr",
            false,
            HighlightStyle {
                normal_fg: T::TEXT,
                match_fg: T::CYAN,
                bg: Some(T::TILE_BG),
                base_bold: false,
            },
        );
        let highlighted: String = spans
            .iter()
            .filter(|s| s.style.fg == Some(T::CYAN))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(highlighted, "kh");
    }

    #[test]
    fn parse_create_spec_handles_plain_explicit_host_duplicates_offline_and_negation() {
        let mut snap = sample_multi_machine_snapshot();
        snap.machines.push(("down".into(), "disconnected".into()));
        let machines = crate::hub::model::build_machine_items(&snap);

        // Plain valid name uses the active target machine and leaves host cycling unlocked.
        let spec = parse_create_spec("gpu-run", MACHINE_LOCAL, &machines, &snap)
            .expect("plain name should offer create");
        assert_eq!(spec.machine, None);
        assert_eq!(spec.name, "gpu-run");
        assert!(!spec.explicit_host);
        assert_eq!(spec.full_session(), "gpu-run");

        // Explicit `host:name` locks target machine to `vps`.
        let remote = parse_create_spec("vps:gpu-run", MACHINE_LOCAL, &machines, &snap)
            .expect("remote host:name should offer create");
        assert_eq!(remote.machine.as_deref(), Some("vps"));
        assert_eq!(remote.name, "gpu-run");
        assert!(remote.explicit_host);
        assert_eq!(remote.full_session(), "vps:gpu-run");

        // Explicit `local:name` locks target machine to local even when target_machine is `vps`.
        let local_explicit = parse_create_spec("local:scratch", "vps", &machines, &snap)
            .expect("local:name should lock to local");
        assert_eq!(local_explicit.machine, None);
        assert_eq!(local_explicit.name, "scratch");
        assert!(local_explicit.explicit_host);

        // Duplicate name on target machine, offline host, unknown host, negation, whitespace, or empty -> None.
        assert!(parse_create_spec("kitty-herdr", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("vps:api", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("down:job", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("ghosthost:job", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("!deploy", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("two words", MACHINE_LOCAL, &machines, &snap).is_none());
        assert!(parse_create_spec("   ", MACHINE_LOCAL, &machines, &snap).is_none());
    }

    #[test]
    fn search_grouped_orders_by_machine_and_appends_inline_create_row() {
        let snap = sample_multi_machine_snapshot();
        let machines = crate::hub::model::build_machine_items(&snap);
        let mut engine = SearchEngine::default();

        // Empty query groups local sessions first, then remote `vps` sessions, without a create row.
        let (items, create_spec) = engine.search_grouped("", MACHINE_LOCAL, &machines, &snap);
        assert!(create_spec.is_none());
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["sess:kitty-herdr", "sess:vps:api", "sess:vps:deploy"]
        );

        // Non-existent query returns a single inline SearchTarget::Create row!
        let (items2, spec2) = engine.search_grouped("vps:new-job", MACHINE_LOCAL, &machines, &snap);
        assert!(spec2.is_some());
        assert_eq!(items2.len(), 1);
        assert!(matches!(
            &items2[0].target,
            SearchTarget::Create(s)
                if s.machine.as_deref() == Some("vps") && s.name == "new-job" && s.explicit_host
        ));
    }

    #[test]
    fn search_grouped_emits_new_session_row_for_empty_connected_machines_only() {
        // Local has 0 sessions, `box` has `still-cedar`, `gpu` is connected & empty, `down` is offline & empty.
        let snap = StatusSnapshot {
            entries: vec![StatusEntry {
                key: "session:box:still-cedar".into(),
                section: "session".into(),
                state: "open".into(),
                session: "box:still-cedar".into(),
                ..Default::default()
            }],
            machines: vec![
                ("box".into(), "connected".into()),
                ("gpu".into(), "connected".into()),
                ("down".into(), "disconnected".into()),
            ],
            current_session: "box:still-cedar".into(),
            ..Default::default()
        };
        let machines = crate::hub::model::build_machine_items(&snap);
        let mut engine = SearchEngine::default();

        // Empty query shows `new:` for empty local, `sess:box:still-cedar`, and `new:gpu`; omits offline `down`.
        let (items, spec) = engine.search_grouped("", "box", &machines, &snap);
        assert!(spec.is_none());
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, vec!["new:", "sess:box:still-cedar", "new:gpu"]);
        assert_eq!(
            items[0].target,
            SearchTarget::NewOnMachine { machine: None }
        );
        assert_eq!(
            items[2].target,
            SearchTarget::NewOnMachine {
                machine: Some("gpu".into())
            }
        );

        // Typing empty host name `"gpu"` keeps `new:gpu` first alongside inline create.
        let (q_gpu, _) = engine.search_grouped("gpu", "box", &machines, &snap);
        assert_eq!(q_gpu[0].key, "new:gpu");

        // Typing unrelated `"still"` omits empty machines completely.
        let (q_still, _) = engine.search_grouped("still", "box", &machines, &snap);
        assert!(
            q_still
                .iter()
                .all(|i| !matches!(i.target, SearchTarget::NewOnMachine { .. }))
        );
        assert_eq!(q_still[0].key, "sess:box:still-cedar");
    }
}
