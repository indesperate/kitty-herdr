use super::HubController;
use crate::hub::model::{FocusCol, HitMap, Mode, PrimaryOscIndex};
use crate::hub::search::default_session_pane;
use crate::hub::tiles::Tile;
use crate::protocol::HubAction;
use ratatui::layout::Position;

impl HubController {
    fn step_panes_scroll(&mut self, up: bool) -> bool {
        let snaps = &self.hit_map.panes_snap_ys;
        if snaps.len() <= 1 {
            return false;
        }
        let pos = snaps
            .iter()
            .rposition(|&s| s <= self.panes_scroll)
            .unwrap_or(0);
        let next_pos = if up {
            pos.saturating_sub(1)
        } else {
            (pos + 1).min(snaps.len() - 1)
        };
        let next_scroll = snaps[next_pos];
        if next_scroll != self.panes_scroll {
            self.panes_scroll = next_scroll;
            return true;
        }
        false
    }

    fn step_sessions_scroll(&mut self, up: bool) -> bool {
        let max_s = self.hit_map.sessions_max_scroll;
        let next = if up {
            self.sessions_scroll.saturating_sub(1)
        } else {
            self.sessions_scroll.saturating_add(1).min(max_s)
        };
        if next != self.sessions_scroll {
            self.sessions_scroll = next;
            return true;
        }
        false
    }

    pub(super) fn step_peek_scroll(&mut self, up: bool, step: usize) -> bool {
        let max_s = self.hit_map.peek_max_scroll;
        if max_s == 0 || step == 0 {
            return false;
        }
        let cur = self.peek_scroll.min(max_s);
        let increase = if self.hit_map.peek_bottom_anchored {
            up
        } else {
            !up
        };
        let next = if increase {
            cur.saturating_add(step).min(max_s)
        } else {
            cur.saturating_sub(step)
        };
        if next != self.peek_scroll {
            self.peek_scroll = next;
            return true;
        }
        false
    }

    pub(super) fn jump_peek_edge(&mut self, top: bool) -> bool {
        let max_s = self.hit_map.peek_max_scroll;
        if max_s == 0 {
            return false;
        }
        let target = if self.hit_map.peek_bottom_anchored {
            if top { max_s } else { 0 }
        } else if top {
            0
        } else {
            max_s
        };
        if target != self.peek_scroll {
            self.peek_scroll = target;
            return true;
        }
        false
    }

    fn step_palette_scroll(&mut self, up: bool) -> bool {
        let max_s = self.hit_map.palette_max_scroll;
        let (scroll, reveal) = match &mut self.mode {
            Mode::Search(s) => (&mut s.scroll, &mut s.reveal_selection),
            Mode::Activity(a) => (&mut a.scroll, &mut a.reveal_selection),
            _ => return false,
        };
        let cur = (*scroll).min(max_s);
        let next = if up {
            cur.saturating_sub(1)
        } else {
            cur.saturating_add(1).min(max_s)
        };
        if next != *scroll {
            *scroll = next;
            *reveal = false;
            return true;
        }
        false
    }

