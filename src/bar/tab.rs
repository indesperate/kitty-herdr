use super::{
    BarHover, HitKind,
    stack::{IconStackCache, MAX_STACK_ICONS, StackKey, icon_str_cp},
};
use crate::protocol::BarTab;
use crate::theme as T;
use ratatui::{style::Color, text::Span};
use std::borrow::Cow;

fn resolve_pane_icon(app: &str, title: &str, allow_fast_title: bool) -> (&'static str, Color) {
    let raw_app = crate::protocol::collapse_ws(app);
    let raw_title = crate::protocol::collapse_ws(title);
    let fast_title_prog = (allow_fast_title
        && (raw_app.is_empty() || T::is_shell_program(&raw_app))
        && !T::is_shell_program(&raw_title))
    .then(|| T::program_icon_match_title(&raw_title))
    .flatten();
    fast_title_prog
        .or_else(|| T::program_icon_match(&raw_app))
        .or_else(|| T::program_icon_match_title(&raw_title))
        .unwrap_or((T::ICON_TERM, T::OV1))
}

fn resolve_tab_icon_parts(
    tab: &BarTab,
    raw_app: &str,
    raw_title: &str,
    raw_osc_title: &str,
) -> ((&'static str, Color), bool) {
    // 0ms fast-path when daemon `app` is absent (unmanaged Kitty tab) or still reports a shell
    // (e.g. fish already updated OSC 2 to "btop ~" or "gitui ~" right before herdr-core's
    // 500ms watch_foreground emits "foreground").
    let fast_title_prog = (!tab.pinned_title
        && raw_osc_title.is_empty()
        && (raw_app.is_empty() || T::is_shell_program(raw_app))
        && !T::is_shell_program(raw_title))
    .then(|| T::program_icon_match_title(raw_title))
    .flatten();

    let prog_icon = fast_title_prog
        .or_else(|| T::program_icon_match(raw_app))
        .or_else(|| T::program_icon_match_title(raw_title))
        .unwrap_or((T::ICON_TERM, T::OV1));

    (prog_icon, fast_title_prog.is_some())
}

/// Resolve the solo 1-pane glass capsule key for a tab's active program icon.
pub(super) fn resolve_tab_solo_icon_key(tab: &BarTab) -> Option<StackKey> {
    let raw_title = crate::protocol::collapse_ws(&tab.title);
    let raw_app = crate::protocol::collapse_ws(&tab.app);
    let raw_osc_title = crate::protocol::collapse_ws(&tab.osc_title);
    let ((icon, _), _) = resolve_tab_icon_parts(tab, &raw_app, &raw_title, &raw_osc_title);
    StackKey::from_cps(&[icon_str_cp(icon)])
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
        let (icon, _) = resolve_pane_icon(&pane.app, &pane.title, true);
        *slot = icon_str_cp(icon);
    }
    StackKey::from_cps(&cps[..count])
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

    let (prog_icon, has_fast_title_prog) =
        resolve_tab_icon_parts(tab, &raw_app, &raw_title, &raw_osc_title);

    let title = if tab.pinned_title && !raw_title.is_empty() {
        raw_title
    } else if !raw_osc_title.is_empty() {
        raw_osc_title
    } else if has_fast_title_prog {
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
/// the strip. Fitting only removes optional spans and shortens the title.
pub(super) struct TabPill {
    pub id: i64,
    index: String,
    digit_fg: Color,
    bg: Color,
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
        let body_bg = if dragging || (tab.active && tab_hovered && !has_status_tint) {
            T::blend(T::CYAN, 0.22)
        } else if tab.active && !has_status_tint {
            T::blend(T::CYAN, 0.14)
        } else {
            T::surface_bg(&tab.status, frame, tab.active, true, tab_hovered)
        };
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
        let left_cap = if focused_rail {
            T::pill_left_rail(body_bg)
        } else if done_accent {
            T::pill_left_done(body_bg)
        } else {
            T::pill_left(body_bg)
        };

        let ((icon, icon_fg), title) =
            resolve_tab_icon_and_title(tab, index, is_remote, max_title_w);
        let program = StackKey::from_cps(&[icon_str_cp(icon)])
            .and_then(|key| icon_stacks.get(key))
            .map_or_else(
                || {
                    T::span_full(
                        format!("{icon}{}", T::icon_gap(icon)),
                        Some(icon_fg),
                        Some(body_bg),
                        false,
                        ul,
                    )
                },
                |glyphs| {
                    T::span_full(
                        glyphs.to_padded_string(),
                        Some(body_bg),
                        Some(body_bg),
                        false,
                        ul,
                    )
                },
            );
        // Composite 4-cell (2-pane) or 6-cell (3-pane) glass capsule stack uses cell `fg = body_bg`
        // for seamless halo cutouts between overlapping capsules.
        let program_stack = resolve_tab_icon_stack_key(tab)
            .and_then(|key| icon_stacks.get(key))
            .map(|glyphs| {
                T::span_full(
                    glyphs.to_padded_string(),
                    Some(body_bg),
                    Some(body_bg),
                    false,
                    ul,
                )
            });
        let title = T::span_full(title, Some(title_fg), Some(body_bg), title_bold, ul);
        // Done uses the green cap and digit, never a glyph that shifts the tabs.
        let status = T::is_pulsing_state(&tab.status).then(|| {
            let (glyph, color) = T::state_glyph_with_progress(&tab.status, tab.progress, frame);
            let text = if tab.status_count > 1 {
                T::icon_text(&glyph, &tab.status_count.to_string())
            } else {
                glyph
            };
            T::span_full(text, Some(color), Some(body_bg), title_bold, ul)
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
        if tab.needs_attention && !tab.active && tab.status != "done" {
            badges.push((Cow::Borrowed(T::ICON_UNSEEN), T::YELLOW));
        }

        let badges = badges
            .into_iter()
            .map(|(icon, fg)| T::span_full(icon, Some(fg), Some(body_bg), false, ul))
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
            Some(body_bg),
            close_hovered,
            ul,
        );
        Self {
            id: tab.tab_id,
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

    fn prefix_width(&self) -> usize {
        self.index.len() + 2 // left cap, digit(s), space
    }

    pub fn ideal_width(&self, closable: bool) -> usize {
        let program_w = self
            .program_stack
            .as_ref()
            .map_or_else(
                || T::display_width(&self.program.content),
                |s| T::display_width(&s.content),
            );
        self.prefix_width()
            + program_w
            + self.status.as_ref().map_or(0, separated_width)
            + T::display_width(&self.title.content)
            + self.badges.iter().map(separated_width).sum::<usize>()
            + if closable { 3 } else { 1 }
    }

    pub fn fit(mut self, width: usize, closable: bool) -> (Vec<Span<'static>>, bool) {
        let prefix = self.prefix_width();
        let digit = |text| {
            T::span_full(
                text,
                Some(self.digit_fg),
                Some(self.bg),
                true,
                self.underline,
            )
        };
        if width < prefix {
            return (vec![digit(T::truncate(&self.index, width))], false);
        }
        if width < prefix + 2 {
            return (
                vec![self.cap, digit(self.index), T::pill_right(self.bg)],
                false,
            );
        }

        let show_close = closable && width >= prefix + 5;
        let mut remaining = width - prefix - if show_close { 3 } else { 1 };
        // Preserve at least one cell for the title. Status outranks the program
        // icon, followed by progress, layout and attention, in that order.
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

        let fg = self.title.style.fg;
        let space = || T::span_full(" ", fg, Some(self.bg), false, self.underline);
        let mut spans = vec![self.cap, digit(format!("{} ", self.index))];
        if let Some(program) = program {
            spans.push(program);
        }
        if let Some(status) = status {
            spans.push(status);
            spans.push(space());
        }
        spans.push(self.title);
        for badge in self.badges {
            spans.push(space());
            spans.push(badge);
        }
        if show_close {
            spans.push(space());
            spans.push(self.close);
        }
        spans.push(T::pill_right(self.bg));
        (spans, show_close)
    }
}

fn separated_width(span: &Span<'_>) -> usize {
    T::display_width(&span.content) + 1
}
