use crate::daemon::get::{expand_tilde, resolve_local_dest};
use crate::daemon::put::candidate_name;
use crate::protocol::{BossMessage, RemoteFileAction, RemoteFileMessage, collapse_ws};
use crate::terminal::{KeyCode, KeyEvent, MouseBtn, TermEvent, TuiHost};
use crate::theme::{self as T, ANIM_CYCLE, ANIM_INTERVAL};
use crate::transfer::format_bytes;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    Menu,
    SavePath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Open,
    Save,
    ConfirmSave,
    Close,
}

#[derive(Debug, Default, Clone)]
pub struct HitMap {
    pub cancel_x: Option<(u16, u16)>,
    pub buttons: Vec<(BtnKind, u16, u16, u16)>,
}

#[derive(Debug, Clone)]
struct TabCompletion {
    base_dir_display: String,
    candidates: Vec<String>,
    index: Option<usize>,
}

fn abbreviate_home(path: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        let trimmed = home_str.trim_end_matches('/');
        if !trimmed.is_empty() {
            if path == trimmed {
                return "~".to_owned();
            }
            if let Some(rest) = path.strip_prefix(trimmed)
                && rest.starts_with('/')
            {
                return format!("~{rest}");
            }
        }
    }
    path.to_owned()
}

fn default_save_input(state: &RemoteFileMessage) -> String {
    let base_dir = state.default_save_dir.trim();
    let dir = if base_dir.is_empty() {
        dirs::download_dir()
            .or_else(dirs::home_dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_owned())
    } else {
        base_dir.to_owned()
    };
    let name = state.name.trim();
    let joined = if name.is_empty() {
        dir
    } else {
        Path::new(&dir).join(name).to_string_lossy().into_owned()
    };
    abbreviate_home(&joined)
}

fn truncate_left_path(path: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if T::display_width(path) <= max_w {
        return path.to_owned();
    }
    if max_w <= 1 {
        return "…".to_owned();
    }
    let budget = max_w - 1;
    let mut kept = Vec::new();
    let mut used = 0usize;
    for ch in path.chars().rev() {
        let w = T::display_width(&ch.to_string());
        if used + w > budget {
            break;
        }
        used += w;
        kept.push(ch);
    }
    kept.reverse();
    let mut out = String::with_capacity(kept.len() + 3);
    out.push('…');
    for ch in kept {
        out.push(ch);
    }
    out
}

fn graphemes(s: &str) -> Vec<&str> {
    s.graphemes(true).collect()
}

