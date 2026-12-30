use super::{FrameView, chrome::scroll_indicator_spans, format_elapsed};
use crate::hub::model::{HitMap, LeftRow, Mode, inspector_pane_rank};
use crate::hub::state::HubController;
use crate::hub::tiles::Tile;
use crate::protocol::{StatusEntry, StatusSnapshot, collapse_ws};
use crate::session::split_session_display;
use crate::theme as T;
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span};

fn sub_agents_for<'a>(entry: &StatusEntry, snapshot: &'a StatusSnapshot) -> Vec<&'a StatusEntry> {
    if entry.section != "osc" || entry.hc_id.is_empty() {
        return Vec::new();
    }
    let subs: Vec<&StatusEntry> = snapshot
        .entries
        .iter()
        .filter(|e| e.section == "osc" && e.hc_id == entry.hc_id && e.key != entry.key)
        .collect();
    if subs.len() == 1
        && entry.record_id.is_empty()
        && !subs[0].record_id.contains('/')
        && subs[0].state == entry.state
        && subs[0].kind == entry.kind
        && subs[0].progress == entry.progress
        && subs[0].title == entry.title
        && subs[0].msg == entry.msg
    {
        return Vec::new();
    }
    subs
}

fn wrap_text(text: &str, max_w: usize) -> Vec<String> {
    let joined = collapse_ws(text);
    let clean = T::ensure_pua_spacing(&joined);
    if clean.is_empty() || max_w == 0 {
        return Vec::new();
    }
    if T::display_width(&clean) <= max_w {
        return vec![clean];
    }
    let words: Vec<&str> = clean.split(' ').collect();
    let mut cur = String::new();
    for (i, &w) in words.iter().enumerate() {
        let cand = if cur.is_empty() {
            w.to_owned()
        } else {
            format!("{cur} {w}")
        };
        if T::display_width(&cand) <= max_w {
            cur = cand;
            continue;
        }
        if !cur.is_empty() {
            return vec![cur, T::truncate(&words[i..].join(" "), max_w)];
        }
        let rest = words[i + 1..].join(" ");
        return if rest.is_empty() {
            vec![T::truncate(w, max_w)]
        } else {
            vec![T::truncate(w, max_w), T::truncate(&rest, max_w)]
        };
    }
    if cur.is_empty() {
        Vec::new()
    } else {
        vec![cur]
    }
}

pub(super) struct InspectedPane<'a> {
    pub(super) hc_id: &'a str,
    pub(super) osc: Option<&'a StatusEntry>,
    pub(super) pane: Option<&'a StatusEntry>,
}

impl InspectedPane<'_> {
    pub(super) fn window_id(&self) -> Option<i64> {
        self.pane
            .and_then(|p| p.window_id)
            .or_else(|| self.osc.and_then(|e| e.window_id))
    }
}

struct InspectorBody {
    card_bg: Color,
    lines: Vec<Vec<Span<'static>>>,
    meta: PeekScrollMeta,
}

struct InspectorView {
    header_left: Vec<Span<'static>>,
    header_right: Vec<Span<'static>>,
    card_bg: Color,
    lines: Vec<Vec<Span<'static>>>,
    meta: PeekScrollMeta,
}

/// Use exactly the pane order that navigation and mouse hits use. Tied
/// urgency goes to the first pane in layout order.
pub(super) fn resolve_inspected_pane<'a>(
    view: &FrameView<'a>,
    tiles: &'a [Tile],
) -> Option<InspectedPane<'a>> {
    let ctrl = view.ctrl;
    let inspect = |tile: &'a Tile| {
        let hc_id = tile.entry.hc_id.as_str();
        InspectedPane {
            hc_id,
            pane: Some(&tile.entry),
            osc: view.osc_by_hc.get(hc_id).copied(),
        }
    };
    if !ctrl.peek_tile_key.is_empty()
        && let Some(tile) = tiles.iter().find(|t| t.key == ctrl.peek_tile_key)
    {
        return Some(inspect(tile));
    }
    if ctrl.has_tile_selection()
        && let Some(tile) = tiles.get(ctrl.detail_sel_idx)
    {
        return Some(inspect(tile));
    }
    tiles
        .iter()
        .map(|tile| (tile, inspect(tile)))
        .min_by_key(|(tile, pane)| {
            std::cmp::Reverse(inspector_pane_rank(pane.osc, pane.pane, tile.is_active))
        })
        .map(|(_, pane)| pane)
}

