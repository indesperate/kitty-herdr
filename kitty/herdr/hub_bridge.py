from __future__ import annotations

import re
import time
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    RECOVERABLE_ERRORS,
    SessionSnapshot,
    cancel_kitty_timer,
    encode_hub_hidden_dcs,
    encode_hub_preview_dcs,
    encode_hub_reply_dcs,
    encode_hub_snapshot_dcs,
    log_kitty_error,
    normalize_hub_view,
    parse_session_spec,
    schedule_kitty_timer,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from .hub import HubWindowManager
    from .rpc import HerdrClient
    from .sessions import SessionManager
    from .windows import WindowRegistry

_PREVIEW_MAX_LINES = 200
_PREVIEW_LINE_MAX_CHARS = 2048
_PREVIEW_REFRESH_SECS = 0.25
_KITTY_SYNC_THROTTLE_SECONDS = 0.05
_ANSI_STRIP_RE = re.compile(
    r"\x1b(?:\[[0-9:;?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[PX^_][^\x1b]*\x1b\\|.)"
)


def _is_blank_ansi_line(line: str) -> bool:
    if not line:
        return True
    if "\x1b" not in line:
        return not line.strip()
    return not _ANSI_STRIP_RE.sub("", line).strip()


def _capture_history_tail(win: Any, max_hist: int) -> list[str]:
    if max_hist <= 0:
        return []
    try:
        screen = win.screen
        if screen.is_using_alternate_linebuf():
            return []
        history = screen.historybuf
        # Kitty indexes backwards from the newest scrolled-off line.
        take = min(history.count, max_hist)
        return [
            history.line(idx).as_ansi().rstrip("\r\n") for idx in reversed(range(take))
        ]
    except (AttributeError, IndexError, RuntimeError, TypeError, ValueError):
        return []


def _probe_history_sig(win: Any) -> tuple[tuple[bool, int, int, str], bool]:
    """Return `((using_alt, count, xnum, newest_line), ring_full)` touching at most `line(0)`."""
    try:
        screen = getattr(win, "screen", None)
        if screen is None or screen.is_using_alternate_linebuf():
            return (True, 0, 0, ""), False
        history = screen.historybuf
        count = int(history.count)
        if count <= 0:
            return (False, 0, 0, ""), False
        xnum = int(getattr(history, "xnum", 0) or 0)
        ynum = getattr(history, "ynum", None)
        ring_full = isinstance(ynum, int) and not isinstance(ynum, bool) and ynum > 0 and count >= ynum
        top0 = history.line(0).as_ansi().rstrip("\r\n")
        return (False, count, xnum, top0), ring_full
    except (AttributeError, IndexError, RuntimeError, TypeError, ValueError):
        return (True, 0, 0, ""), False


def _trim_screen_lines(raw: str) -> list[str]:
    screen_lines = [line.rstrip("\r") for line in raw.splitlines()] if raw else []
    while screen_lines and _is_blank_ansi_line(screen_lines[-1]):
        screen_lines.pop()
    return screen_lines


def capture_window_preview(
    win: Any, *, max_lines: int = _PREVIEW_MAX_LINES
) -> list[str]:
    if win is None or max_lines <= 0:
        return []
    try:
        raw = str(win.as_text(as_ansi=True, add_history=False) or "")
    except (AttributeError, RuntimeError, TypeError):
        return []
    screen_lines = _trim_screen_lines(raw)
    if len(screen_lines) >= max_lines:
        return [line[:_PREVIEW_LINE_MAX_CHARS] for line in screen_lines[-max_lines:]]
    hist_lines = _capture_history_tail(win, max_lines - len(screen_lines))
    lines = hist_lines + screen_lines
    if not screen_lines:
        while lines and _is_blank_ansi_line(lines[-1]):
            lines.pop()
    return [line[:_PREVIEW_LINE_MAX_CHARS] for line in lines]


_PreviewCacheEntry = tuple[
    int,
    str,
    tuple[bool, int, int, str],
    list[str],
    list[str],
]