fn byte_index_at_grapheme(s: &str, g_idx: usize) -> usize {
    s.grapheme_indices(true)
        .nth(g_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in &items[1..] {
        let mut keep = 0usize;
        for (a, b) in prefix.iter().zip(item.chars()) {
            if *a == b {
                keep += 1;
            } else {
                break;
            }
        }
        prefix.truncate(keep);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

fn find_path_candidates(raw_input: &str) -> Option<(String, String, Vec<String>)> {
    let (dir_display, prefix) = match raw_input.rfind('/') {
        Some(idx) => (&raw_input[..=idx], &raw_input[idx + 1..]),
        None => ("", raw_input),
    };
    let fs_dir = if dir_display.is_empty() {
        PathBuf::from(".")
    } else {
        expand_tilde(dir_display)
    };
    let entries = fs::read_dir(&fs_dir).ok()?;
    let show_hidden = prefix.starts_with('.');
    let mut dirs_out = Vec::new();
    let mut files_out = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if !name.starts_with(prefix) {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
            || entry.path().is_dir();
        if is_dir {
            dirs_out.push(format!("{name}/"));
        } else {
            files_out.push(name);
        }
    }
    dirs_out.sort_unstable();
    files_out.sort_unstable();
    dirs_out.extend(files_out);
    if dirs_out.is_empty() {
        return None;
    }
    Some((dir_display.to_owned(), prefix.to_owned(), dirs_out))
}

fn preview_collision_name(raw_input: &str, fallback_name: &str, is_dir: bool) -> Option<String> {
    let target = resolve_local_dest(raw_input, fallback_name, is_dir).ok()?;
    if target.symlink_metadata().is_err() {
        return None;
    }
    let parent = target.parent()?;
    let base = target.file_name()?.to_str()?;
    for attempt in 2..=256 {
        let cand_name = candidate_name(base, attempt);
        if parent.join(&cand_name).symlink_metadata().is_err() {
            return Some(cand_name);
        }
    }
    None
}

#[derive(Debug)]
pub struct RemoteFileController {
    pub state: RemoteFileMessage,
    pub mode: PromptMode,
    pub selected: usize,
    pub input: String,
    pub cursor: usize,
    tab_state: Option<TabCompletion>,
    pub hovered_btn: Option<BtnKind>,
    pub cancel_hovered: bool,
    pub pointer_hand: bool,
    pub hit_map: HitMap,
    pub dirty: bool,
    pub anim_frame: usize,
    pressed_btn: Option<(MouseBtn, Option<BtnKind>, bool)>,
    outgoing: Vec<RemoteFileAction>,
}

impl Default for RemoteFileController {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteFileController {
    pub fn new() -> Self {
        Self {
            state: RemoteFileMessage {
                kind: "probing".to_owned(),
                ..RemoteFileMessage::default()
            },
            mode: PromptMode::Menu,
            selected: 0,
            input: String::new(),
            cursor: 0,
            tab_state: None,
            hovered_btn: None,
            cancel_hovered: false,
            pointer_hand: false,
            hit_map: HitMap::default(),
            dirty: true,
            anim_frame: 0,
            pressed_btn: None,
            outgoing: Vec::new(),
        }
    }

    pub fn take_actions(&mut self) -> Vec<RemoteFileAction> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn is_animating(&self) -> bool {
        self.state.kind == "probing"
    }

    pub fn advance_anim(&mut self) {
        self.anim_frame = (self.anim_frame + 1) % ANIM_CYCLE;
    }

    fn available_menu_buttons(&self) -> Vec<BtnKind> {
        if self.state.kind == "probing" {
            return Vec::new();
        }
        if !self.state.can_download || self.state.kind == "error" || self.state.kind == "missing" {
            return vec![BtnKind::Close];
        }
        if self.state.kind == "dir" {
            vec![BtnKind::Save]
        } else {
            vec![BtnKind::Open, BtnKind::Save]
        }
    }

    fn enter_save_mode(&mut self) {
        self.mode = PromptMode::SavePath;
        if self.input.is_empty() {
            self.input = default_save_input(&self.state);
        }
        self.cursor = graphemes(&self.input).len();
        self.tab_state = None;
        self.hovered_btn = None;
        self.dirty = true;
    }

    fn emit_open(&mut self) {
        if self.state.req_id != 0 && self.state.kind == "file" && self.state.can_download {
            self.outgoing.push(RemoteFileAction::Open {
                req_id: self.state.req_id,
            });
        }
    }

    fn emit_save(&mut self) {
        if self.state.req_id == 0 || !self.state.can_download {
            return;
        }
        let raw = if self.input.trim().is_empty() {
            default_save_input(&self.state)
        } else {
            self.input.trim().to_owned()
        };
        let dest = expand_tilde(&raw).to_string_lossy().into_owned();
        self.outgoing.push(RemoteFileAction::Save {
            req_id: self.state.req_id,
            dest,
        });
    }

    fn emit_cancel(&mut self) {
        self.outgoing.push(RemoteFileAction::Cancel {
            req_id: self.state.req_id,
        });
    }

    fn trigger_button(&mut self, btn: BtnKind) {
        match btn {
            BtnKind::Open => self.emit_open(),
            BtnKind::Save => {
                if self.state.can_download {
                    self.enter_save_mode();
                }
            }
            BtnKind::ConfirmSave => self.emit_save(),
            BtnKind::Close => self.emit_cancel(),
        }
    }

    fn insert_text(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        let byte_idx = byte_index_at_grapheme(&self.input, self.cursor);
        self.input.insert_str(byte_idx, &clean);
        self.cursor += graphemes(&clean).len();
        self.tab_state = None;
        self.dirty = true;
    }

    fn delete_prev_grapheme(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = byte_index_at_grapheme(&self.input, self.cursor - 1);
        let end = byte_index_at_grapheme(&self.input, self.cursor);
        self.input.replace_range(start..end, "");
        self.cursor -= 1;
        self.tab_state = None;
        self.dirty = true;
    }

    fn delete_next_grapheme(&mut self) {
        let len = graphemes(&self.input).len();
        if self.cursor >= len {
            return;
        }
        let start = byte_index_at_grapheme(&self.input, self.cursor);
        let end = byte_index_at_grapheme(&self.input, self.cursor + 1);
        self.input.replace_range(start..end, "");
        self.tab_state = None;
        self.dirty = true;
    }

    fn delete_prev_segment(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = byte_index_at_grapheme(&self.input, self.cursor);
        let prefix = &self.input[..end];
        let trimmed = prefix.trim_end_matches('/');
        let cut = trimmed.rfind('/').map(|i| i + 1).unwrap_or(0);
        self.input.replace_range(cut..end, "");
        self.cursor = graphemes(&self.input[..cut]).len();
        self.tab_state = None;
        self.dirty = true;
    }

    fn handle_tab_complete(&mut self) {
        if let Some(tab) = self.tab_state.as_mut()
            && tab.candidates.len() > 1
        {
            let next = match tab.index {
                None => 0,
                Some(i) => (i + 1) % tab.candidates.len(),
            };
            tab.index = Some(next);
            self.input = format!("{}{}", tab.base_dir_display, tab.candidates[next]);
            self.cursor = graphemes(&self.input).len();
            self.dirty = true;
            return;
        }

        let Some((dir_display, prefix, candidates)) = find_path_candidates(&self.input) else {
            return;
        };
        if candidates.len() == 1 {
            self.input = format!("{dir_display}{}", candidates[0]);
            self.cursor = graphemes(&self.input).len();
            self.tab_state = None;
            self.dirty = true;
            return;
        }
        let lcp = longest_common_prefix(&candidates);
        if lcp.len() > prefix.len() {
            self.input = format!("{dir_display}{lcp}");
            self.cursor = graphemes(&self.input).len();
            self.tab_state = Some(TabCompletion {
                base_dir_display: dir_display,
                candidates,
                index: None,
            });
        } else {
            self.input = format!("{dir_display}{}", candidates[0]);
            self.cursor = graphemes(&self.input).len();
            self.tab_state = Some(TabCompletion {
                base_dir_display: dir_display,
                candidates,
                index: Some(0),
            });
        }
        self.dirty = true;
    }

    fn hit_cancel(&self, x: u16, y: u16) -> bool {
        y == 0
            && self
                .hit_map
                .cancel_x
                .is_some_and(|(x0, x1)| x >= x0 && x < x1)
    }

    fn hit_button(&self, x: u16, y: u16) -> Option<BtnKind> {
        self.hit_map
            .buttons
            .iter()
            .find(|(_, row, x0, x1)| *row == y && x >= *x0 && x < *x1)
            .map(|(kind, _, _, _)| *kind)
    }

    fn handle_menu_key(&mut self, key: KeyEvent) {
        let buttons = self.available_menu_buttons();
        match key.code {
            KeyCode::Escape => self.emit_cancel(),
            KeyCode::Char('c') if key.mods.ctrl => self.emit_cancel(),
            KeyCode::Char('q') if !key.mods.has_non_shift() => self.emit_cancel(),
            KeyCode::Char('o') | KeyCode::Char('O') if !key.mods.has_non_shift() => {
                self.emit_open();
            }
            KeyCode::Char('s') | KeyCode::Char('S') if !key.mods.has_non_shift() => {
                if self.state.can_download {
                    self.enter_save_mode();
                }
            }
            KeyCode::Left | KeyCode::Char('h') if !key.mods.has_non_shift() => {
                if !buttons.is_empty() {
                    self.selected = (self.selected + buttons.len() - 1) % buttons.len();
                    self.dirty = true;
                }
            }
            KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') if !key.mods.has_non_shift() => {
                if !buttons.is_empty() {
                    self.selected = (self.selected + 1) % buttons.len();
                    self.dirty = true;
                }
            }
            KeyCode::BackTab => {
                if !buttons.is_empty() {
                    self.selected = (self.selected + buttons.len() - 1) % buttons.len();
                    self.dirty = true;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if !key.mods.has_non_shift() => {
                if let Some(&btn) = buttons.get(self.selected.min(buttons.len().saturating_sub(1))) {
                    self.trigger_button(btn);
                }
            }
            _ => {}
        }
    }

    fn handle_save_key(&mut self, key: KeyEvent) {
        let len = graphemes(&self.input).len();
        match key.code {
            KeyCode::Escape => {
                self.mode = PromptMode::Menu;
                self.tab_state = None;
                self.hovered_btn = None;
                self.dirty = true;
            }
            KeyCode::Char('c') if key.mods.ctrl => self.emit_cancel(),
            KeyCode::Enter => self.emit_save(),
            KeyCode::Tab => self.handle_tab_complete(),
            KeyCode::Backspace => self.delete_prev_grapheme(),
            KeyCode::Delete => self.delete_next_grapheme(),
            KeyCode::Left if !key.mods.has_non_shift() => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.dirty = true;
                }
            }
            KeyCode::Right if !key.mods.has_non_shift() => {
                if self.cursor < len {
                    self.cursor += 1;
                    self.dirty = true;
                }
            }
            KeyCode::Home => {
                if self.cursor != 0 {
                    self.cursor = 0;
                    self.dirty = true;
                }
            }
            KeyCode::End => {
                if self.cursor != len {
                    self.cursor = len;
                    self.dirty = true;
                }
            }
            KeyCode::Char('a') if key.mods.ctrl => {
                self.cursor = 0;
                self.dirty = true;
            }
            KeyCode::Char('e') if key.mods.ctrl => {
                self.cursor = len;
                self.dirty = true;
            }
            KeyCode::Char('u') if key.mods.ctrl => {
                let end = byte_index_at_grapheme(&self.input, self.cursor);
                self.input.replace_range(..end, "");
                self.cursor = 0;
                self.tab_state = None;
                self.dirty = true;
            }
            KeyCode::Char('w') if key.mods.ctrl => self.delete_prev_segment(),
            KeyCode::Char(ch) if !key.mods.has_non_shift() => {
                let mut s = [0u8; 4];
                self.insert_text(ch.encode_utf8(&mut s));
            }
            _ => {}
        }
    }

    pub fn handle_event(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Quit | TermEvent::Interrupt | TermEvent::Eot => {
                self.emit_cancel();
                return true;
            }
            TermEvent::Resize => self.dirty = true,
            TermEvent::Boss(msg) => match *msg {
                BossMessage::RemoteFile(new_state) => {
                    let was_probing = self.state.kind == "probing";
                    let new_req = new_state.req_id != self.state.req_id;
                    self.state = new_state;
                    if new_req {
                        self.mode = PromptMode::Menu;
                        self.selected = 0;
                        self.input.clear();
                        self.cursor = 0;
                        self.tab_state = None;
                    } else if was_probing && self.state.kind != "probing" {
                        self.selected = 0;
                    }
                    self.dirty = true;
                }
                BossMessage::Hidden => {
                    self.state.kind.clear();
                    self.dirty = true;
                }
                _ => {}
            },
            TermEvent::Key(key) => match self.mode {
                PromptMode::Menu => self.handle_menu_key(key),
                PromptMode::SavePath => self.handle_save_key(key),
            },
            TermEvent::Text {
                text,
                bracketed_paste,
            } => match self.mode {
                PromptMode::SavePath => self.insert_text(&text),
                PromptMode::Menu if !bracketed_paste => {
                    for ch in text.chars() {
                        self.handle_menu_key(KeyEvent {
                            code: KeyCode::Char(ch),
                            mods: Default::default(),
                        });
                    }
                }
                PromptMode::Menu => {}
            },
            TermEvent::MouseMove { x, y } => {
                let on_cancel = self.hit_cancel(x, y);
                let on_btn = self.hit_button(x, y);
                if self.cancel_hovered != on_cancel || self.hovered_btn != on_btn {
                    self.cancel_hovered = on_cancel;
                    self.hovered_btn = on_btn;
                    self.dirty = true;
                }
                self.pointer_hand = on_cancel || on_btn.is_some();
            }
            TermEvent::MouseLeave => {
                if self.cancel_hovered || self.hovered_btn.is_some() {
                    self.cancel_hovered = false;
                    self.hovered_btn = None;
                    self.dirty = true;
                }
                self.pointer_hand = false;
                self.pressed_btn = None;
            }
            TermEvent::MouseClick { x, y, btn } => match btn {
                MouseBtn::Left | MouseBtn::Right => {
                    self.pressed_btn = Some((btn, self.hit_button(x, y), self.hit_cancel(x, y)));
                }
                MouseBtn::Middle => {}
            },
            TermEvent::MouseUp { x, y, btn } => {
                if let Some((p_btn, p_kind, p_cancel)) = self.pressed_btn.take()
                    && p_btn == btn
                {
                    match btn {
                        MouseBtn::Right => self.emit_cancel(),
                        MouseBtn::Left => {
                            if p_cancel && self.hit_cancel(x, y) {
                                self.emit_cancel();
                            } else if let Some(kind) = p_kind
                                && self.hit_button(x, y) == Some(kind)
                            {
                                self.trigger_button(kind);
                            }
                        }
                        MouseBtn::Middle => {}
                    }
                }
            }
            TermEvent::MouseDrag { .. } | TermEvent::MouseWheel { .. } => {}
        }
        false
    }
}

fn route_badge(route: &str) -> Option<(&'static str, Color)> {
    match route {
        "ssh" => Some(("SSH", T::CYAN)),
        "hc" => Some(("hc", T::MAUVE)),
        _ => None,
    }
}

fn build_header(
    ctrl: &RemoteFileController,
    inner_w: usize,
) -> (Vec<Span<'static>>, Vec<Span<'static>>, bool) {
    let state = &ctrl.state;
    let mut right = Vec::new();
    if let Some((tag, col)) = route_badge(&state.route)
        && inner_w >= 26
    {
        if !state.machine.is_empty() && inner_w >= 38 {
            right.push(T::span_fg(
                T::truncate(&collapse_ws(&state.machine), 12),
                T::SUB0,
            ));
            right.push(T::span_fg(" · ", T::OV0));
        }
        right.push(T::span_styled(tag.to_owned(), Some(col), None, false));
        right.push(Span::raw(" "));
    }
    let x_col = if ctrl.cancel_hovered { T::RED } else { T::SUB0 };
    right.push(T::span_styled(
        "×".to_owned(),
        Some(x_col),
        None,
        ctrl.cancel_hovered,
    ));
    let right_w = T::spans_width(&right);
    let left_budget = inner_w.saturating_sub(3 + right_w + 4);
    if left_budget == 0 {
        return (Vec::new(), right, true);
    }

    let mut left = Vec::new();
    let mut used = 0usize;
    let (icon, icon_col, prefix_word) = match ctrl.mode {
        PromptMode::SavePath => (T::ICON_FOLDER.to_owned(), T::CYAN, "Save "),
        PromptMode::Menu => match state.kind.as_str() {
            "probing" => (T::spinner_glyph(ctrl.anim_frame), T::BLUE, ""),
            "dir" => (T::ICON_FOLDER.to_owned(), T::PEACH, ""),
            "error" | "missing" => (T::ICON_ERR.to_owned(), T::RED, ""),
            _ => (T::ICON_REMOTE.to_owned(), T::CYAN, ""),
        },
    };
    let icon_prefix = format!("{icon}{}", T::icon_gap(&icon));
    let icon_w = T::display_width(&icon_prefix);
    if icon_w <= left_budget {
        left.push(T::span_styled(icon_prefix, Some(icon_col), None, true));
        used += icon_w;
    }
    if !prefix_word.is_empty() && used + T::display_width(prefix_word) + 3 <= left_budget {
        left.push(T::span_styled(
            prefix_word.to_owned(),
            Some(T::CYAN),
            None,
            true,
        ));
        used += T::display_width(prefix_word);
    }
    let text_budget = left_budget.saturating_sub(used);
    if text_budget > 0 {
        let raw_name = collapse_ws(&state.name);
        let name = if raw_name.is_empty() {
            "remote file".to_owned()
        } else {
            raw_name
        };
        left.push(T::span_styled(
            T::truncate(&name, text_budget),
            Some(T::TEXT),
            None,
            true,
        ));
    }

    let has_right = inner_w >= (2 + T::spans_width(&left) + 1) + right_w + 3;
    (left, right, has_right)
}

fn render_input_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    input: &str,
    cursor_g: usize,
) -> Option<(u16, u16)> {
    if width < 4 {
        return None;
    }
    let prefix = "→ ";
    let prefix_w = 2u16;
    let field_w = width.saturating_sub(prefix_w) as usize;
    let gs = graphemes(input);
    let cursor = cursor_g.min(gs.len());

    let widths: Vec<usize> = gs.iter().map(|g| T::display_width(g)).collect();
    let cursor_col: usize = widths[..cursor].iter().sum();

    let mut scroll_col = 0usize;
    if cursor_col >= field_w {
        scroll_col = cursor_col + 1 - field_w;
    }
    let mut visible = String::new();
    let mut col = 0usize;
    let mut vis_w = 0usize;
    let mut cursor_x_offset = 0usize;
    for (idx, (g, &w)) in gs.iter().zip(widths.iter()).enumerate() {
        if idx == cursor {
            cursor_x_offset = vis_w;
        }
        if col + w <= scroll_col {
            col += w;
            continue;
        }
        if vis_w + w > field_w {
            break;
        }
        visible.push_str(g);
        vis_w += w;
        col += w;
    }
    if cursor == gs.len() {
        cursor_x_offset = vis_w.min(field_w.saturating_sub(1));
    }

    let spans = vec![
        T::span_styled(prefix.to_owned(), Some(T::CYAN), None, true),
        T::span_styled(visible, Some(T::TEXT), None, false),
    ];
    T::render_spans(buf, x, y, width, spans, None);
    Some((
        x + prefix_w + (cursor_x_offset as u16).min(field_w.saturating_sub(1) as u16),
        y,
    ))
}

/// Render the 4-row Catppuccin Glass Minimal remote-file action / save-path card.
pub fn render_remote_file(
    buf: &mut Buffer,
    area: Rect,
    ctrl: &RemoteFileController,
) -> (HitMap, Option<(u16, u16)>) {
    let mut hit_map = HitMap::default();
    if area.width < 12 || area.height < 4 {
        return (hit_map, None);
    }

    let state = &ctrl.state;
    let border_col = if ctrl.cancel_hovered {
        T::RED
    } else if ctrl.mode == PromptMode::SavePath {
        T::CYAN
    } else {
        match state.kind.as_str() {
            "probing" => T::BLUE,
            "dir" if state.can_download => T::PEACH,
            "error" | "missing" => T::RED,
            _ if !state.can_download => T::RED,
            _ => T::CYAN,
        }
    };

    let inner_w = area.width.saturating_sub(2) as usize;
    let (header_left, header_right, has_right) = build_header(ctrl, inner_w);
    T::draw_glass_frame(buf, area, border_col, header_left, header_right, None);
    if has_right {
        let x0 = area.right().saturating_sub(5);
        let x1 = area.right().saturating_sub(2);
        hit_map.cancel_x = Some((x0, x1));
    }

    let content_x = area.x + 2;
    let content_w = area.width.saturating_sub(4);
    let cw = content_w as usize;
    let row1 = area.y + 1;
    let row2 = area.y + 2;

    match ctrl.mode {
        PromptMode::Menu => {
            // Row 1: left-truncated remote path + right-aligned size / kind badge.
            let right_meta = match state.kind.as_str() {
                "probing" => ("probing…".to_owned(), T::BLUE),
                "dir" => {
                    if state.size > 0 {
                        (format!("folder · {}", format_bytes(state.size)), T::PEACH)
                    } else {
                        ("folder".to_owned(), T::PEACH)
                    }
                }
                "file" => (format_bytes(state.size), T::SUB0),
                "missing" => ("not found".to_owned(), T::RED),
                _ => (String::new(), T::RED),
            };
            let meta_w = T::display_width(&right_meta.0);
            let mut r1 = Vec::new();
            let path_budget = if meta_w > 0 && cw > meta_w + 4 {
                cw - meta_w - 2
            } else {
                cw
            };
            let path_text = truncate_left_path(&collapse_ws(&state.remote_path), path_budget);
            let path_w = T::display_width(&path_text);
            r1.push(T::span_fg(path_text, T::SUB1));
            if meta_w > 0 && cw > path_w + meta_w {
                let pad = cw - path_w - meta_w;
                r1.push(Span::raw(" ".repeat(pad)));
                r1.push(T::span_fg(right_meta.0, right_meta.1));
            }
            T::render_spans(buf, content_x, row1, content_w, r1, None);

            // Row 2: rounded SVG pill actions (File: Open + Save; Folder: Save only).
            if state.kind == "probing" {
                let spans = vec![T::span_fg("Checking remote path…", T::SUB0)];
                T::render_spans(buf, content_x, row2, content_w, spans, None);
                return (hit_map, None);
            }

            if !state.can_download || matches!(state.kind.as_str(), "error" | "missing") {
                let err_msg = collapse_ws(&state.error);
                let msg = if err_msg.is_empty() {
                    "Cannot download remote path".to_owned()
                } else {
                    err_msg
                };
                let close_pill = T::button_spans(
                    T::ActionBtn {
                        key: "Esc",
                        icon: "",
                        label: "Close",
                        color: T::RED,
                        primary: true,
                    },
                    ctrl.hovered_btn == Some(BtnKind::Close),
                    true,
                );
                let pill_w = T::spans_width(&close_pill);
                let mut r2 = Vec::new();
                if cw > pill_w + 6 {
                    let msg_w = cw - pill_w - 2;
                    let trunc = T::truncate(&msg, msg_w);
                    let used = T::display_width(&trunc);
                    r2.push(T::span_fg(trunc, T::RED));
                    let pad = cw.saturating_sub(used + pill_w);
                    if pad > 0 {
                        r2.push(Span::raw(" ".repeat(pad)));
                    }
                    let bx = content_x + (used + pad) as u16;
                    hit_map
                        .buttons
                        .push((BtnKind::Close, row2, bx, bx + pill_w as u16));
                    r2.extend(close_pill);
                } else {
                    r2.push(T::span_fg(T::truncate(&msg, cw), T::RED));
                }
                T::render_spans(buf, content_x, row2, content_w, r2, None);
                return (hit_map, None);
            }

            let buttons = ctrl.available_menu_buttons();
            let mut r2 = Vec::new();
            let mut cur_x = content_x;
            for (idx, kind) in buttons.iter().copied().enumerate() {
                if idx > 0 {
                    r2.push(Span::raw(" "));
                    cur_x += 1;
                }
                let is_sel = idx == ctrl.selected.min(buttons.len().saturating_sub(1));
                let is_hov = ctrl.hovered_btn == Some(kind);
                let (key, label, col) = match kind {
                    BtnKind::Open => ("o", "Open", T::CYAN),
                    BtnKind::Save => ("s", "Save", T::GREEN),
                    _ => ("", "", T::SUB0),
                };
                let spans = T::button_spans(
                    T::ActionBtn {
                        key,
                        icon: "",
                        label,
                        color: col,
                        primary: is_sel,
                    },
                    is_hov,
                    true,
                );
                let w = T::spans_width(&spans) as u16;
                hit_map.buttons.push((kind, row2, cur_x, cur_x + w));
                cur_x += w;
                r2.extend(spans);
            }
            let hint = "Esc cancel";
            let hint_w = T::display_width(hint);
            let used = (cur_x - content_x) as usize;
            if cw >= used + hint_w + 2 {
                r2.push(Span::raw(" ".repeat(cw - used - hint_w)));
                r2.push(T::span_fg(hint, T::SUB0));
            }
            T::render_spans(buf, content_x, row2, content_w, r2, None);
            (hit_map, None)
        }
        PromptMode::SavePath => {
            // Row 1: editable local destination path with hardware cursor.
            let cursor_pos =
                render_input_row(buf, content_x, row1, content_w, &ctrl.input, ctrl.cursor);

            // Row 2: live Tab/collision hint + clickable Save pill.
            let save_pill = T::button_spans(
                T::ActionBtn {
                    key: "⏎",
                    icon: "",
                    label: "Save",
                    color: T::GREEN,
                    primary: true,
                },
                ctrl.hovered_btn == Some(BtnKind::ConfirmSave),
                true,
            );
            let pill_w = T::spans_width(&save_pill);
            let hint_budget = cw.saturating_sub(pill_w + 2);

            let (hint_text, hint_col) = if let Some(tab) = &ctrl.tab_state
                && tab.candidates.len() > 1
            {
                let preview = tab
                    .candidates
                    .iter()
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("  ");
                (format!("Tab: {preview}"), T::SUB1)
            } else if let Some(renamed) =
                preview_collision_name(&ctrl.input, &state.name, state.kind == "dir")
            {
                (format!("Exists → {renamed}"), T::YELLOW)
            } else {
                ("Tab complete · Esc back".to_owned(), T::SUB0)
            };

            let mut r2 = Vec::new();
            if hint_budget >= 6 {
                let trunc = T::truncate(&hint_text, hint_budget);
                let used = T::display_width(&trunc);
                r2.push(T::span_fg(trunc, hint_col));
                let pad = cw.saturating_sub(used + pill_w);
                if pad > 0 {
                    r2.push(Span::raw(" ".repeat(pad)));
                }
                let bx = content_x + (used + pad) as u16;
                hit_map
                    .buttons
                    .push((BtnKind::ConfirmSave, row2, bx, bx + pill_w as u16));
                r2.extend(save_pill);
            } else {
                let bx = content_x;
                hit_map
                    .buttons
                    .push((BtnKind::ConfirmSave, row2, bx, bx + pill_w as u16));
                r2.extend(save_pill);
            }
            T::render_spans(buf, content_x, row2, content_w, r2, None);
            (hit_map, cursor_pos)
        }
    }
}

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter(true)?;
    let mut ctrl = RemoteFileController::new();
    let mut next_anim: Option<Instant> = None;

    host.emit_action(&RemoteFileAction::Ready)?;

    loop {
        if ctrl.dirty {
            host.draw_frame(|f| {
                let area = f.area();
                let (hit_map, cursor) = render_remote_file(f.buffer_mut(), area, &ctrl);
                ctrl.hit_map = hit_map;
                cursor
            })?;
            ctrl.dirty = false;
        }

        let now = Instant::now();
        if ctrl.is_animating() {
            if next_anim.is_none() {
                next_anim = Some(now + ANIM_INTERVAL);
            }
        } else {
            next_anim = None;
        }
        let timeout = next_anim.map(|deadline| deadline.saturating_duration_since(now));
        let events = host.poll_events(timeout)?;

        let wake = Instant::now();
        if let Some(deadline) = next_anim
            && wake >= deadline
        {
            ctrl.advance_anim();
            ctrl.dirty = true;
            if ctrl.is_animating() {
                next_anim = Some(wake + ANIM_INTERVAL);
            } else {
                next_anim = None;
            }
        }

        for ev in events {
            let quit = ctrl.handle_event(ev);
            host.set_pointer_hand(ctrl.pointer_hand)?;
            for act in ctrl.take_actions() {
                host.emit_action(&act)?;
            }
            if quit {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Modifiers;

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect()
    }

    fn sample_file_msg() -> RemoteFileMessage {
        RemoteFileMessage {
            req_id: 9,
            machine: "vps".into(),
            hostname: "vps.lan".into(),
            remote_path: "/srv/work/report.pdf".into(),
            name: "report.pdf".into(),
            kind: "file".into(),
            size: 2 * 1024 * 1024,
            route: "ssh".into(),
            can_download: true,
            default_save_dir: "/tmp".into(),
            error: String::new(),
        }
    }

    #[test]
    fn file_shows_open_and_save_while_folder_shows_save_only() {
        let area = Rect::new(0, 0, 52, 4);
        let mut ctrl = RemoteFileController::new();
        assert!(ctrl.is_animating(), "probing animates spinner");

        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::RemoteFile(
            sample_file_msg(),
        ))));
        assert!(!ctrl.is_animating(), "probed file idles at 0 FPS");

        let mut buf = Buffer::empty(area);
        let (hits, cursor) = render_remote_file(&mut buf, area, &ctrl);
        assert!(cursor.is_none());
        let r2 = row_text(&buf, 2);
        assert!(r2.contains("Open"), "row2: {r2:?}");
        assert!(r2.contains("Save"), "row2: {r2:?}");
        assert_eq!(hits.buttons.len(), 2);

        // Pressing 'o' emits Open.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Char('o'),
            mods: Modifiers::default(),
        }));
        assert_eq!(
            ctrl.take_actions(),
            vec![RemoteFileAction::Open { req_id: 9 }]
        );

        // Folder shows ONLY Save (no Open).
        let mut dir_msg = sample_file_msg();
        dir_msg.req_id = 10;
        dir_msg.kind = "dir".into();
        dir_msg.name = "logs".into();
        dir_msg.remote_path = "/srv/work/logs".into();
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::RemoteFile(dir_msg))));
        let mut dir_buf = Buffer::empty(area);
        let (dir_hits, _) = render_remote_file(&mut dir_buf, area, &ctrl);
        let dr2 = row_text(&dir_buf, 2);
        assert!(!dr2.contains("Open"), "folder must not show Open: {dr2:?}");
        assert!(dr2.contains("Save"), "folder must show Save: {dr2:?}");
        assert_eq!(dir_hits.buttons.len(), 1);
        assert_eq!(dir_hits.buttons[0].0, BtnKind::Save);

        // Pressing 'o' on a folder is ignored; pressing 's' enters SavePath mode.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Char('o'),
            mods: Modifiers::default(),
        }));
        assert!(ctrl.take_actions().is_empty());

        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Char('s'),
            mods: Modifiers::default(),
        }));
        assert_eq!(ctrl.mode, PromptMode::SavePath);
        assert!(ctrl.input.ends_with("/logs"));

        // Enter emits Save with expanded path.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers::default(),
        }));
        assert_eq!(
            ctrl.take_actions(),
            vec![RemoteFileAction::Save {
                req_id: 10,
                dest: "/tmp/logs".into(),
            }]
        );
    }

    #[test]
    fn save_prompt_supports_tab_completion_and_esc_back() {
        let dir = std::env::temp_dir().join(format!("kh-rf-tab-{}", fastrand::u64(..)));
        fs::create_dir_all(dir.join("alpha_dir")).unwrap();
        fs::create_dir_all(dir.join("alpha_two")).unwrap();

        let mut ctrl = RemoteFileController::new();
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::RemoteFile(
            sample_file_msg(),
        ))));
        ctrl.enter_save_mode();
        ctrl.input = format!("{}/al", dir.display());
        ctrl.cursor = graphemes(&ctrl.input).len();

        // First Tab extends to longest common prefix `alpha_`.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Tab,
            mods: Modifiers::default(),
        }));
        assert!(ctrl.input.ends_with("/alpha_"), "got {}", ctrl.input);

        // Second Tab cycles to `alpha_dir/`.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Tab,
            mods: Modifiers::default(),
        }));
        assert!(ctrl.input.ends_with("/alpha_dir/"), "got {}", ctrl.input);

        // Esc returns to Menu; second Esc emits cancel.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Escape,
            mods: Modifiers::default(),
        }));
        assert_eq!(ctrl.mode, PromptMode::Menu);
        assert!(ctrl.take_actions().is_empty());

        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::Escape,
            mods: Modifiers::default(),
        }));
        assert_eq!(
            ctrl.take_actions(),
            vec![RemoteFileAction::Cancel { req_id: 9 }]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