fn has_active_toast(ctrl: &HubController) -> bool {
    matches!(ctrl.mode, Mode::Normal) && (ctrl.toast.is_some() || !ctrl.snapshot.error.is_empty())
}

struct InspectorHeaderSpec<'a> {
    width: usize,
    hc_id: &'a str,
    is_open: bool,
    is_hidden: bool,
    cwd: &'a str,
    is_remote: bool,
    panel_bg: Color,
    focused: bool,
    hints: Vec<Span<'static>>,
}

fn fallback_peek_header(width: usize, focused: bool, panel_bg: Color) -> Vec<Span<'static>> {
    let fg = if focused { T::CYAN } else { T::OV1 };
    let mut left_hdr = vec![T::span_styled(
        T::ICON_TERM,
        Some(fg),
        Some(panel_bg),
        focused,
    )];
    if width >= 15 {
        left_hdr.push(T::span_styled(
            format!("{}peek", T::icon_gap(T::ICON_TERM)),
            Some(fg),
            Some(panel_bg),
            focused,
        ));
    }
    left_hdr
}

fn build_inspector_header(
    spec: InspectorHeaderSpec<'_>,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let InspectorHeaderSpec {
        width,
        hc_id,
        is_open,
        is_hidden,
        cwd,
        is_remote,
        panel_bg,
        focused,
        hints,
    } = spec;
    let outer = Some(panel_bg);
    let inner = width.saturating_sub(2);
    let mut left: Vec<Span<'static>> = Vec::new();
    let hc_max = (inner / 2).saturating_sub(3).max(4);
    if !hc_id.is_empty() && width >= 10 {
        let (st_icon, st_col) = if is_hidden && !is_open {
            (T::ICON_GHOST, T::OV1)
        } else {
            T::session_icon(is_open, is_hidden)
        };
        left.push(T::span_styled(
            format!("{st_icon}{}", T::icon_gap(st_icon)),
            Some(st_col),
            outer,
            false,
        ));
        left.push(T::span_styled(
            T::truncate(hc_id, hc_max),
            Some(if focused { T::CYAN } else { T::TEXT }),
            outer,
            true,
        ));
    } else {
        left = fallback_peek_header(width, focused, panel_bg);
    }
    let left_w = T::spans_width(&left);

    let mut right: Vec<Span<'static>> = Vec::new();
    let hints_w = T::spans_width(&hints);
    let hints_extra = if hints_w > 0 { hints_w + 1 } else { 0 };
    let folder_prefix = format!("{}{}", T::ICON_FOLDER, T::icon_gap(T::ICON_FOLDER));
    let folder_w = T::display_width(&folder_prefix);
    let cwd_max = inner.saturating_sub(left_w + 2 + folder_w + hints_extra);
    if !cwd.is_empty() && cwd_max >= 4 {
        let short = T::short_cwd(cwd, cwd_max, is_remote);
        let short = if T::display_width(&short) > cwd_max {
            T::truncate(&short, cwd_max)
        } else {
            short
        };
        if !short.is_empty() {
            right.push(T::span_styled(folder_prefix, Some(T::PEACH), outer, false));
            right.push(T::span_styled(short, Some(T::SUB0), outer, false));
        }
    }
    if !hints.is_empty() {
        if !right.is_empty() {
            right.push(T::span_styled(" ", None, outer, false));
        }
        right.extend(hints);
    }
    (left, right)
}

#[derive(Default, Clone, Copy)]
struct PeekScrollMeta {
    peek_scroll: usize,
    max_scroll: usize,
    page_step: usize,
    bottom_anchored: bool,
    has_above: bool,
    has_below: bool,
}

#[derive(Clone, Copy)]
struct PeekStyle {
    bar_col: Color,
    card_bg: Color,
    panel_bg: Color,
    is_alert: bool,
}

