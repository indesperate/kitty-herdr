mod path;
mod ui;

use crate::path_util::expand_tilde;
use crate::protocol::{BossMessage, RemoteFileAction, RemoteFileMessage};
use crate::terminal::{KeyCode, KeyEvent, MouseBtn, TermEvent, TuiHost};
use crate::theme::{ANIM_CYCLE, ANIM_INTERVAL};
use path::{
    byte_index_at_grapheme, default_save_input, find_path_candidates, graphemes,
    longest_common_prefix,
};
use ratatui::layout::Rect;
use std::io;
use std::time::Instant;
use ui::render_remote_file;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptMode {
    Menu,
    SavePath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BtnKind {
    Open,
    Save,
    ConfirmSave,
    Close,
}

#[derive(Debug, Default, Clone)]
struct HitMap {
    cancel_hit: Option<Rect>,
    buttons: Vec<(BtnKind, u16, u16, u16)>,
}

#[derive(Debug, Clone)]
struct TabCompletion {
    base_dir_display: String,
    candidates: Vec<String>,
    index: Option<usize>,
}

#[derive(Debug)]
struct RemoteFileController {
    state: RemoteFileMessage,
    mode: PromptMode,
    selected: usize,
    input: String,
    cursor: usize,
    tab_state: Option<TabCompletion>,
    hovered_btn: Option<BtnKind>,
    cancel_hovered: bool,
    pointer_hand: bool,
    hit_map: HitMap,
    dirty: bool,
    anim_frame: usize,
    pressed_btn: Option<(MouseBtn, Option<BtnKind>, bool)>,
    outgoing: Vec<RemoteFileAction>,
}

impl Default for RemoteFileController {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteFileController {
    fn new() -> Self {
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

    fn take_actions(&mut self) -> Vec<RemoteFileAction> {
        std::mem::take(&mut self.outgoing)
    }

    fn is_animating(&self) -> bool {
        self.state.kind == "probing"
    }

    fn advance_anim(&mut self) {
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

    fn handle_tab_complete(&mut self, forward: bool) {
        if let Some(tab) = self.tab_state.as_mut()
            && tab.candidates.len() > 1
        {
            let n = tab.candidates.len();
            let next = match (tab.index, forward) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(i), true) => (i + 1) % n,
                (Some(i), false) => (i + n - 1) % n,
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
            let start = if forward { 0 } else { candidates.len() - 1 };
            self.input = format!("{dir_display}{}", candidates[start]);
            self.cursor = graphemes(&self.input).len();
            self.tab_state = Some(TabCompletion {
                base_dir_display: dir_display,
                candidates,
                index: Some(start),
            });
        }
        self.dirty = true;
    }

    fn hit_cancel(&self, x: u16, y: u16) -> bool {
        self.hit_map
            .cancel_hit
            .is_some_and(|r| r.contains((x, y).into()))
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
            KeyCode::BackTab if !key.mods.has_non_shift() => {
                if !buttons.is_empty() {
                    self.selected = (self.selected + buttons.len() - 1) % buttons.len();
                    self.dirty = true;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if !key.mods.has_non_shift() => {
                if let Some(&btn) = buttons.get(self.selected.min(buttons.len().saturating_sub(1)))
                {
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
            KeyCode::Enter => self.emit_save(),
            KeyCode::Tab if !key.mods.has_non_shift() => self.handle_tab_complete(true),
            KeyCode::BackTab if !key.mods.has_non_shift() => self.handle_tab_complete(false),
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

    fn handle_event(&mut self, ev: TermEvent) -> bool {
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
                BossMessage::BgOpacity(_) => self.dirty = true,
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

pub fn run() -> io::Result<()> {
    let mut host = TuiHost::enter_float(true)?;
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
    use super::path::preview_collision_name;
    use super::*;
    use crate::terminal::Modifiers;
    use ratatui::{buffer::Buffer, layout::Rect};
    use std::fs;

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    fn sample_file_msg() -> RemoteFileMessage {
        RemoteFileMessage {
            req_id: 9,
            machine: "vps".into(),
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
        let area = Rect::new(0, 0, 54, 5);
        let mut ctrl = RemoteFileController::new();
        assert!(ctrl.is_animating(), "probing animates spinner");

        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::RemoteFile(
            sample_file_msg(),
        ))));
        assert!(!ctrl.is_animating(), "probed file idles at 0 FPS");

        let mut buf = Buffer::empty(area);
        let (hits, cursor) = render_remote_file(&mut buf, area, &ctrl);
        assert!(cursor.is_none());
        let r0 = row_text(&buf, 0);
        assert!(
            r0.starts_with(crate::theme::VG_CAP_TL) && r0.ends_with(crate::theme::VG_CAP_TR),
            "row0 cap: {r0:?}"
        );
        let r1 = row_text(&buf, 1);
        assert!(r1.starts_with(crate::theme::VG_RAIL_TOP), "row1: {r1:?}");
        assert!(r1.contains("report.pdf"), "row1: {r1:?}");
        assert!(r1.contains("vps"), "row1: {r1:?}");
        assert!(r1.contains("SSH"), "row1: {r1:?}");
        let r3 = row_text(&buf, 3);
        assert!(r3.starts_with(crate::theme::VG_RAIL_BOT), "row3: {r3:?}");
        assert!(r3.contains("open"), "row3: {r3:?}");
        assert!(r3.contains("save"), "row3: {r3:?}");
        assert_eq!(hits.buttons.len(), 2);
        assert_eq!(hits.cancel_hit, Some(Rect::new(51, 1, 3, 1)));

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
        let dr3 = row_text(&dir_buf, 3);
        assert!(!dr3.contains("open"), "folder must not show open: {dr3:?}");
        assert!(dr3.contains("save"), "folder must show save: {dr3:?}");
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
        let mut save_buf = Buffer::empty(area);
        let (_, save_cur) = render_remote_file(&mut save_buf, area, &ctrl);
        let (cx, cy) = save_cur.expect("save prompt cursor");
        assert_eq!(cy, 2);
        assert_eq!(
            save_buf[(2, cy)].symbol(),
            crate::theme::VG_BTN_L_RAIL.to_string()
        );
        assert_eq!(save_buf[(2, cy)].bg, crate::theme::TILE_BG);
        assert_eq!(save_buf[(cx, cy)].bg, crate::theme::SURFACE0);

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
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("alpha_dir")).unwrap();
        fs::create_dir_all(dir.path().join("alpha_two")).unwrap();
        fs::create_dir_all(dir.path().join("app.v1")).unwrap();
        fs::write(dir.path().join("report.pdf"), b"x").unwrap();

        // Directory collision preview appends `-2` without splitting on `.`, matching `publish_local_dir`.
        assert_eq!(
            preview_collision_name(&dir.path().join("app.v1").to_string_lossy(), "app.v1", true),
            Some("app.v1-2".to_owned())
        );
        assert_eq!(
            preview_collision_name(
                &dir.path().join("report.pdf").to_string_lossy(),
                "report.pdf",
                false
            ),
            Some("report-2.pdf".to_owned())
        );

        let mut ctrl = RemoteFileController::new();
        ctrl.handle_event(TermEvent::Boss(Box::new(BossMessage::RemoteFile(
            sample_file_msg(),
        ))));
        ctrl.enter_save_mode();
        ctrl.input = format!("{}/al", dir.path().display());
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

        // Shift+Tab (`BackTab`) wraps backward to `alpha_two/`, and Tab returns to `alpha_dir/`.
        ctrl.handle_event(TermEvent::Key(KeyEvent {
            code: KeyCode::BackTab,
            mods: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        }));
        assert!(ctrl.input.ends_with("/alpha_two/"), "got {}", ctrl.input);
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
    }
}
