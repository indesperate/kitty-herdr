from __future__ import annotations

import time
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    RECOVERABLE_ERRORS,
    SessionSnapshot,
    addr_machine,
    encode_hub_hidden_dcs,
    encode_hub_peek_dcs,
    encode_hub_reply_dcs,
    encode_hub_snapshot_dcs,
    log_kitty_error,
    normalize_hub_view,
    parse_session_spec,
    validate_machine_name,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from .hub import HubWindowManager
    from .rpc import HerdrClient
    from .sessions import SessionManager
    from .store import WorkspaceStore
    from .transport import DaemonTransport
    from .windows import WindowRegistry


class HubBridge:
    """Handles Hub IPC, 1-hop daemon snapshot/peek relay, and async Hub actions."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        transport: DaemonTransport,
        client: HerdrClient,
        store: WorkspaceStore,
        sessions: SessionManager,
        *,
        on_bar_dirty: Callable[[Any], None],
        on_snapshot_counts: Callable[[tuple[int, int, int, int]], None],
        has_live_bars: Callable[[], bool],
        is_shutting_down: Callable[[], bool],
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._transport = transport
        self._client = client
        self._store = store
        self._sessions = sessions
        self._on_bar_dirty = on_bar_dirty
        self._on_snapshot_counts = on_snapshot_counts
        self._has_live_bars = has_live_bars
        self._is_shutting_down = is_shutting_down
        self._last_hub_push_at = 0.0
        self._ready_hub_wids: set[int] = set()
        self._hub_last_snapshot: str | None = None
        self._peek_active = False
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

    def has_cached_snapshot(self) -> bool:
        return self._hub_last_snapshot is not None

    def discard_ready_wid(self, wid: int) -> None:
        self._ready_hub_wids.discard(wid)

    def invalidate_detached_cache(self, machine: str | None) -> None:
        self._client.invalidate_detached_cache(machine)

    def invalidate_all_detached_caches(self) -> None:
        self._client.invalidate_detached_cache(all_machines=True)

    def _stop_peek(self) -> None:
        if self._peek_active:
            self._peek_active = False
            self._client.peek_stop()

    def _write_to_hub_window(self, wid: int, data: bytes) -> bool:
        ok = bool(self._windows.boss.child_monitor.needs_write(wid, data))
        if not ok:
            self._ready_hub_wids.discard(wid)
        return ok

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
        self._stop_peek()
        hub_wid = int(hub_win.id)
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
        if toggle and self._hub.is_hub_focused_in_tm(target_tm):
            self._hub.hide_in_os_window(os_wid)
            return
        target_view = (
            normalize_hub_view(view)
            if view is not None
            else self._hub.view_for_os_window(os_wid)
        )
        if self._windows.tm_session_key(target_tm) is not None:
            self._windows.note_last_session_os_window(os_wid)
        win, needs_shown = self._hub.show_in_tm(target_tm, view=target_view)
        if win is not None:
            self.notify_hub_shown(win, needs_shown=needs_shown, view=target_view)
            self._on_bar_dirty(target_tm)

    def on_daemon_peek(self, msg: dict[str, Any]) -> None:
        if self._is_shutting_down():
            return
        if msg.get("op") in ("closed", "error"):
            self._peek_active = False
        targets = list(self._ready_hub_wids)
        if not targets:
            return
        frame = encode_hub_peek_dcs(msg)
        for wid in targets:
            win = self._windows.boss.window_id_map.get(wid)
            if win is not None and not self._hub.is_float_visible(win):
                continue
            self._write_to_hub_window(wid, frame)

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
        counts: tuple[int, int, int, int],
        *,
        shown: bool = False,
        view: str | None = None,
        target_wid: int | None = None,
    ) -> None:
        self._hub_last_snapshot = snapshot_json
        targets = list(self._ready_hub_wids)
        self._on_snapshot_counts(counts)
        if not targets:
            return
        plain_frame: bytes | None = None
        for wid in targets:
            is_shown_target = shown and (target_wid is None or wid == target_wid)
            if not is_shown_target:
                win = self._windows.boss.window_id_map.get(wid)
                if win is not None and not self._hub.is_float_visible(win):
                    continue
            if is_shown_target:
                self._write_to_hub_window(
                    wid,
                    encode_hub_snapshot_dcs(
                        snapshot_json,
                        shown=True,
                        view=view,
                        current_session=self._hub_session_for_wid(wid),
                    ),
                )
            else:
                if plain_frame is None:
                    plain_frame = encode_hub_snapshot_dcs(snapshot_json, shown=False)
                self._write_to_hub_window(wid, plain_frame)

    def on_daemon_snapshot(
        self,
        snapshot_json: str,
        counts: tuple[int, int, int, int],
        shown: bool,
        view: str | None,
        target_wid: int | None,
    ) -> None:
        if self._is_shutting_down():
            return
        self._last_hub_push_at = time.monotonic()
        self.broadcast_snapshot(
            snapshot_json,
            counts,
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
        *,
        machine: str | None = None,
    ) -> None:
        if req_id is None or self._is_shutting_down():
            return
        self._write_to_hub_window(
            hub_wid, encode_hub_reply_dcs(req_id, error=error, machine=machine)
        )

    def _finish_async_hub_action(
        self,
        hub_wid: int,
        req_id: int | None,
        *,
        migrated: tuple[Any, str] | None = None,
        machine: str | None = None,
    ) -> None:
        if self._is_shutting_down():
            return
        self._reply_hub_action(hub_wid, req_id, None, machine=machine)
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

    def _start_add_machine(
        self,
        hub_wid: int,
        req_id: int | None,
        target: str,
        *,
        name: str | None = None,
    ) -> None:
        try:
            clean_target = target.strip()
            if not clean_target:
                raise ValueError("SSH target cannot be empty.")
            clean_name = validate_machine_name(name) if name else None
        except RECOVERABLE_ERRORS as exc:
            self._reply_hub_action(hub_wid, req_id, str(exc))
            return

        def _on_reply(res: Any) -> None:
            added = str((res or {}).get("name") or clean_name or "") or None
            self._finish_async_hub_action(hub_wid, req_id, machine=added)

        try:
            self._client.machine_add_async(
                clean_target,
                name=clean_name,
                on_reply=_on_reply,
                on_error=lambda exc: self._fail_async_hub_action(
                    hub_wid, req_id, "add_machine", exc
                ),
            )
        except RECOVERABLE_ERRORS as exc:
            self._reply_hub_action(hub_wid, req_id, str(exc))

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
                is_task=bool(payload.get("is_task")),
                cwd=str(payload.get("cwd") or "") or None,
                title=str(payload.get("title") or "") or None,
                on_done=self.sync_kitty_state,
                on_error=on_err,
            )
            return True
        if action == "add_machine" and payload.get("target"):
            self._start_add_machine(
                hub_wid,
                req_id,
                str(payload["target"]),
                name=str(payload.get("name") or "") or None,
            )
            return True
        if action == "create" and payload.get("session"):
            sessions.create_session_async(
                parse_session_spec(str(payload["session"])),
                on_done=lambda _addr: self._finish_async_hub_action(hub_wid, req_id),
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
        if action == "rm_terminals" and payload.get("hc_ids"):
            raw_ids = payload["hc_ids"]
            if not isinstance(raw_ids, list):
                raise ValueError("hc_ids must be a list.")
            hc_ids = [str(x) for x in raw_ids if x]
            if not hc_ids:
                raise ValueError("hc_ids cannot be empty.")
            sessions.remove_terminals_async(
                hc_ids,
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
        if (
            action == "rename_machine"
            and payload.get("machine")
            and payload.get("new_name")
        ):
            sessions.rename_machine_async(
                str(payload["machine"]),
                str(payload["new_name"]),
                on_done=lambda: self._finish_async_hub_action(hub_wid, req_id),
                on_error=on_err,
            )
            return True
        if action == "rm_machine" and payload.get("machine"):
            sessions.remove_machine_async(
                str(payload["machine"]),
                on_done=lambda: self._finish_async_hub_action(hub_wid, req_id),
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
        if action == "rerun_task" and payload.get("line"):
            old_hc = str(payload.get("hc_id") or "")
            raw_sess = str(payload.get("session") or "")

            def _after_rerun(_res: Any) -> None:
                if not old_hc:
                    self._finish_async_hub_action(hub_wid, req_id)
                    return
                try:
                    sessions.remove_terminals_async(
                        [old_hc],
                        hub_window_id=hub_wid,
                        on_done=lambda migrated: self._finish_async_hub_action(
                            hub_wid, req_id, migrated=migrated
                        ),
                        on_error=lambda _exc: self._finish_async_hub_action(
                            hub_wid, req_id
                        ),
                    )
                except RECOVERABLE_ERRORS:
                    self._finish_async_hub_action(hub_wid, req_id)

            sessions.run_task_in_session_async(
                str(payload["line"]),
                key=parse_session_spec(raw_sess) if raw_sess else None,
                machine=addr_machine(old_hc),
                cwd=str(payload.get("cwd") or "") or None,
                hub_window_id=hub_wid,
                on_done=_after_rerun,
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
        if action == "set_view" and payload.get("view"):
            self._hub.set_view_for_os_window(
                int(hub_win.os_window_id), str(payload["view"])
            )
            return
        if action == "peek_start" and payload.get("hc_id"):
            self._peek_active = True
            self._client.peek_start(str(payload["hc_id"]))
            return
        if action == "peek_input" and payload.get("data_b64"):
            self._client.peek_input(str(payload["data_b64"]))
            return
        if action == "peek_stop":
            self._stop_peek()
            return
        raw_id = payload.get("id")
        req_id = int(raw_id) if raw_id is not None else None
        try:
            if self._start_async_hub_mutation(hub_wid, req_id, payload):
                return
            self.handle_hub_action({**payload, "hub_window_id": hub_wid})
        except RECOVERABLE_ERRORS as exc:
            self._fail_async_hub_action(hub_wid, req_id, action, exc)
            return
        except Exception as exc:  # noqa: BLE001 — always reply to Hub TUI
            self._fail_async_hub_action(hub_wid, req_id, action, exc)
            return
        self._reply_hub_action(hub_wid, req_id, None)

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

    def schedule_hub_push(self) -> None:
        self.sync_kitty_state(force_push=False)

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
        self._stop_peek()
        self._last_synced_kitty_state = None
