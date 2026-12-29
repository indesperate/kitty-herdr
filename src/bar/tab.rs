use super::{
    BarHover, HitKind,
    stack::{IconStackCache, MAX_STACK_ICONS, StackKey, icon_str_cp},
};
use crate::protocol::BarTab;
use crate::theme as T;
use ratatui::{style::Color, text::Span};
use std::borrow::Cow;

fn resolve_pane_icon(app: &str, title: &str) -> (&'static str, Color) {
    let raw_app = crate::protocol::collapse_ws(app);
    if !raw_app.is_empty() {
        return T::program_icon(&raw_app);
    }
    let raw_title = crate::protocol::collapse_ws(title);
    T::program_icon_match_title(&raw_title).unwrap_or((T::ICON_PROG_TERM, T::OV1))
}

fn resolve_tab_icon_parts(
    tab: &BarTab,
    raw_app: &str,
    raw_title: &str,
    raw_osc_title: &str,
) -> ((&'static str, Color), bool) {
    // Always trust authoritative `app` when supplied by OSC 7501 or `herdr-core` `pane_meta` so
    // stale Kitty OSC 2 titles left behind by TUIs like `gitui` never stick after returning to
    // shells (`bash`, `zsh`, `nu`, etc.) that do not overwrite OSC 2 on prompt return.
    if !raw_app.is_empty() {
        return (T::program_icon(raw_app), false);
    }
    let title_prog = (!tab.pinned_title
        && raw_osc_title.is_empty()
        && !T::is_shell_program(raw_title))
    .then(|| T::program_icon_match_title(raw_title))
    .flatten();

    let prog_icon = title_prog
        .or_else(|| T::program_icon_match_title(raw_title))
        .unwrap_or((T::ICON_PROG_TERM, T::OV1));

    (prog_icon, title_prog.is_some())
}

/// Whether an inactive tab displays the Rex Signature Blue corner dot on its front capsule.
pub(super) fn tab_has_unseen_dot(tab: &BarTab) -> bool {
    !tab.active && (tab.needs_attention || tab.status == "done")
}

/// Resolve the solo 1-pane Rex capsule key for a tab's active program icon.
pub(super) fn resolve_tab_solo_icon_key(tab: &BarTab) -> Option<StackKey> {
    let raw_title = crate::protocol::collapse_ws(&tab.title);
    let raw_app = crate::protocol::collapse_ws(&tab.app);
    let raw_osc_title = crate::protocol::collapse_ws(&tab.osc_title);
    let ((icon, _), _) = resolve_tab_icon_parts(tab, &raw_app, &raw_title, &raw_osc_title);
    StackKey::from_cps(&[icon_str_cp(icon)], tab_has_unseen_dot(tab))
}

/// Resolve the ordered 2- or 3-icon stack key for multi-pane tabs (`None` for single-pane tabs).
/// Preserves duplicates (no deduplication) with the active pane (`panes[0]`) in front.
pub(super) fn resolve_tab_icon_stack_key(tab: &BarTab) -> Option<StackKey> {
    if tab.panes.len() < 2 {
        return None;
    }
    let mut cps = [0u32; MAX_STACK_ICONS];
    let count = tab.panes.len().min(MAX_STACK_ICONS);
    for (slot, pane) in cps.iter_mut().zip(tab.panes.iter()).take(count) {
        let (icon, _) = resolve_pane_icon(&pane.app, &pane.title);
        *slot = icon_str_cp(icon);
    }
    StackKey::from_cps(&cps[..count], tab_has_unseen_dot(tab))
}

fn resolve_tab_icon_and_title(
    tab: &BarTab,
    index: usize,
    is_remote: bool,
    max_title_w: usize,
) -> ((&'static str, Color), String) {
    let raw_title = crate::protocol::collapse_ws(&tab.title);
    let raw_app = crate::protocol::collapse_ws(&tab.app);
    let raw_osc_title = crate::protocol::collapse_ws(&tab.osc_title);
    let raw_cwd = crate::protocol::collapse_ws(&tab.cwd);

    let (prog_icon, has_title_prog) =
        resolve_tab_icon_parts(tab, &raw_app, &raw_title, &raw_osc_title);

    let title = if tab.pinned_title && !raw_title.is_empty() {
        raw_title
    } else if !raw_osc_title.is_empty() {
        raw_osc_title
    } else if has_title_prog {
        T::first_command_token(&raw_title)
            .unwrap_or(raw_title.as_str())
            .to_owned()
    } else if !raw_app.is_empty() && !T::is_shell_program(&raw_app) {
        raw_app
    } else if !raw_cwd.is_empty() {
        let short = T::short_cwd(&raw_cwd, max_title_w, is_remote);
        if !short.is_empty() {
            short
        } else if !raw_title.is_empty() {
            raw_title
        } else {
            raw_app
        }
    } else if !raw_title.is_empty() {
        raw_title
    } else if !raw_app.is_empty() {
        raw_app
    } else {
        format!("tab {index}")
    };

    (prog_icon, T::truncate(&title, max_title_w))
}

/// Resolve titles, glyphs and split topology once per tab, before dividing up
/// the strip. Fitting pads/truncates to the exact Chrome-style fixed tab width
/// with right-pinned split-layout map and close button.
pub(super) struct TabPill {
    pub id: i64,
    elevated: bool,
    index: String,
    digit_fg: Color,
    bg: Option<Color>,
    underline: Option<Color>,
    cap: Span<'static>,
    program_stack: Option<Span<'static>>,
    program: Span<'static>,
    status: Option<Span<'static>>,
    title: Span<'static>,
    badges: Vec<Span<'static>>,
    close: Span<'static>,
}

/// Shared per-frame rendering context passed into [`TabPill::new`].
#[derive(Clone, Copy)]
pub(super) struct TabRenderCtx<'a> {
    pub max_title_w: usize,
    pub is_remote: bool,
    pub hover: BarHover,
    pub dragging_id: Option<i64>,
    pub frame: usize,
    pub icon_stacks: &'a IconStackCache,
}

impl TabPill {
    pub fn new(tab: &BarTab, index: usize, ctx: TabRenderCtx<'_>) -> Self {
        let TabRenderCtx {
            max_title_w,
            is_remote,
            hover,
            dragging_id,
            frame,
            icon_stacks,
        } = ctx;
        let dragging = dragging_id == Some(tab.tab_id);
        let close_hovered = hover.tab_id == tab.tab_id && hover.kind == Some(HitKind::Close);
        let tab_hovered =
            close_hovered || (hover.tab_id == tab.tab_id && hover.kind == Some(HitKind::Tab));
        let ul = dragging.then_some(T::CYAN);
        let accent = match tab.status.as_str() {
            "error" | "blocked" | "working" => T::state_color(tab.status.as_str()),
            _ => T::CYAN,
        };
        let focused_rail = tab.active || dragging;
        let done_accent = !focused_rail && tab.status == "done";
        let has_status_tint = T::status_accent(&tab.status).is_some();
        // Chrome Seamless: idle inactive tabs sit transparently on the bar surface separated by
        // crisp vertical hairline dividers; active, dragged, hovered, done, and alert tabs lift
        // into elevated attached rounded tabs.
        let elevated = focused_rail || tab_hovered || done_accent || has_status_tint;
        let body_bg = elevated.then(|| {
            if dragging || (tab.active && tab_hovered && !has_status_tint) {
                T::blend(T::CYAN, 0.22)
            } else if tab.active && !has_status_tint {
                T::blend(T::CYAN, 0.14)
            } else {
                T::surface_bg(&tab.status, frame, tab.active, true, tab_hovered)
            }
        });
        let digit_fg = if focused_rail {
            T::CYAN
        } else if done_accent {
            T::GREEN
        } else if tab_hovered {
            T::MAUVE
        } else {
            T::blend(T::MAUVE, 0.72)
        };
        let (title_fg, title_bold) = if focused_rail {
            (T::TEXT, true)
        } else if tab_hovered {
            (T::TEXT, false)
        } else {
            (T::SUB0, false)
        };
        let left_cap = match body_bg {
            Some(bg) if focused_rail => T::pill_left_rail(bg),
            Some(bg) if done_accent => T::pill_left_done(bg),
            Some(bg) => T::pill_left(bg),
            None => T::span_full(" ", Some(T::OV0), None, false, ul),
        };

        let ((icon, icon_fg), title) =
            resolve_tab_icon_and_title(tab, index, is_remote, max_title_w);
        let unseen = tab_has_unseen_dot(tab);
        let program = StackKey::from_cps(&[icon_str_cp(icon)], unseen)
            .and_then(|key| icon_stacks.get(key))
            .map_or_else(
                || {
                    T::span_full(
                        format!("{icon}{}", T::icon_gap(icon)),
                        Some(icon_fg),
                        body_bg,
                        false,
                        ul,
                    )
                },
                |glyphs| {
                    T::span_full(
                        glyphs.to_padded_string(),
                        Some(T::OV0),
                        body_bg,
                        false,
                        ul,
                    )
                },
            );
        // Composite 4-cell (2-pane) or 5-cell (3-pane) Rex capsule stack uses true alpha=0
        // `clip=N,evenodd` cutouts so it renders cleanly on both transparent and tinted tabs.
        let program_stack = resolve_tab_icon_stack_key(tab)
            .and_then(|key| icon_stacks.get(key))
            .map(|glyphs| {
                T::span_full(
                    glyphs.to_padded_string(),
                    Some(T::OV0),
                    body_bg,
                    false,
                    ul,
                )
            });
        let title = T::span_full(title, Some(title_fg), body_bg, title_bold, ul);
        // Done uses the green cap and digit, never a glyph that shifts the tabs.
        let status = T::is_pulsing_state(&tab.status).then(|| {
            let (glyph, color) = T::state_glyph_with_progress(&tab.status, tab.progress, frame);
            let text = if tab.status_count > 1 {
                T::icon_text(&glyph, &tab.status_count.to_string())
            } else {
                glyph
            };
            T::span_full(text, Some(color), body_bg, title_bold, ul)
        });

        let mut badges = Vec::new();
        if tab.is_zoomed() {
            badges.push((
                Cow::Borrowed(T::ICON_ZOOM),
                if tab.active { T::CYAN } else { T::OV1 },
            ));
        } else if let Some(split_map) = tab.split_map() {
            let split_col = if tab.active {
                accent
            } else if matches!(tab.status.as_str(), "error" | "blocked") {
                T::pulse_color(&tab.status, frame)
            } else {
                T::OV1
            };
            badges.push((Cow::Owned(T::split_map_glyph(split_map)), split_col));
        }

        let badges = badges
            .into_iter()
            .map(|(icon, fg)| T::span_full(icon, Some(fg), body_bg, false, ul))
            .collect();

        let close_fg = if close_hovered {
            T::RED
        } else if tab_hovered {
            T::SUB1
        } else if tab.active {
            T::blend(accent, 0.48)
        } else {
            T::SURFACE1
        };
        let close = T::span_full(
            if dragging { " " } else { "×" },
            Some(close_fg),
            body_bg,
            close_hovered,
            ul,
        );
        Self {
            id: tab.tab_id,
            elevated,
            index: index.to_string(),
            digit_fg,
            bg: body_bg,
            underline: ul,
            cap: left_cap,
            program_stack,
            program,
            status,
            title,
            badges,
            close,
        }
    }

    pub fn is_elevated(&self) -> bool {
        self.elevated
    }

    fn prefix_width(&self) -> usize {
        self.index.len() + 2 // left cap, digit(s), space
    }

    pub fn fit(
        mut self,
        width: usize,
        closable: bool,
        leading_divider: bool,
    ) -> (Vec<Span<'static>>, bool) {
        if width == 0 {
            return (Vec::new(), false);
        }
        let prefix = self.prefix_width();
        let left_cap = if !self.elevated && leading_divider {
            T::span_full(
                T::VG_TAB_DIV.to_string(),
                Some(T::SURFACE1),
                None,
                false,
                self.underline,
            )
        } else {
            self.cap
        };
        let right_cap = match self.bg {
            Some(bg) => T::pill_right(bg),
            None => T::span_full(" ", Some(T::OV0), None, false, self.underline),
        };
        let digit = |text| {
            T::span_full(
                text,
                Some(self.digit_fg),
                self.bg,
                true,
                self.underline,
            )
        };
        let pad_span = |n: usize| {
            T::span_full(
                " ".repeat(n),
                Some(T::OV0),
                self.bg,
                false,
                self.underline,
            )
        };
        if width < prefix {
            let txt = T::truncate(&self.index, width);
            let pad = width.saturating_sub(T::display_width(&txt));
            let mut spans = vec![digit(txt)];
            if pad > 0 {
                spans.push(pad_span(pad));
            }
            return (spans, false);
        }
        if width < prefix + 2 {
            let pad = width.saturating_sub(self.index.len() + 2);
            let mut spans = vec![left_cap, digit(self.index)];
            if pad > 0 {
                spans.push(pad_span(pad));
            }
            spans.push(right_cap);
            return (spans, false);
        }

        let show_close = closable && width >= prefix + 5;
        let mut remaining = width - prefix - if show_close { 3 } else { 1 };
        // Preserve at least one cell for the title. Status outranks the program
        // icon, followed by layout badges, in that order.
        let mut reserve = |need: usize| {
            if need >= remaining {
                return false;
            }
            remaining -= need;
            true
        };
        let status = self.status.filter(|s| reserve(separated_width(s)));
        let program = if let Some(stack) = self.program_stack
            && reserve(T::display_width(&stack.content))
        {
            Some(stack)
        } else if reserve(T::display_width(&self.program.content)) {
            Some(self.program)
        } else {
            None
        };
        self.badges.retain(|s| reserve(separated_width(s)));
        if T::display_width(&self.title.content) > remaining {
            self.title.content = T::truncate(&self.title.content, remaining).into();
        }
        let title_w = T::display_width(&self.title.content);
        let pad = remaining.saturating_sub(title_w);

        let mut spans = vec![left_cap, digit(format!("{} ", self.index))];
        if let Some(program) = program {
            spans.push(program);
        }
        if let Some(status) = status {
            spans.push(status);
            spans.push(pad_span(1));
        }
        spans.push(self.title);
        if pad > 0 {
            spans.push(pad_span(pad));
        }
        for badge in self.badges {
            spans.push(pad_span(1));
            spans.push(badge);
        }
        if show_close {
            spans.push(pad_span(1));
            spans.push(self.close);
        }
        spans.push(right_cap);
        (spans, show_close)
    }
}

fn separated_width(span: &Span<'_>) -> usize {
    T::display_width(&span.content) + 1
}