    pub fn handle_mouse_wheel(&mut self, cx: u16, cy: u16, up: bool) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        let pos = Position::new(cx, cy);
        if matches!(self.mode, Mode::Search(_) | Mode::Activity(_)) {
            if HitMap::box_contains(self.hit_map.palette_box, pos) && self.step_palette_scroll(up) {
                self.clear_hover();
                self.last_mouse_pos = None;
                return true;
            }
            return false;
        }
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        match self.hit_map.column_at(pos) {
            Some(FocusCol::Left) => {
                if self.step_sessions_scroll(up) {
                    self.clear_hover();
                    self.last_mouse_pos = None;
                    return true;
                }
                false
            }
            Some(FocusCol::Panes) => {
                if self.step_panes_scroll(up) {
                    self.clear_hover();
                    self.last_mouse_pos = None;
                    return true;
                }
                false
            }
            Some(FocusCol::Peek) => {
                if self.step_peek_scroll(up, 3) {
                    self.last_mouse_pos = None;
                    return true;
                }
                false
            }
            None => false,
        }
    }

    fn update_hover_peek(&mut self) -> bool {
        if !matches!(self.mode, Mode::Normal) || self.hover.tile.is_empty() {
            return false;
        }
        // Keep hover-to-peek sticky once entered so crossing separators or
        // moving below the last tile never snaps Peek back.
        let next_key = if self
            .current_tile()
            .is_some_and(|t| t.key == self.hover.tile)
        {
            ""
        } else {
            self.hover.tile.as_str()
        };
        if self.peek_tile_key == next_key {
            return false;
        }
        let same_inspected = self
            .hit_map
            .tiles
            .iter()
            .find(|t| t.key == self.hover.tile)
            .is_some_and(|tile| {
                self.hit_map
                    .inspected_entry
                    .as_ref()
                    .is_some_and(|e| e.hc_id == tile.entry.hc_id)
            });
        if !same_inspected {
            self.peek_scroll = 0;
        }
        self.peek_tile_key = next_key.to_owned();
        true
    }

    pub fn handle_mouse_move(&mut self, cx: u16, cy: u16) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        // Last-input-wins: ignore duplicate reports from a parked cursor so keyboard
        // navigation in compact floats is never hijacked until the pointer physically moves.
        if self.last_mouse_pos == Some((cx, cy)) {
            return false;
        }
        self.last_mouse_pos = Some((cx, cy));

        let hover = self.hit_map.hover_at(Position::new(cx, cy));
        let hover_changed = self.hover != hover;
        self.hover = hover;

        let mut sel_changed = false;
        if let Mode::Search(s) = &mut self.mode
            && !self.hover.palette_row.is_empty()
            && let Some(idx) = s
                .results
                .iter()
                .position(|it| it.key == self.hover.palette_row)
            && s.sel_idx != idx
        {
            s.sel_idx = idx;
            s.reveal_selection = false;
            sel_changed = true;
        } else if let Mode::Activity(a) = &mut self.mode
            && !self.hover.palette_row.is_empty()
            && let Some(idx) = a
                .items
                .iter()
                .position(|it| it.key == self.hover.palette_row)
            && a.sel_idx != idx
        {
            a.sel_idx = idx;
            a.reveal_selection = false;
            sel_changed = true;
        }

        let peek_changed = self.update_hover_peek();
        hover_changed || sel_changed || peek_changed
    }

    pub fn handle_click(&mut self, cx: u16, cy: u16, right: bool) -> bool {
        if self.hiding || !self.has_snapshot {
            return false;
        }
        let pos = Position::new(cx, cy);
        if matches!(self.mode, Mode::Search(_)) {
            return self.handle_search_click(pos, right);
        }
        if matches!(self.mode, Mode::Activity(_)) {
            return self.handle_activity_click(pos, right);
        }
        if !matches!(self.mode, Mode::Normal) {
            // Ignore the previous frame's actions until the dialog is drawn.
            let Some(modal) = self.hit_map.modal_rect else {
                return false;
            };
            if right {
                return false;
            }
            return match self.hit_map.button_at(pos) {
                "↵" => self.submit_prompt(),
                "y" => self.confirm_delete(true),
                "esc" | "n" => self.cancel_mode(),
                _ if !modal.contains(pos) => self.cancel_mode(),
                _ => false,
            };
        }
        if self.hit_map.modal_rect.is_some() {
            return false;
        }

        let hit = self.hit_map.hover_at(pos);
        if !right {
            if self.hit_map.toast_rect.is_some_and(|r| r.contains(pos)) {
                self.clear_toast();
                return true;
            }
            if self.hit_map.hidden_toggle.is_some_and(|r| r.contains(pos)) {
                self.focus_col = FocusCol::Left;
                let next = !self.snapshot.show_hidden;
                self.run_action(HubAction::SetShowHidden { show_hidden: next }, "");
                return true;
            }
            if !hit.button.is_empty() {
                return self.trigger_action(hit.button);
            }
            if let Some(target) = hit.delete {
                return self.trigger_delete_target(target);
            }
            if let Some(host) = hit.host {
                return self.select_machine(&host);
            }
        }
        if !hit.left.is_empty() {
            let Some(row) = self.rows.iter().find(|r| r.key == hit.left) else {
                return false;
            };
            if right {
                let osc = PrimaryOscIndex::build(&self.snapshot.entries);
                let hc_id = default_session_pane(&row.entry.session, &self.snapshot, &osc.by_hc)
                    .map(|p| p.hc_id.clone())
                    .unwrap_or_default();
                return self.peek_terminal(hc_id);
            }
            if self.selected_key == row.key && self.focus_col == FocusCol::Left {
                return self.trigger_action("↵");
            }
            return self.select_row_key(&hit.left);
        }
        if !hit.tile.is_empty()
            && let Some(ti) = self.hit_map.tiles.iter().position(|t| t.key == hit.tile)
        {
            if right {
                return self.peek_terminal(self.hit_map.tiles[ti].entry.hc_id.clone());
            }
            if self.focus_col == FocusCol::Panes && self.detail_sel_idx == ti {
                return self.trigger_action("↵");
            }
            return self.select_tile(ti, true);
        }

        match (self.hit_map.column_at(pos), right) {
            (Some(FocusCol::Left), false) if self.focus_col != FocusCol::Left => {
                self.focus_col = FocusCol::Left;
                self.tile_selected = false;
                self.peek_tile_key.clear();
                self.clear_hover();
                true
            }
            (Some(FocusCol::Panes), false) if self.focus_col != FocusCol::Panes => {
                let idx = if self
                    .hit_map
                    .tiles
                    .get(self.detail_sel_idx)
                    .is_some_and(Tile::is_visible)
                {
                    self.detail_sel_idx
                } else {
                    self.first_visible_tile_idx()
                };
                self.select_tile(idx, true)
            }
            (Some(FocusCol::Peek), true) => {
                let Some(entry) = &self.hit_map.inspected_entry else {
                    return false;
                };
                self.peek_terminal(entry.hc_id.clone())
            }
            (Some(FocusCol::Peek), false)
                if self.focus_col != FocusCol::Peek && self.current_row().is_some() =>
            {
                self.focus_col = FocusCol::Peek;
                self.clear_hover();
                true
            }
            _ => false,
        }
    }
}
