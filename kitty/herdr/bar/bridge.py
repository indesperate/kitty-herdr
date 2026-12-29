from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any, NamedTuple, Protocol

from ..common import (
    RECOVERABLE_ERRORS,
    cancel_kitty_timer,
    encode_bar_state_dcs,
    schedule_kitty_timer,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from kitty.program_status import Record
    from kitty.tabs import Tab
    from kitty.window import Window

    from ..hub import HubWindowManager
    from ..sessions import SessionManager
    from ..windows import WindowRegistry

_BAR_THROTTLE_SECONDS = 0.02
_BAR_STATUS_STATES = frozenset({"blocked", "error", "done", "working"})


class _ToggleHubFn(Protocol):
    def __call__(
        self,
        *,
        view: str | None = None,
        source_window_id: int | None = None,
    ) -> None: ...


_PaneMeta = tuple[str, str, str]
_Rank = tuple[int, int]


class _Pane(NamedTuple):
    window: Window
    record: Record | None
    rank: _Rank

    @classmethod
    def capture(cls, window: Window) -> _Pane:
        status = window.program_status
        record = status.most_urgent()
        return cls(window, record, status.rank(record) if record else (-1, -1))


def _tab_status(
    panes: list[_Pane], last_progress_id: int
) -> tuple[str, int, int | None]:
    best = max(panes, key=lambda p: p.rank, default=None)
    if best and (record := best.record) and record.state.value in _BAR_STATUS_STATES:
        count = sum(1 for p in panes if p.record and p.record.state == record.state)
        return record.state.value, count, record.progress

    # OSC 9;4 is a fallback only when no pane has an active OSC 7501 record.
    fallback: tuple[str, int, int | None] = ("", 0, None)
    for pane in panes:
        progress = pane.window.progress
        status: tuple[str, int, int | None]
        match progress.state.name:
            case "error":
                status = ("error", 1, None)
            case "indeterminate":
                status = ("working", 1, None)
            case "paused":
                status = ("blocked", 1, progress.percent)
            case "set":
                status = ("working", 1, progress.percent)
            case _:
                continue
        if pane.window.id == last_progress_id:
            return status
        if not fallback[0]:
            fallback = status
    return fallback


class _WinMeta(NamedTuple):
    window: Window
    rank: _Rank
    pane_app: str
    pane_title: str
    hc_app: str
    hc_title: str
    cwd: str


def _capture_win_meta(
    pane: _Pane,
    windows: WindowRegistry,
    hc_pane_meta: dict[str, _PaneMeta],
) -> _WinMeta:
    win, record, rank = pane
    hc_id = None
    local_cwd = ""
    with suppress(*RECOVERABLE_ERRORS):
        hc_id = windows.hc_id(win)
        local_cwd = windows.cached_cwd(win).strip()
    hc_app, hc_title, hc_cwd = hc_pane_meta.get(hc_id or "", ("", "", ""))
    pane_cwd = (
        (hc_cwd or local_cwd) if hc_id and "/" in hc_id else (local_cwd or hc_cwd)
    )
    # A child record can inherit its program from an ancestor.
    pane_app = win.program_status.app_for(record) if record else ""
    pane_title = record.title.strip() if record else ""
    if pane_title.casefold() == pane_app.casefold():
        pane_title = ""
    return _WinMeta(win, rank, pane_app, pane_title, hc_app, hc_title, pane_cwd)


def _reduce_pane_meta(
    metas: list[_WinMeta],
    active: Window | None,
) -> _PaneMeta:
    app = osc_title = cwd = ""
    best_app: tuple[_Rank, str] | None = None
    best_title: tuple[_Rank, str] | None = None
    fallback_app = fallback_title = ""

    for win, rank, pane_app, pane_title, hc_app, hc_title, pane_cwd in metas:
        if win is active:
            app = pane_app or hc_app
            osc_title = pane_title or hc_title
            cwd = pane_cwd or cwd
            if app and osc_title and cwd:
                return app, osc_title, cwd
            continue

        if pane_app and (best_app is None or rank > best_app[0]):
            best_app = rank, pane_app
        if pane_title and (best_title is None or rank > best_title[0]):
            best_title = rank, pane_title
        fallback_app = fallback_app or hc_app
        fallback_title = fallback_title or hc_title
        cwd = cwd or pane_cwd

    return (
        app or (best_app[1] if best_app else fallback_app),
        osc_title or (best_title[1] if best_title else fallback_title),
        cwd,
    )


def _pane_icon_hint(
    group: Any,
    group_metas: list[_WinMeta],
    active: Window | None,
) -> dict[str, str]:
    group_active = (
        active
        if active is not None and any(m.window is active for m in group_metas)
        else getattr(group, "active_window", None)
    )
    app, _, _ = _reduce_pane_meta(group_metas, group_active)
    title = group_active.title.strip() if group_active is not None else ""
    if not title:
        title = next(
            (m.window.title.strip() for m in group_metas if m.window.title.strip()), ""
        )
    hint: dict[str, str] = {}
    if app:
        hint["app"] = app
    if title:
        hint["title"] = title
    return hint


def _strip_pair_bias(node: Any) -> Any:
    if not isinstance(node, dict):
        return node
    return {
        "h": node.get("horizontal", True),
        "one": _strip_pair_bias(node.get("one")),
        "two": _strip_pair_bias(node.get("two")),
    }


_MAX_PANE_ICON_HINTS = 3


class BarBridge:
    """Coordinates Boss-side state pushes and OSC actions for top os-window-dock bars."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        sessions: SessionManager,
        *,
        toggle_hub: _ToggleHubFn,
        is_shutting_down: Callable[[], bool],
        on_layout_dirty: Callable[[Any], None] | None = None,
        on_bars_changed: Callable[[], None] | None = None,
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._sessions = sessions
        self._toggle_hub = toggle_hub
        self._is_shutting_down = is_shutting_down
        self._on_layout_dirty = on_layout_dirty
        self._on_bars_changed = on_bars_changed
        self._ready_wids: set[int] = set()
        self._last_sent: dict[int, bytes] = {}
        self._global_counts: tuple[int, int, int, int] = (0, 0, 0, 0)
        self._hc_pane_meta: dict[str, _PaneMeta] = {}
        self._cooldown_timer: int | None = None
        self._trailing_os_wids: set[int] = set()
        self._trailing_all = False

    def has_live_bars(self) -> bool:
        return bool(self._ready_wids)

    def discard_ready_wid(self, wid: int) -> None:
        had_bars = bool(self._ready_wids)
        self._ready_wids.discard(wid)
        self._last_sent.pop(wid, None)
        if had_bars and not self._ready_wids and self._on_bars_changed is not None:
            self._on_bars_changed()

    def on_daemon_bar_meta(
        self,
        counts: tuple[int, int, int, int],
        pane_meta: dict[str, _PaneMeta] | None = None,
    ) -> None:
        changed = counts != self._global_counts
        self._global_counts = counts
        if pane_meta is not None and pane_meta != self._hc_pane_meta:
            self._hc_pane_meta = pane_meta
            changed = True
        if changed and self._ready_wids and not self._is_shutting_down():
            self.schedule_push()

    def _write_to_bar(self, wid: int, data: bytes) -> bool:
        ok = bool(self._windows.boss.child_monitor.needs_write(wid, data))
        if not ok:
            self.discard_ready_wid(wid)
        return ok

    def _tab_payload(self, tab: Tab, is_active: bool) -> dict[str, Any]:
        # Kitty split leaves are group IDs, not window IDs. A group may contain
        # overlays, and OS-window docks/floats are not part of the split layout.
        groups = list(tab.windows.iter_all_layoutable_groups())
        group_panes = [[_Pane.capture(win) for win in group] for group in groups]
        panes = [p for gp in group_panes for p in gp]
        group_metas = [
            [_capture_win_meta(p, self._windows, self._hc_pane_meta) for p in gp]
            for gp in group_panes
        ]
        all_metas = [m for gm in group_metas for m in gm]
        active = tab.windows.active_main_window
        active_group = getattr(tab.windows, "active_main_group", None)
        active_group_id = active_group.id if active_group is not None else None
        if active_group_id is None and active is not None:
            active_group_id = next((g.id for g in groups if active in g), None)
        pinned = tab.name.strip()
        title = pinned or (active.title.strip() if active else "")
        if not title:
            title = next(
                (p.window.title.strip() for p in panes if p.window.title.strip()), ""
            )
        status, count, progress = _tab_status(
            panes, tab.last_focused_window_with_progress_id
        )
        app, osc_title, cwd = _reduce_pane_meta(all_metas, active)
        layout = tab.current_layout
        entry: dict[str, Any] = {
            "tab_id": tab.id,
            "title": title,
            "app": app,
            "active": is_active,
            "status": status,
            "needs_attention": any(g.needs_attention for g in groups),
            "layout": layout.name,
            "group_ids": [g.id for g in groups],
        }
        if pinned:
            entry["pinned_title"] = True
        if osc_title:
            entry["osc_title"] = osc_title
        if cwd:
            entry["cwd"] = cwd
        if count > 1:
            entry["status_count"] = count
        if progress is not None:
            entry["progress"] = progress
        if len(groups) > 1:
            active_idx = next(
                (i for i, g in enumerate(groups) if g.id == active_group_id), 0
            )
            order = [
                active_idx,
                *(i for i in range(len(groups)) if i != active_idx),
            ][:_MAX_PANE_ICON_HINTS]
            entry["panes"] = [
                _pane_icon_hint(groups[i], group_metas[i], active) for i in order
            ]
        if 1 < len(groups) <= 4:
            if active_group_id is not None:
                entry["active_group_id"] = active_group_id
            if layout.name == "splits":
                entry["splits"] = _strip_pair_bias(layout.layout_state()["pairs"])
        return entry

    def build_payload_for_tm(self, tm: Any) -> dict[str, Any]:
        key = self._windows.tm_session_key(tm)
        active_tab = tm.active_tab
        tabs = [self._tab_payload(tab, tab is active_tab) for tab in tm.tabs]
        errors, blocked, working, done = self._global_counts
        hub_win = self._hub.find_float_in_tm(tm)
        hub_open = hub_win is not None and self._hub.is_float_visible(hub_win)
        hub_view = ""
        if hub_open:
            raw_view = self._hub.view_for_os_window(int(tm.os_window_id))
            if isinstance(raw_view, str):
                hub_view = raw_view
        return {
            "session": key.display if key is not None else "",
            "tabs": tabs,
            "errors": errors,
            "blocked": blocked,
            "working": working,
            "done": done,
            "hub_open": hub_open,
            "hub_view": hub_view,
        }

    def push_for_tm(self, tm: Any) -> None:
        if self._is_shutting_down() or tm is None:
            return
        bar_win = self._hub.find_bar_in_tm(tm)
        if bar_win is None:
            return
        bar_wid = int(bar_win.id)
        if bar_wid not in self._ready_wids:
            return
        frame = encode_bar_state_dcs(self.build_payload_for_tm(tm))
        if self._last_sent.get(bar_wid) == frame:
            return
        if self._write_to_bar(bar_wid, frame):
            self._last_sent[bar_wid] = frame

    def _push_all(self) -> None:
        if self._is_shutting_down():
            return
        for tm in list(self._windows.boss.all_tab_managers):
            self.push_for_tm(tm)

    def _arm_cooldown(self) -> None:
        if self._cooldown_timer is not None or self._is_shutting_down():
            return
        self._cooldown_timer = schedule_kitty_timer(
            _BAR_THROTTLE_SECONDS, self._on_cooldown
        )

    def _on_cooldown(self, _timer_id: int | None = None) -> None:
        self._cooldown_timer = None
        push_all = self._trailing_all
        os_wids = list(self._trailing_os_wids)
        self._trailing_all = False
        self._trailing_os_wids.clear()
        if self._is_shutting_down() or (not push_all and not os_wids):
            return
        if push_all:
            self._push_all()
        else:
            for os_wid in os_wids:
                if (target := self._windows.boss.os_window_map.get(os_wid)) is not None:
                    self.push_for_tm(target)
        self._arm_cooldown()

    def schedule_push(self, tm: Any = None) -> None:
        if self._is_shutting_down():
            return
        if self._cooldown_timer is not None:
            if tm is None:
                self._trailing_all = True
            else:
                self._trailing_os_wids.add(int(tm.os_window_id))
            return
        if tm is None:
            self._push_all()
        else:
            self.push_for_tm(tm)
        self._arm_cooldown()

    def _on_ready(self, bar_win: Any) -> None:
        bar_wid = int(bar_win.id)
        had_bars = bool(self._ready_wids)
        self._ready_wids.add(bar_wid)
        self._last_sent.pop(bar_wid, None)
        if not had_bars and self._on_bars_changed is not None:
            self._on_bars_changed()
        if (tm := self._windows.window_tm(bar_win)) is not None:
            self._hub.disable_bar_border(bar_win, tm)
            self.push_for_tm(tm)

    def _move_tab(self, tm: Any, tab_id: int, to_index: int) -> None:
        target = tm.tab_for_id(tab_id)
        if target is None:
            self.push_for_tm(tm)
            return
        start = tm.tabs.index(target)
        end = max(0, min(len(tm.tabs) - 1, to_index))
        if start != end:
            active = tm.active_tab
            step = 1 if start < end else -1
            for i in range(start, end, step):
                tm.swap_tabs(i, i + step)
            # Like Kitty's native tab drop, restore the index without treating
            # the tab now at the old index as a previously focused tab.
            if active is not None:
                tm._set_active_tab(tm.tabs.index(active), store_in_history=False)
            tm.mark_tab_bar_dirty()
            if self._on_layout_dirty is not None:
                self._on_layout_dirty(tm)
        self.push_for_tm(tm)

    def handle_osc(self, bar_win: Any, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        if action == "bar_ready":
            self._on_ready(bar_win)
            return
        tm = self._windows.window_tm(bar_win)
        if tm is None:
            return
        boss = self._windows.boss
        os_wid = int(tm.os_window_id)

        if action == "toggle_hub":
            raw_view = payload.get("view")
            self._toggle_hub(
                view=str(raw_view) if raw_view else None,
                source_window_id=int(bar_win.id),
            )
            return

        if action == "focus_tab":
            target = tm.tab_for_id(int(payload.get("tab_id") or 0))
            if target is not None:
                self._hub.hide_all_floats()
                tm.set_active_tab(target)
                boss.focus_os_window(os_wid)
                self.schedule_push(tm)
            return

        if action == "move_tab":
            self._move_tab(
                tm, int(payload.get("tab_id") or 0), int(payload.get("to_index") or 0)
            )
            return

        if action == "new_tab":
            self._hub.hide_all_floats()
            key = self._windows.tm_session_key(tm)
            if key is not None:

                def _on_spawned(new_win: Any) -> None:
                    if self._is_shutting_down():
                        return
                    if new_win is not None:
                        boss.focus_os_window(os_wid)
                    if (cur_tm := boss.os_window_map.get(os_wid)) is not None:
                        self.schedule_push(cur_tm)

                try:
                    self._sessions.spawn_in_session_async(
                        key,
                        location="tab",
                        on_done=_on_spawned,
                        on_error=lambda exc: boss.show_error(
                            "herdr-core (new_tab)", str(exc)
                        ),
                    )
                except RECOVERABLE_ERRORS as exc:
                    boss.show_error("herdr-core (new_tab)", str(exc))
            else:
                boss.focus_os_window(os_wid)
                with suppress(AttributeError, RuntimeError):
                    boss.new_tab()
                self.schedule_push(tm)
            return

        if action == "close_tab":
            target = tm.tab_for_id(int(payload.get("tab_id") or 0))
            if target is not None:
                self._hub.hide_all_floats()
                hc_ids = [
                    hc_id
                    for w in list(target)
                    if not self._hub.is_float_window(w)
                    and (hc_id := self._windows.hc_id(w))
                ]
                if hc_ids:

                    def _on_removed(_migrated: Any) -> None:
                        if self._is_shutting_down():
                            return
                        if (cur_tm := boss.os_window_map.get(os_wid)) is not None:
                            self.schedule_push(cur_tm)

                    try:
                        self._sessions.remove_terminals_async(
                            hc_ids,
                            on_done=_on_removed,
                            on_error=lambda exc: boss.show_error(
                                "herdr-core (close_tab)", str(exc)
                            ),
                        )
                    except RECOVERABLE_ERRORS as exc:
                        boss.show_error("herdr-core (close_tab)", str(exc))
                else:
                    boss.close_tab(target)
                    self.schedule_push(tm)
            return

    def shutdown(self) -> None:
        cancel_kitty_timer(self._cooldown_timer)
        self._cooldown_timer = None
        self._trailing_os_wids.clear()
        self._trailing_all = False
        self._ready_wids.clear()
        self._last_sent.clear()
