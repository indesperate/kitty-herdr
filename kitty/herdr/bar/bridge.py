from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any, Protocol

from ..common import (
    RECOVERABLE_ERRORS,
    cancel_kitty_timer,
    encode_bar_state_dcs,
    schedule_kitty_timer,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from ..hub import HubWindowManager
    from ..sessions import SessionManager
    from ..windows import WindowRegistry

_BAR_THROTTLE_SECONDS = 0.02
_BAR_STATUS_STATES = frozenset({"blocked", "error", "done", "working"})


class _ToggleHubFn(Protocol):
    def __call__(
        self,
        *,
        toggle: bool = False,
        view: str | None = None,
        source_window_id: int | None = None,
    ) -> None: ...


def _clamp_percent(raw: Any) -> int | None:
    try:
        val = int(raw)
    except (TypeError, ValueError):
        return None
    return max(0, min(100, val))


def _progress_status(win: Any) -> tuple[str, str, int | None] | None:
    prog = getattr(win, "progress", None)
    state = getattr(prog, "state", None) if prog is not None else None
    pname = str(getattr(state, "name", "") or "")
    if pname == "error":
        return "error", "", None
    if pname == "indeterminate":
        return "working", "", None
    if pname == "paused":
        return "blocked", "", _clamp_percent(getattr(prog, "percent", None))
    if pname == "set":
        return "working", "", _clamp_percent(getattr(prog, "percent", None))
    return None


def _tab_status_info(
    tab: Any, boss: Any, is_float: Callable[[Any], bool]
) -> tuple[str, str, int | None, str]:
    items: list[tuple[Any, Any]] = []
    for win in tab:
        if is_float(win):
            continue
        ps = getattr(win, "program_status", None)
        if ps is None:
            continue
        rec = ps.most_urgent()
        if rec is not None:
            items.append((rec, ps.rank(rec)))
    if items:
        best = max(items, key=lambda item: item[1])[0]
        raw_state = getattr(best, "state", "")
        state = str(getattr(raw_state, "value", raw_state) or "")
        rec_app = str(getattr(best, "app", "") or "").strip()
        if state in _BAR_STATUS_STATES:
            count = sum(1 for rec, _ in items if rec.state == best.state)
            extra = str(count) if count > 1 else ""
            pct = (
                _clamp_percent(best.progress)
                if state in ("working", "blocked") and best.progress is not None
                else None
            )
            return state, extra, pct, rec_app

    last_wid = getattr(tab, "last_focused_window_with_progress_id", 0)
    if last_wid:
        pwin = boss.window_id_map.get(last_wid)
        if (
            pwin is not None
            and not is_float(pwin)
            and (st := _progress_status(pwin)) is not None
        ):
            return st[0], st[1], st[2], ""
    for win in tab:
        if is_float(win):
            continue
        if (st := _progress_status(win)) is not None:
            return st[0], st[1], st[2], ""
    return "", "", None, ""


def _tab_primary_window(tab: Any, is_float: Callable[[Any], bool]) -> Any:
    windows = getattr(tab, "windows", None)
    active_win = (
        getattr(windows, "active_main_window", None) if windows is not None else None
    ) or getattr(tab, "active_window", None)
    if active_win is not None and not is_float(active_win):
        return active_win
    for win in tab:
        if not is_float(win):
            return win
    return None


def _tab_display_meta(
    tab: Any, is_float: Callable[[Any], bool], windows: WindowRegistry, rec_app: str
) -> tuple[str, str, str]:
    win = _tab_primary_window(tab, is_float)
    default_app = (
        str(getattr(win, "default_title", "") or "").strip() if win is not None else ""
    )
    app = rec_app or default_app
    if name := str(getattr(tab, "name", "") or "").strip():
        return name, app, ""
    title = ""
    if win is not None:
        title = str(getattr(win, "title", "") or "").strip()
    if not title:
        for candidate in tab:
            if is_float(candidate):
                continue
            if cand_title := str(getattr(candidate, "title", "") or "").strip():
                title = cand_title
                break
    cwd = windows.cached_cwd(win) if win is not None else ""
    return title, app, cwd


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
        self._status_notices: dict[int, str] = {}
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

    def set_status_notice(self, os_wid: int, text: str) -> None:
        clean = str(text or "")
        prev = self._status_notices.get(os_wid, "")
        if clean == prev:
            return
        if clean:
            self._status_notices[os_wid] = clean
        else:
            self._status_notices.pop(os_wid, None)
        if (
            not self._is_shutting_down()
            and (tm := self._windows.boss.os_window_map.get(os_wid)) is not None
        ):
            self.push_for_tm(tm)

    def on_snapshot_counts(self, counts: tuple[int, int, int, int]) -> None:
        changed = counts != self._global_counts
        self._global_counts = counts
        if changed and self._ready_wids and not self._is_shutting_down():
            self.push_all()

    def _write_to_bar(self, wid: int, data: bytes) -> bool:
        ok = bool(self._windows.boss.child_monitor.needs_write(wid, data))
        if not ok:
            self.discard_ready_wid(wid)
        return ok

    def build_payload_for_tm(self, tm: Any) -> dict[str, Any]:
        is_float = self._hub.is_float_window
        key = self._windows.tm_session_key(tm)
        active_tab = getattr(tm, "active_tab", None)
        tabs: list[dict[str, Any]] = []
        for tab in tm.tabs:
            status, status_text, progress, rec_app = _tab_status_info(
                tab, self._windows.boss, is_float
            )
            title, app, cwd = _tab_display_meta(tab, is_float, self._windows, rec_app)
            layout = getattr(tab, "current_layout", None)
            layout_name = str(
                getattr(tab, "_current_layout_name", "")
                or getattr(layout, "name", "")
                or ""
            )
            entry: dict[str, Any] = {
                "tab_id": int(tab.id),
                "title": title,
                "active": tab is active_tab,
                "status": status,
                "status_text": status_text,
                "zoomed": layout_name == "stack",
                "needs_attention": bool(getattr(tab, "needs_attention", False)),
            }
            if app:
                entry["app"] = app
            if cwd:
                entry["cwd"] = cwd
            if progress is not None:
                entry["progress"] = progress
            tabs.append(entry)
        errors, blocked, working, done = self._global_counts
        hub_win = self._hub.find_float_in_tm(tm)
        hub_open = hub_win is not None and self._hub.is_float_visible(hub_win)
        os_wid = int(tm.os_window_id)
        return {
            "session": key.display if key is not None else "",
            "tabs": tabs,
            "errors": errors,
            "blocked": blocked,
            "working": working,
            "done": done,
            "hub_open": hub_open,
            "status_notice": self._status_notices.get(os_wid, ""),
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

    def push_all(self) -> None:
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
            self.push_all()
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
            self.push_all()
        else:
            self.push_for_tm(tm)
        self._arm_cooldown()

    def on_ready(self, bar_win: Any) -> None:
        bar_wid = int(bar_win.id)
        had_bars = bool(self._ready_wids)
        self._hub.note_bar_ready(int(bar_win.os_window_id))
        self._ready_wids.add(bar_wid)
        self._last_sent.pop(bar_wid, None)
        if not had_bars and self._on_bars_changed is not None:
            self._on_bars_changed()
        if (tm := self._windows.window_tm(bar_win)) is not None:
            self.push_for_tm(tm)

    def _dismiss_overlays(self) -> None:
        self._hub.hide_all_floats()

    def handle_osc(self, bar_win: Any, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        if action == "bar_ready":
            self.on_ready(bar_win)
            return
        tm = self._windows.window_tm(bar_win)
        if tm is None:
            return
        boss = self._windows.boss
        os_wid = int(tm.os_window_id)

        if action == "toggle_hub":
            raw_view = payload.get("view")
            self._toggle_hub(
                toggle=True,
                view=str(raw_view) if raw_view else None,
                source_window_id=int(bar_win.id),
            )
            return

        if action == "focus_tab":
            tab_id = int(payload.get("tab_id") or 0)
            target = next((t for t in tm.tabs if int(t.id) == tab_id), None)
            if target is not None:
                self._dismiss_overlays()
                tm.set_active_tab(target)
                boss.focus_os_window(os_wid)
                self.schedule_push(tm)
            return

        if action == "move_tab":
            tab_id = int(payload.get("tab_id") or 0)
            tabs = list(tm.tabs)
            if len(tabs) > 1:
                cur_idx = next(
                    (i for i, t in enumerate(tabs) if int(t.id) == tab_id), None
                )
                if cur_idx is not None:
                    raw_to = int(payload.get("to_index") or 0)
                    target_idx = max(0, min(len(tabs) - 1, raw_to))
                    if target_idx != cur_idx:
                        active_tab = getattr(tm, "active_tab", None)
                        step = 1 if cur_idx < target_idx else -1
                        for i in range(cur_idx, target_idx, step):
                            tm.swap_tabs(i, i + step)
                        if active_tab is not None:
                            with suppress(ValueError):
                                new_active_idx = list(tm.tabs).index(active_tab)
                                if hasattr(tm, "_set_active_tab"):
                                    tm._set_active_tab(new_active_idx)
                                else:
                                    tm.set_active_tab(active_tab)
                        with suppress(AttributeError, RuntimeError):
                            tm.mark_tab_bar_dirty()
                        if self._on_layout_dirty is not None:
                            self._on_layout_dirty(tm)
                    self.push_for_tm(tm)
            return

        if action == "cycle_tab":
            tabs = list(tm.tabs)
            if len(tabs) > 1:
                delta = int(payload.get("delta") or 1)
                cur_idx = next((i for i, t in enumerate(tabs) if t is tm.active_tab), 0)
                self._dismiss_overlays()
                tm.set_active_tab(tabs[(cur_idx + delta) % len(tabs)])
                boss.focus_os_window(os_wid)
                self.schedule_push(tm)
            return

        if action == "new_tab":
            self._dismiss_overlays()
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
            tab_id = int(payload.get("tab_id") or 0)
            target = next((t for t in tm.tabs if int(t.id) == tab_id), None)
            if target is not None:
                self._dismiss_overlays()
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
        self._status_notices.clear()
        self._ready_wids.clear()
        self._last_sent.clear()