class HubBridge:
    """Handles Hub IPC, 1-hop daemon snapshot push, and async Hub actions."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        client: HerdrClient,
        sessions: SessionManager,
        *,
        on_bar_dirty: Callable[[Any], None],
        has_live_bars: Callable[[], bool],
        is_shutting_down: Callable[[], bool],
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._client = client
        self._sessions = sessions
        self._on_bar_dirty = on_bar_dirty
        self._has_live_bars = has_live_bars
        self._is_shutting_down = is_shutting_down
        self._last_hub_push_at = 0.0
        self._showing_hub_depth = 0
        self._ready_hub_wids: set[int] = set()
        self._hub_last_snapshot: str | None = None
        self._inspect_targets: dict[int, int] = {}
        self._last_preview: dict[int, tuple[int, list[str]]] = {}
        self._preview_cache: dict[int, _PreviewCacheEntry] = {}
        self._preview_timer_id: int | None = None
        self._sync_cooldown_timer: int | None = None
        self._trailing_kitty_sync = False
        self._last_synced_kitty_state: (
            tuple[
                list[str],
                dict[str, dict[str, Any]],
                dict[str, SessionSnapshot],
                bool,
                bool,
            ]
            | None
        ) = None

    @property
    def last_push_at(self) -> float:
        return self._last_hub_push_at

    @property
    def is_showing_hub(self) -> bool:
        return self._showing_hub_depth > 0

    def has_cached_snapshot(self) -> bool:
        return self._hub_last_snapshot is not None

    def discard_ready_wid(self, wid: int) -> None:
        self._ready_hub_wids.discard(wid)
        self._clear_hub_inspect_target(wid)

    def _write_to_hub_window(self, wid: int, data: bytes) -> bool:
        ok = bool(self._windows.boss.child_monitor.needs_write(wid, data))
        if not ok:
            self._ready_hub_wids.discard(wid)
            self._clear_hub_inspect_target(wid)
        return ok

    def _stop_preview_timer(self) -> None:
        timer_id = self._preview_timer_id
        self._preview_timer_id = None
        cancel_kitty_timer(timer_id)

    def _ensure_preview_timer(self) -> None:
        if (
            self._preview_timer_id is None
            and self._inspect_targets
            and not self._is_shutting_down()
        ):
            self._preview_timer_id = schedule_kitty_timer(
                _PREVIEW_REFRESH_SECS, self._on_preview_timer, repeats=True
            )

    def _clear_hub_inspect_target(self, hub_wid: int) -> None:
        self._inspect_targets.pop(hub_wid, None)
        self._last_preview.pop(hub_wid, None)
        self._preview_cache.pop(hub_wid, None)
        if not self._inspect_targets:
            self._stop_preview_timer()

    def _capture_cached_preview(
        self, hub_wid: int, target_wid: int, win: Any, *, force: bool
    ) -> list[str] | None:
        if win is None or self._hub.is_float_window(win):
            self._preview_cache.pop(hub_wid, None)
            return []
        try:
            raw = str(win.as_text(as_ansi=True, add_history=False) or "")
        except (AttributeError, RuntimeError, TypeError):
            self._preview_cache.pop(hub_wid, None)
            return []
        hist_sig, ring_full = _probe_history_sig(win)
        prev = self._preview_cache.get(hub_wid)
        if (
            not force
            and prev is not None
            and prev[0] == target_wid
            and prev[1] == raw
            and prev[2] == hist_sig
        ):
            return None

        screen_lines = _trim_screen_lines(raw)
        if len(screen_lines) >= _PREVIEW_MAX_LINES:
            lines = [
                line[:_PREVIEW_LINE_MAX_CHARS]
                for line in screen_lines[-_PREVIEW_MAX_LINES:]
            ]
            hist_tail = prev[3] if (prev is not None and prev[0] == target_wid and prev[2] == hist_sig) else []
            self._preview_cache[hub_wid] = (target_wid, raw, hist_sig, hist_tail, lines)
            return lines

        need = _PREVIEW_MAX_LINES - len(screen_lines)
        if (
            prev is not None
            and prev[0] == target_wid
            and not ring_full
            and prev[2] == hist_sig
            and len(prev[3]) >= min(hist_sig[1], need)
        ):
            take = min(hist_sig[1], need)
            hist_full = prev[3]
            hist_lines = hist_full[-take:] if take > 0 else []
        else:
            hist_full = _capture_history_tail(win, _PREVIEW_MAX_LINES)
            hist_lines = hist_full[-need:] if need > 0 else []

        lines = hist_lines + screen_lines
        if not screen_lines:
            while lines and _is_blank_ansi_line(lines[-1]):
                lines.pop()
        clipped = [line[:_PREVIEW_LINE_MAX_CHARS] for line in lines]
        self._preview_cache[hub_wid] = (target_wid, raw, hist_sig, hist_full, clipped)
        return clipped

    def _push_preview(self, hub_wid: int, target_wid: int, *, force: bool) -> None:
        if self._is_shutting_down() or hub_wid not in self._ready_hub_wids:
            self._clear_hub_inspect_target(hub_wid)
            return
        win = self._windows.boss.window_id_map.get(target_wid)
        lines = self._capture_cached_preview(hub_wid, target_wid, win, force=force)
        if lines is None:
            return
        key = (target_wid, lines)
        if not force and self._last_preview.get(hub_wid) == key:
            return
        if self._write_to_hub_window(
            hub_wid, encode_hub_preview_dcs(target_wid, lines)
        ):
            self._last_preview[hub_wid] = key

    def _set_hub_inspect_target(self, hub_wid: int, target_wid: int | None) -> None:
        if target_wid is None:
            self._clear_hub_inspect_target(hub_wid)
            return
        self._inspect_targets[hub_wid] = target_wid
        self._push_preview(hub_wid, target_wid, force=True)
        self._ensure_preview_timer()

    def _on_preview_timer(self, _timer_id: int | None) -> None:
        if self._is_shutting_down() or not self._inspect_targets:
            self._stop_preview_timer()
            return
        for hub_wid, target_wid in list(self._inspect_targets.items()):
            hub_win = self._windows.boss.window_id_map.get(hub_wid)
            if hub_win is None or not self._hub.is_float_visible(hub_win):
                self._clear_hub_inspect_target(hub_wid)
                continue
            tm = self._windows.window_tm(hub_win)
            if tm is not None and self._hub.is_peek_window(tm.active_window):
                continue
            self._push_preview(hub_wid, target_wid, force=False)
        if not self._inspect_targets:
            self._stop_preview_timer()

    def _hub_session_for_wid(self, hub_wid: int | None) -> str:
        if hub_wid is None:
            return ""
        win = self._windows.boss.window_id_map.get(hub_wid)
        tm = self._windows.window_tm(win) if win is not None else None
        key = self._windows.tm_session_key(tm) if tm is not None else None
        return key.display if key is not None else ""

    def _send_shown(self, hub_wid: int, cached: str | None, view: str) -> None:
        # Replay the cached snapshot instantly; daemon pushes a fresh 1-hop update.
        cur_sess = self._hub_session_for_wid(hub_wid)
        if cached is not None and self._write_to_hub_window(
            hub_wid,
            encode_hub_snapshot_dcs(
                cached, shown=True, view=view, current_session=cur_sess
            ),
        ):
            self.push_hub_snapshot()
        else:
            self.push_hub_snapshot(shown=True, view=view, target_wid=hub_wid)

    def notify_hub_shown(self, hub_win: Any, *, needs_shown: bool, view: str) -> None:
        hub_wid = int(hub_win.id)
        is_ready = hub_wid in self._ready_hub_wids
        cached = self._hub_last_snapshot
        if not is_ready or not needs_shown:
            # Still booting (on_hub_ready sends shown=True) or already visible on this view.
            self.push_hub_snapshot()
            return
        self._send_shown(hub_wid, cached, view)

    def notify_hub_hidden(self, hub_win: Any) -> None:
        if self._is_shutting_down() or hub_win is None:
            return
        hub_wid = int(hub_win.id)
        self._clear_hub_inspect_target(hub_wid)
        if hub_wid in self._ready_hub_wids:
            self._write_to_hub_window(hub_wid, encode_hub_hidden_dcs())
        self.sync_kitty_state()
        if (tm := self._windows.window_tm(hub_win)) is not None:
            self._on_bar_dirty(tm)

    def focus_last_session_or_hide_hub(
        self, *, hub_window_id: int | None = None
    ) -> None:
        if hub_window_id is not None:
            win = self._windows.boss.window_id_map.get(hub_window_id)
            if win is not None and self._hub.hide_in_os_window(int(win.os_window_id)):
                return
        if self._hub.hide_all_floats():
            return
        if (os_wid := self._windows.find_last_session_os_window_id()) is not None:
            self._hub.focus_session_and_hide_hub(os_wid)

    def toggle_hub(
        self,
        *,
        toggle: bool = False,
        view: str | None = None,
        source_window_id: int | None = None,
    ) -> None:
        _src_win, src_tm = self._windows.resolve_source(source_window_id)
        target_tm = (
            src_tm
            if src_tm is not None and self._windows.tm_session_key(src_tm) is not None
            else (
                self._windows.find_last_session_tm()
                or src_tm
                or self._windows.boss.active_tab_manager
            )
        )
        if target_tm is None:
            return
        os_wid = int(target_tm.os_window_id)
        target_view = (
            normalize_hub_view(view)
            if view is not None
            else self._hub.view_for_os_window(os_wid)
        )
        if (
            toggle
            and self._hub.is_hub_focused_in_tm(target_tm)
            and (view is None or self._hub.view_for_os_window(os_wid) == target_view)
        ):
            self._hub.hide_in_os_window(os_wid)
            return
        if self._windows.tm_session_key(target_tm) is not None:
            self._windows.note_last_session_os_window(os_wid)
        self._showing_hub_depth += 1
        try:
            win, needs_shown = self._hub.show_in_tm(target_tm, view=target_view)
        finally:
            self._showing_hub_depth -= 1
        if win is not None:
            self.notify_hub_shown(win, needs_shown=needs_shown, view=target_view)
            self._on_bar_dirty(target_tm)

    def handle_hub_action(self, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        raw_hub_wid = payload.get("hub_window_id")
        hub_wid = int(raw_hub_wid) if raw_hub_wid is not None else None
        if action == "back":
            self.focus_last_session_or_hide_hub(hub_window_id=hub_wid)
            return
        if action == "focus" and payload.get("window_id") is not None:
            self._sessions.focus_window(int(payload["window_id"]))
            return
        if action == "peek" and payload.get("hc_id"):
            hub_win = (
                self._windows.boss.window_id_map.get(hub_wid)
                if hub_wid is not None
                else None
            )
            target_tm = (
                (self._windows.window_tm(hub_win) if hub_win is not None else None)
                or self._windows.find_last_session_tm()
                or self._windows.boss.active_tab_manager
            )
            if target_tm is not None:
                self._hub.open_peek_in_tm(target_tm, str(payload["hc_id"]))
            return
        raise ValueError(f"Unsupported hub-action: {action!r}")

    def collect_kitty_windows(
        self,
    ) -> tuple[set[str], dict[str, dict[str, Any]], dict[str, SessionSnapshot]]:
        windows = self._windows
        open_sessions: set[str] = set()
        win_by_hc_id: dict[str, dict[str, Any]] = {}
        open_snaps: dict[str, SessionSnapshot] = {}
        for tm in windows.boss.all_tab_managers:
            if windows.is_detaching(tm):
                continue
            os_sess = ""
            for tab in tm.tabs:
                tab_title = str(tab.name or "")
                for win in tab:
                    if self._hub.is_float_window(win):
                        continue
                    key, hc_id = windows.ensure_bound(win)
                    hc_sess = key.display if key is not None else ""
                    os_sess = os_sess or hc_sess
                    if hc_id:
                        win_by_hc_id[hc_id] = {
                            "window_id": int(win.id),
                            "tab_title": tab_title,
                            "window_title": str(win.title or ""),
                            "session": hc_sess,
                        }
            if os_sess:
                open_sessions.add(os_sess)
                with suppress(AttributeError, RuntimeError):
                    open_snaps[os_sess] = windows.snapshot_tab_manager(tm)
        return open_sessions, win_by_hc_id, open_snaps

    def broadcast_snapshot(
        self,
        snapshot_json: str,
        *,
        shown: bool = False,
        view: str | None = None,
        target_wid: int | None = None,
    ) -> None:
        self._hub_last_snapshot = snapshot_json
        for wid in list(self._ready_hub_wids):
            is_shown_target = shown and (target_wid is None or wid == target_wid)
            if not is_shown_target:
                win = self._windows.boss.window_id_map.get(wid)
                if win is not None and not self._hub.is_float_visible(win):
                    continue
            self._write_to_hub_window(
                wid,
                encode_hub_snapshot_dcs(
                    snapshot_json,
                    shown=is_shown_target,
                    view=view if is_shown_target else None,
                    current_session=self._hub_session_for_wid(wid),
                ),
            )

    def on_daemon_snapshot(
        self,
        snapshot_json: str,
        shown: bool,
        view: str | None,
        target_wid: int | None,
    ) -> None:
        if self._is_shutting_down():
            return
        self._last_hub_push_at = time.monotonic()
        self.broadcast_snapshot(
            snapshot_json,
            shown=shown,
            view=view,
            target_wid=target_wid,
        )

    def on_hub_ready(self, hub_win: Any) -> None:
        hub_wid = int(hub_win.id)
        view = self._hub.view_for_os_window(int(hub_win.os_window_id))
        self._ready_hub_wids.add(hub_wid)
        self._send_shown(hub_wid, self._hub_last_snapshot, view)

    def _reply_hub_action(
        self,
        hub_wid: int,
        req_id: int | None,
        error: str | None,
    ) -> None:
        if req_id is None or self._is_shutting_down():
            return
        self._write_to_hub_window(hub_wid, encode_hub_reply_dcs(req_id, error=error))

    def _finish_async_hub_action(
        self,
        hub_wid: int,
        req_id: int | None,
        *,
        migrated: tuple[Any, str] | None = None,
    ) -> None:
        if self._is_shutting_down():
            return
        self._reply_hub_action(hub_wid, req_id, None)
        if migrated is not None:
            new_hub_win, view = migrated
            self.push_hub_snapshot(
                shown=True,
                view=view,
                target_wid=int(new_hub_win.id) if new_hub_win is not None else None,
            )
            return
        self.push_hub_snapshot()

    def _fail_async_hub_action(
        self, hub_wid: int, req_id: int | None, action: Any, exc: Exception
    ) -> None:
        if self._is_shutting_down():
            return
        if not isinstance(exc, RECOVERABLE_ERRORS):
            log_kitty_error(f"herdr hub action {action!r} failed: {exc!r}")
        err = str(exc) or type(exc).__name__
        if req_id is None:
            self._windows.boss.show_error(f"herdr-core ({action})", err)
        else:
            self._reply_hub_action(hub_wid, req_id, err)

    def _start_async_hub_mutation(
        self, hub_wid: int, req_id: int | None, payload: dict[str, Any]
    ) -> bool:
        sessions = self._sessions
        action = payload.get("action")

        def on_err(exc: Exception) -> None:
            self._fail_async_hub_action(hub_wid, req_id, action, exc)

        if action == "open" and payload.get("session"):
            self._hub.hide_all_floats()
            self.sync_kitty_state()
            sessions.open_session_async(
                parse_session_spec(str(payload["session"])),
                on_done=lambda _os_wid: self.sync_kitty_state(),
                on_error=on_err,
            )
            return True
        if action == "attach" and payload.get("hc_id"):
            self._hub.hide_all_floats()
            self.sync_kitty_state()
            sessions.attach_hc_async(
                str(payload["hc_id"]),
                session=str(payload.get("session") or ""),
                cwd=str(payload.get("cwd") or "") or None,
                title=str(payload.get("title") or "") or None,
                on_done=self.sync_kitty_state,
                on_error=on_err,
            )
            return True
        if action == "create" and payload.get("session"):
            key = parse_session_spec(str(payload["session"]))
            if payload.get("open"):
                self._hub.hide_all_floats()
                self.sync_kitty_state()

                def _open_created(_addr: str) -> None:
                    if self._is_shutting_down():
                        return
                    sessions.open_session_async(
                        key,
                        on_done=lambda _os_wid: self.sync_kitty_state(),
                        on_error=on_err,
                    )

                sessions.create_session_async(
                    key,
                    on_done=_open_created,
                    on_error=on_err,
                )
            else:
                sessions.create_session_async(
                    key,
                    on_done=lambda _addr: self._finish_async_hub_action(
                        hub_wid, req_id
                    ),
                    on_error=on_err,
                )
            return True
        if action == "rm" and payload.get("session"):
            sessions.delete_session_async(
                parse_session_spec(str(payload["session"])),
                hub_window_id=hub_wid,
                on_done=lambda migrated: self._finish_async_hub_action(
                    hub_wid, req_id, migrated=migrated
                ),
                on_error=on_err,
            )
            return True
        if action == "rm_terminal" and payload.get("hc_id"):
            sessions.remove_terminals_async(
                [str(payload["hc_id"])],
                hub_window_id=hub_wid,
                on_done=lambda migrated: self._finish_async_hub_action(
                    hub_wid, req_id, migrated=migrated
                ),
                on_error=on_err,
            )
            return True
        if action == "rename" and payload.get("session") and payload.get("new_name"):
            sessions.rename_session_async(
                parse_session_spec(str(payload["session"])),
                str(payload["new_name"]),
                on_done=lambda _key: self._finish_async_hub_action(hub_wid, req_id),
                on_error=on_err,
            )
            return True
        if action == "new_pane" and payload.get("session"):
            raw_wid = payload.get("window_id")
            sessions.spawn_in_session_async(
                parse_session_spec(str(payload["session"])),
                location=str(payload.get("location") or "tab"),
                window_id=int(raw_wid) if raw_wid is not None else None,
                cwd=str(payload.get("cwd") or "") or None,
                hub_window_id=hub_wid,
                on_done=lambda _res: self._finish_async_hub_action(hub_wid, req_id),
                on_error=on_err,
            )
            return True
        if action == "set_hidden" and payload.get("session"):
            key = parse_session_spec(str(payload["session"]))
            self._client.set_session_hidden_async(
                key.machine,
                key.name,
                bool(payload.get("hidden")),
                on_reply=lambda _res: self._finish_async_hub_action(hub_wid, req_id),
                on_error=on_err,
            )
            return True
        if action == "set_show_hidden":
            self._client.set_show_hidden_async(
                bool(payload.get("show_hidden")),
                on_reply=lambda _res: self._finish_async_hub_action(hub_wid, req_id),
                on_error=on_err,
            )
            return True
        return False

    def handle_hub_osc(self, hub_win: Any, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        if action == "ready":
            self.on_hub_ready(hub_win)
            return
        hub_wid = int(hub_win.id)
        if action == "inspect":
            raw_wid = payload.get("window_id")
            self._set_hub_inspect_target(
                hub_wid, int(raw_wid) if raw_wid is not None else None
            )
            return
        raw_id = payload.get("id")
        req_id = int(raw_id) if raw_id is not None else None
        try:
            if self._start_async_hub_mutation(hub_wid, req_id, payload):
                return
            self.handle_hub_action({**payload, "hub_window_id": hub_wid})
        except Exception as exc:  # noqa: BLE001 — always reply to Hub TUI
            self._fail_async_hub_action(hub_wid, req_id, action, exc)
            return
        self._reply_hub_action(hub_wid, req_id, None)

    def _arm_sync_cooldown(self) -> None:
        if self._sync_cooldown_timer is not None or self._is_shutting_down():
            return
        self._sync_cooldown_timer = schedule_kitty_timer(
            _KITTY_SYNC_THROTTLE_SECONDS, self._on_sync_cooldown
        )

    def _on_sync_cooldown(self, _timer_id: int | None = None) -> None:
        self._sync_cooldown_timer = None
        if not self._trailing_kitty_sync or self._is_shutting_down():
            self._trailing_kitty_sync = False
            return
        self._trailing_kitty_sync = False
        self.sync_kitty_state()
        self._arm_sync_cooldown()

    def schedule_sync_kitty_state(self) -> None:
        if self._is_shutting_down():
            return
        if self._sync_cooldown_timer is not None:
            self._trailing_kitty_sync = True
            return
        self.sync_kitty_state()
        self._arm_sync_cooldown()

    def sync_kitty_state(
        self,
        *,
        force_push: bool = False,
        shown: bool = False,
        view: str | None = None,
        target_wid: int | None = None,
    ) -> None:
        if self._is_shutting_down():
            return
        self._trailing_kitty_sync = False
        try:
            open_sessions, win_by_hc_id, open_snaps = self.collect_kitty_windows()
            sorted_sessions = sorted(open_sessions)
            hub_visible = self._hub.is_any_hub_visible()
            has_bars = self._has_live_bars()
            state = (
                sorted_sessions,
                win_by_hc_id,
                open_snaps,
                hub_visible,
                has_bars,
            )
            if not force_push and not shown and state == self._last_synced_kitty_state:
                return
            self._last_synced_kitty_state = state
            if force_push or shown:
                self._last_hub_push_at = time.monotonic()
            self._client.sync_kitty_windows(
                sorted_sessions,
                win_by_hc_id,
                open_snaps,
                hub_visible=hub_visible,
                has_bars=has_bars,
                force_push=force_push,
                shown=shown,
                view=normalize_hub_view(view) if view is not None else None,
                target_wid=target_wid,
            )
        except Exception as exc:  # noqa: BLE001
            log_kitty_error(f"herdr kitty state sync failed: {exc!r}")

    def push_hub_snapshot(
        self,
        *,
        shown: bool = False,
        view: str | None = None,
        target_wid: int | None = None,
    ) -> None:
        self.sync_kitty_state(
            force_push=True,
            shown=shown,
            view=view,
            target_wid=target_wid,
        )

    def shutdown(self) -> None:
        self._stop_preview_timer()
        cancel_kitty_timer(self._sync_cooldown_timer)
        self._sync_cooldown_timer = None
        self._trailing_kitty_sync = False
        self._inspect_targets.clear()
        self._last_preview.clear()
        self._preview_cache.clear()
        self._last_synced_kitty_state = None