impl PeekStyle {
    fn prefix(self) -> Vec<Span<'static>> {
        vec![
            T::span_styled(" ", None, Some(self.panel_bg), false),
            T::span_styled(
                T::VG_GUTTER_BAR.to_string(),
                Some(self.bar_col),
                Some(self.card_bg),
                self.is_alert,
            ),
            T::span_styled(" ", None, Some(self.card_bg), false),
        ]
    }
}

fn push_peek_tail(
    out: &mut Vec<Vec<Span<'static>>>,
    ctx: &InspectorCtx<'_>,
    style: PeekStyle,
) -> PeekScrollMeta {
    let preview_lines = ctx.preview_lines;
    let is_open = ctx.is_open;
    let max_lines = ctx.layout.max_lines;
    let requested_scroll = ctx.peek_scroll;
    let content_w = ctx.content_w;
    let card_bg = style.card_bg;
    if let Some(wid) = ctx.inspected_wid
        && let Some(lines) = preview_lines
        && !lines.is_empty()
    {
        // Metadata can fill a short inspector. Keep a scrollable live row
        // rather than dropping the entire terminal preview.
        out.truncate(max_lines.saturating_sub(1));
        let avail = max_lines.saturating_sub(out.len());
        let need_sep = !out.is_empty() && avail >= 3;
        if need_sep {
            let mut sep = style.prefix();
            sep.push(T::span_styled(
                "─".repeat(content_w),
                Some(T::SURFACE1),
                Some(card_bg),
                false,
            ));
            out.push(sep);
        }
        let rows = avail.saturating_sub(usize::from(need_sep));
        let max_scroll = lines.len().saturating_sub(rows);
        let scroll = requested_scroll.min(max_scroll);
        let end = lines.len() - scroll;
        let start = end.saturating_sub(rows);
        let ctrl = ctx.view.ctrl;
        for line_idx in start..end {
            let mut segs = style.prefix();
            segs.extend(ctrl.render_preview_line(wid, line_idx, content_w, card_bg));
            out.push(segs);
        }
        for _ in (end - start)..rows {
            out.push(style.prefix());
        }
        return PeekScrollMeta {
            peek_scroll: scroll,
            max_scroll,
            page_step: (rows / 2).max(1),
            bottom_anchored: true,
            has_above: start > 0,
            has_below: scroll > 0,
        };
    }

    if out.is_empty() && preview_lines.is_some() {
        let mut row = style.prefix();
        row.push(T::span_styled(
            "(empty)",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        out.push(row);
    } else if out.is_empty() && is_open {
        let mut row = style.prefix();
        row.push(T::span_styled(
            "loading preview…",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        out.push(row);
    } else if !is_open {
        let mut hint = style.prefix();
        hint.push(T::span_styled(
            "detached · press ",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        hint.push(T::span_styled("p", Some(T::CYAN), Some(card_bg), true));
        hint.push(T::span_styled(
            " to peek",
            Some(T::OV1),
            Some(card_bg),
            false,
        ));
        out.push(hint);
    }

    if out.len() > max_lines {
        let max_scroll = out.len() - max_lines;
        let scroll = requested_scroll.min(max_scroll);
        *out = out.drain(..).skip(scroll).take(max_lines).collect();
        return PeekScrollMeta {
            peek_scroll: scroll,
            max_scroll,
            page_step: (max_lines / 2).max(1),
            bottom_anchored: false,
            has_above: scroll > 0,
            has_below: scroll < max_scroll,
        };
    }
    if is_open {
        // Keep open pane cards at full height while waiting for live preview lines.
        while out.len() < max_lines {
            out.push(style.prefix());
        }
    }
    PeekScrollMeta {
        page_step: 1,
        ..Default::default()
    }
}

#[derive(Clone, Copy)]
struct PeekLayout {
    area: Rect,
    use_caps: bool,
    max_lines: usize,
}

impl PeekLayout {
    fn new(area: Rect) -> Self {
        let use_caps = area.height >= 3 && area.width > 2;
        let chrome_rows = if use_caps { 2 } else { 0 };
        Self {
            area,
            use_caps,
            max_lines: (area.height as usize).saturating_sub(chrome_rows).max(1),
        }
    }
}

struct InspectorCtx<'a> {
    view: &'a FrameView<'a>,
    layout: PeekLayout,
    width: usize,
    inner_w: usize,
    content_w: usize,
    inspected_wid: Option<i64>,
    is_open: bool,
    preview_lines: Option<&'a [String]>,
    has_live_preview: bool,
    peek_scroll: usize,
    panel_bg: Color,
    resting_bg: Color,
    focused: bool,
}

fn build_plain_inspector(ctx: InspectorCtx<'_>) -> InspectorBody {
    let mut out = Vec::new();
    let bar_col = if ctx.focused { T::CYAN } else { T::SURFACE2 };
    let meta = push_peek_tail(
        &mut out,
        &ctx,
        PeekStyle {
            bar_col,
            card_bg: ctx.resting_bg,
            panel_bg: ctx.panel_bg,
            is_alert: ctx.focused,
        },
    );
    InspectorBody {
        card_bg: ctx.resting_bg,
        lines: out,
        meta,
    }
}

fn push_sub_agent_rows(
    out: &mut Vec<Vec<Span<'static>>>,
    e: &StatusEntry,
    ctx: &InspectorCtx<'_>,
    style: PeekStyle,
) {
    let ctrl = ctx.view.ctrl;
    let now_ms = ctx.view.now_ms;
    let subs = sub_agents_for(e, &ctrl.snapshot);
    if subs.is_empty() {
        return;
    }
    let card_bg = style.card_bg;
    let sub_cap = if ctx.has_live_preview { 2 } else { subs.len() };
    let shown = &subs[..subs.len().min(sub_cap)];
    for (i, sub) in shown.iter().enumerate() {
        let (sg, sgc) = T::state_glyph_with_progress(&sub.state, sub.progress, ctrl.anim_frame);
        let raw_label = if !sub.title.is_empty() {
            sub.title.as_str()
        } else if !sub.record_id.is_empty() {
            sub.record_id.rsplit('/').next().unwrap_or("sub")
        } else if !sub.app.is_empty() {
            sub.app.as_str()
        } else {
            "sub"
        };
        let pct_v = match sub.progress {
            Some(p) if matches!(sub.state.as_str(), "working" | "blocked") => {
                format!(" {p}%")
            }
            _ => String::new(),
        };
        let max_label = if !sub.msg.is_empty() {
            ctx.inner_w.saturating_sub(20).clamp(8, 22)
        } else {
            ctx.inner_w.saturating_sub(10).max(8)
        };
        let mut segs = style.prefix();
        let branch = if i + 1 == shown.len() {
            format!("{} ", T::VG_TREE_END)
        } else {
            format!("{} ", T::VG_TREE_TEE)
        };
        segs.push(T::span_styled(
            branch,
            Some(T::SURFACE2),
            Some(card_bg),
            false,
        ));
        segs.push(T::span_styled(
            T::icon_text(&sg, &T::truncate(raw_label, max_label)),
            Some(sgc),
            Some(card_bg),
            true,
        ));
        if !pct_v.is_empty() {
            segs.push(T::span_styled(pct_v, Some(sgc), Some(card_bg), false));
        }
        if sub.is_unseen_attention() && T::spans_width(&segs) + 3 <= ctx.width.saturating_sub(1) {
            segs.push(T::span_styled(
                format!(" {}", T::ICON_UNSEEN),
                Some(T::BLUE),
                Some(card_bg),
                true,
            ));
        }
        if T::is_program_status(&sub.state)
            && let Some(dur) = format_elapsed(sub.status_since_ms, now_ms)
            && T::spans_width(&segs) + 1 + T::display_width(&dur) <= ctx.width.saturating_sub(1)
        {
            segs.push(T::span_styled(
                format!(" {dur}"),
                Some(T::OV1),
                Some(card_bg),
                false,
            ));
        }
        let mb = ctx.width.saturating_sub(2 + T::spans_width(&segs));
        if !sub.msg.is_empty() && mb >= 3 {
            segs.push(T::span_styled(
                format!(" {}", T::truncate(&sub.msg, mb)),
                Some(T::SUB0),
                Some(card_bg),
                false,
            ));
        }
        out.push(segs);
    }
}

fn build_osc_inspector(e: &StatusEntry, ctx: InspectorCtx<'_>) -> InspectorBody {
    let ctrl = ctx.view.ctrl;
    let scol = T::state_color(&e.state);
    let is_alert = T::is_program_status(&e.state);
    let card_bg = T::status_card_bg_on(&e.state, ctrl.anim_frame, ctx.resting_bg);
    let bar_col = if is_alert {
        T::pulse_color(&e.state, ctrl.anim_frame)
    } else if ctx.focused {
        T::CYAN
    } else {
        T::SURFACE2
    };
    let style = PeekStyle {
        bar_col,
        card_bg,
        panel_bg: ctx.panel_bg,
        is_alert: is_alert || ctx.focused,
    };

    let mut out = Vec::new();
    let unseen = e.is_unseen_attention();
    let elapsed = T::is_program_status(&e.state)
        .then(|| format_elapsed(e.status_since_ms, ctx.view.now_ms))
        .flatten();
    let state_label = if is_alert {
        e.state.to_ascii_uppercase()
    } else {
        e.state.clone()
    };

    let detail = if !e.msg.is_empty() {
        e.msg.as_str()
    } else if e.title != e.app {
        e.title.as_str()
    } else {
        ""
    };

    let mut st_segs = style.prefix();
    st_segs.extend(T::state_spans(
        &e.state,
        ctrl.anim_frame,
        &state_label,
        scol,
        Some(card_bg),
        is_alert,
    ));
    if let Some(kind) = e.kind.as_deref()
        && !kind.is_empty()
    {
        st_segs.push(T::span_styled("  ", None, Some(card_bg), false));
        st_segs.extend(T::kind_spans(kind, Some(card_bg)));
    }

    let mut right_meta: Vec<Span<'static>> = Vec::new();
    if unseen {
        right_meta.push(T::span_styled(
            T::ICON_UNSEEN,
            Some(T::BLUE),
            Some(card_bg),
            true,
        ));
    }
    if let Some(ref dur) = elapsed {
        if !right_meta.is_empty() {
            right_meta.push(T::span_styled(" ", None, Some(card_bg), false));
        }
        right_meta.push(T::span_styled(
            dur.clone(),
            Some(if unseen { scol } else { T::SUB0 }),
            Some(card_bg),
            unseen,
        ));
    }
    let meta_w = T::spans_width(&right_meta);
    let mut inline_detail_used = false;
    if ctx.has_live_preview && !detail.is_empty() {
        let cur_w = T::spans_width(&st_segs);
        let avail_msg = ctx
            .width
            .saturating_sub(1 + cur_w + 1 + meta_w + usize::from(meta_w > 0) + 1);
        if avail_msg >= 10 {
            let short = T::truncate(&collapse_ws(detail), avail_msg);
            st_segs.push(T::span_styled(" ", None, Some(card_bg), false));
            st_segs.push(T::span_styled(
                short,
                Some(T::TEXT),
                Some(card_bg),
                e.state == "blocked",
            ));
            inline_detail_used = true;
        }
    }
    if meta_w > 0 {
        let cur_w = T::spans_width(&st_segs);
        if cur_w + 1 + meta_w < ctx.width.saturating_sub(1) {
            let gap = if inline_detail_used {
                ctx.width.saturating_sub(1 + cur_w + meta_w + 1).max(1)
            } else {
                1
            };
            st_segs.push(T::span_styled(" ".repeat(gap), None, Some(card_bg), false));
            st_segs.extend(right_meta);
        }
    }
    out.push(st_segs);

    if !detail.is_empty() && !inline_detail_used {
        let detail_lines = wrap_text(detail, ctx.inner_w.saturating_sub(4).max(8));
        let limit = if ctx.has_live_preview {
            1
        } else {
            detail_lines.len()
        };
        for wl in detail_lines.into_iter().take(limit) {
            let mut segs = style.prefix();
            segs.push(T::span_styled(
                wl,
                Some(T::TEXT),
                Some(card_bg),
                e.state == "blocked",
            ));
            out.push(segs);
        }
    }

    if let Some(prog) = e.progress
        && matches!(e.state.as_str(), "working" | "blocked")
    {
        let pct_str = format!(" {prog}%");
        let bw = ctx
            .inner_w
            .saturating_sub(4 + T::display_width(&pct_str))
            .clamp(8, 30);
        let mut bar_segs = style.prefix();
        bar_segs.extend(T::progress_bar_spans(
            prog,
            bw,
            scol,
            card_bg,
            ctrl.anim_frame,
            e.state == "working",
        ));
        bar_segs.push(T::span_styled(pct_str, Some(scol), Some(card_bg), true));
        out.push(bar_segs);
    }

    push_sub_agent_rows(&mut out, e, &ctx, style);

    let meta = push_peek_tail(&mut out, &ctx, style);

    InspectorBody {
        card_bg,
        lines: out,
        meta,
    }
}

fn build_inspector(
    inspected: &InspectedPane<'_>,
    view: &FrameView<'_>,
    layout: PeekLayout,
    row: &LeftRow,
    panel_bg: Color,
    focused: bool,
) -> Option<InspectorView> {
    let ctrl = view.ctrl;
    let inspected_wid = inspected.window_id();
    let width = layout.area.width as usize;
    let is_remote = split_session_display(&row.entry.session).0.is_some();
    let cwd = inspected
        .osc
        .map(|e| e.cwd.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            inspected
                .pane
                .map(|p| p.cwd.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("");
    let is_open = inspected_wid.is_some();
    if inspected.osc.is_none() && inspected.hc_id.is_empty() && cwd.is_empty() && !is_open {
        return None;
    }

    let preview_lines = inspected_wid.and_then(|wid| ctrl.preview_lines(wid));
    let resting_bg = if focused {
        T::TILE_BG
    } else {
        T::PANEL_TILE_BG
    };
    let ctx = InspectorCtx {
        view,
        layout,
        width,
        inner_w: width.saturating_sub(2).max(4),
        content_w: width.saturating_sub(5).max(4),
        inspected_wid,
        is_open,
        preview_lines,
        has_live_preview: preview_lines.is_some_and(|l| !l.is_empty()),
        peek_scroll: if inspected_wid == ctrl.inspected_window_id() {
            ctrl.peek_scroll
        } else {
            0
        },
        panel_bg,
        resting_bg,
        focused,
    };

    let body = match inspected.osc {
        None => build_plain_inspector(ctx),
        Some(e) => build_osc_inspector(e, ctx),
    };
    let suppress_right = has_active_toast(ctrl);
    let hints = if suppress_right {
        Vec::new()
    } else {
        scroll_indicator_spans(
            body.meta.has_above,
            body.meta.has_below,
            focused,
            Some(panel_bg),
        )
    };
    let header_cwd = if suppress_right { "" } else { cwd };
    let (header_left, header_right) = build_inspector_header(InspectorHeaderSpec {
        width,
        hc_id: inspected.hc_id,
        is_open,
        is_hidden: row.entry.hidden,
        cwd: header_cwd,
        is_remote,
        panel_bg,
        focused,
        hints,
    });
    Some(InspectorView {
        header_left,
        header_right,
        card_bg: body.card_bg,
        lines: body.lines,
        meta: body.meta,
    })
}

fn draw_inspector_block(buf: &mut Buffer, layout: PeekLayout, iv: InspectorView, panel_bg: Color) {
    let PeekLayout {
        area,
        use_caps,
        max_lines,
    } = layout;
    if iv.lines.is_empty() {
        return;
    }
    let outer = Some(panel_bg);
    let card_w = area.width.saturating_sub(2) as usize;
    let mut sy = area.y;
    if use_caps {
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width,
            vec![
                T::span_styled(" ", None, outer, false),
                T::card_cap_top_on(card_w, iv.card_bg, outer),
                T::span_styled(" ", None, outer, false),
            ],
            outer,
        );
        sy += 1;
    }
    let total = iv.lines.len().min(max_lines);
    for (idx, mut sl) in iv.lines.into_iter().take(total).enumerate() {
        if let Some(rail) = sl.get_mut(1) {
            rail.content = std::borrow::Cow::Owned(T::rail_char(idx, total).to_string());
        }
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width.saturating_sub(1),
            sl,
            Some(iv.card_bg),
        );
        sy += 1;
    }
    if use_caps && sy < area.bottom() {
        T::render_spans(
            buf,
            area.x,
            sy,
            area.width,
            vec![
                T::span_styled(" ", None, outer, false),
                T::card_cap_bot_on(card_w, iv.card_bg, outer),
                T::span_styled(" ", None, outer, false),
            ],
            outer,
        );
    }
}

pub(super) fn render_inspector(
    buf: &mut Buffer,
    peek_box: Rect,
    target: Option<(&LeftRow, &InspectedPane<'_>)>,
    view: &FrameView<'_>,
    hit_map: &mut HitMap,
) -> (usize, Color) {
    let focused = view.focus.peek;
    let panel_bg = if focused { T::TERM_BG } else { T::TILE_BG };
    let peek_body = T::tonal_panel_body_rect(peek_box);
    let layout = PeekLayout::new(peek_body);
    let mut inspector = target
        .and_then(|(row, inspected)| build_inspector(inspected, view, layout, row, panel_bg, focused));
    let meta = inspector.as_ref().map(|iv| iv.meta).unwrap_or_default();
    hit_map.peek_max_scroll = meta.max_scroll;
    hit_map.peek_page_step = meta.page_step;
    hit_map.peek_bottom_anchored = meta.bottom_anchored;
    let (left_hdr, right_hdr) = match inspector.as_mut() {
        Some(iv) => (
            std::mem::take(&mut iv.header_left),
            std::mem::take(&mut iv.header_right),
        ),
        None => (
            fallback_peek_header(peek_box.width as usize, focused, panel_bg),
            Vec::new(),
        ),
    };
    let (_, panel_bg) = T::draw_tonal_panel(buf, peek_box, focused, left_hdr, right_hdr);
    if let Some(iv) = inspector {
        draw_inspector_block(buf, layout, iv, panel_bg);
    }
    (meta.peek_scroll, panel_bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_inspector_header_keeps_hc_id_visible_and_preserves_scroll_hints() {
        let hints = scroll_indicator_spans(true, true, true, Some(T::TERM_BG));
        let (left, right) = build_inspector_header(InspectorHeaderSpec {
            width: 18,
            hc_id: "t1",
            is_open: true,
            is_hidden: false,
            cwd: "/srv/repo",
            is_remote: true,
            panel_bg: T::TERM_BG,
            focused: true,
            hints,
        });
        assert!(left.iter().all(|s| s.style.bg == Some(T::TERM_BG)));
        assert!(right.iter().all(|s| s.style.bg == Some(T::TERM_BG)));
        let left_w = T::spans_width(&left);
        let right_w = T::spans_width(&right);
        assert!(
            left_w + 1 + right_w <= 16,
            "merged tonal header must fit within inset inner width: left={left_w} right={right_w}"
        );
        let left_txt: String = left.into_iter().map(|s| s.content.into_owned()).collect();
        let right_txt: String = right.into_iter().map(|s| s.content.into_owned()).collect();
        assert!(
            left_txt.contains("t1"),
            "narrow header lost hc_id: {left_txt:?}"
        );
        assert!(
            right_txt.contains("↑↓"),
            "narrow header lost scroll hints: {right_txt:?}"
        );

        let (fb_left, fb_right) = build_inspector_header(InspectorHeaderSpec {
            width: 24,
            hc_id: "",
            is_open: false,
            is_hidden: false,
            cwd: "",
            is_remote: false,
            panel_bg: T::TILE_BG,
            focused: false,
            hints: Vec::new(),
        });
        let fb_txt: String = fb_left.into_iter().map(|s| s.content.into_owned()).collect();
        assert!(
            fb_txt.contains(T::ICON_TERM.trim()) && fb_txt.contains("peek"),
            "empty hc_id should fall back to peek label: {fb_txt:?}"
        );
        assert!(fb_right.is_empty());
    }
}
