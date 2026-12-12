from __future__ import annotations

import time
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    RECOVERABLE_ERRORS,
    SessionKey,
    SessionSnapshot,
    addr_machine,
    log_kitty_error,
    parse_session_spec,
    snapshot_layout_payload,
)
from .rpc import HerdrClient

if TYPE_CHECKING:
    from collections.abc import Callable

    from .store import WorkspaceStore
    from .windows import WindowRegistry

_DROPPED_SESSION_TTL_SECONDS = 60.0


class RecoveryManager:
    """Handles event-driven layout saves, stream-loss detection, and pane recovery."""

    def __init__(
        self,
        windows: WindowRegistry,
        client: HerdrClient,
        store: WorkspaceStore,
        *,
        open_session: Callable[[SessionKey], int],
        session_for_addr: Callable[[str], str | None],
        is_shutting_down: Callable[[], bool],
        on_pending_recovery_changed: Callable[[bool], None] | None = None,
    ) -> None:
        self._windows = windows
        self._client = client
        self._store = store
        self._open_session = open_session
        self._session_for_addr = session_for_addr
        self._is_shutting_down = is_shutting_down
        self._on_pending_recovery_changed = on_pending_recovery_changed
        self._last_pending_recovery = False
        self._last_saved_layout: dict[SessionKey, dict[str, Any]] = {}
        self._dropped_panes: dict[SessionKey, set[str]] = {}
        self._recently_dropped_sessions: dict[SessionKey, float] = {}
        self._resync_req_id: int | None = None
        self._resync_pending = False

    def _sync_pending_recovery(self) -> None:
        pending = self.has_pending_recovery()
        if pending != self._last_pending_recovery:
            self._last_pending_recovery = pending
            if self._on_pending_recovery_changed is not None:
                self._on_pending_recovery_changed(pending)

    def invalidate_saved_layout(self, key: SessionKey) -> None:
        self._last_saved_layout.pop(key, None)

    def _prepare_snapshot(
        self,
        tm: Any,
        *,
        exclude_wids: set[int] | None = None,
        updated_ms: int | None = None,
    ) -> tuple[SessionSnapshot, dict[str, Any]] | None:
        snap = self._windows.snapshot_tab_manager(tm, exclude_wids=exclude_wids)
        if not snap["tabs"]:
            return None
        layout_payload = snapshot_layout_payload(snap)
        full_snap: SessionSnapshot = {
            **snap,
            "updated_ms": int(time.time() * 1000) if updated_ms is None else updated_ms,
        }
        return full_snap, layout_payload

    def save_if_changed(
        self,
        tm: Any,
        *,
        key_hint: SessionKey | None = None,
        exclude_wids: set[int] | None = None,
    ) -> None:
        windows = self._windows
        if (
            tm is None
            or windows.is_detaching(tm)
            or windows.boss.is_quitting
            or self._is_shutting_down()
        ):
            return
        key = key_hint or windows.tm_session_key(tm)
        if key is None or key in self._dropped_panes:
            return
        if (prepared := self._prepare_snapshot(tm, exclude_wids=exclude_wids)) is None:
            return
        full_snap, layout_payload = prepared
        if self._last_saved_layout.get(key) == layout_payload:
            return
        self._last_saved_layout[key] = layout_payload
        try:
            self._store.save_snapshot_notify(key, full_snap)
        except RECOVERABLE_ERRORS as exc:
            self._last_saved_layout.pop(key, None)
            log_kitty_error(f"herdr layout save failed for {key.display}: {exc}")

    def save_snapshot_sync(
        self, tm: Any, key: SessionKey, *, updated_ms: int | None = None
    ) -> None:
        if (prepared := self._prepare_snapshot(tm, updated_ms=updated_ms)) is None:
            return
        full_snap, layout_payload = prepared
        self._store.save_snapshot(key, full_snap, touch=True)
        self._last_saved_layout[key] = layout_payload

    def save_snapshot_notify(
        self, tm: Any, key: SessionKey, *, updated_ms: int | None = None
    ) -> None:
        if (prepared := self._prepare_snapshot(tm, updated_ms=updated_ms)) is None:
            return
        full_snap, layout_payload = prepared
        self._store.save_snapshot_notify(key, full_snap, touch=True)
        self._last_saved_layout[key] = layout_payload

    def drop_snapshot_sync(self, key: SessionKey) -> None:
        self.invalidate_saved_layout(key)
        self._store.drop_snapshot(key)

    def drop_snapshot_notify(self, key: SessionKey) -> None:
        self.invalidate_saved_layout(key)
        self._store.drop_snapshot_notify(key)

    def has_pending_recovery(self) -> bool:
        now = time.monotonic()
        recent = list(self._recently_dropped_sessions.items())
        if any(now - ts <= _DROPPED_SESSION_TTL_SECONDS for _, ts in recent):
            return True
        expired_recent = {k for k, _ in recent}
        return any(k not in expired_recent for k in list(self._dropped_panes))

    def clear_session_recovery(self, key: SessionKey) -> None:
        self._recently_dropped_sessions.pop(key, None)
        self._dropped_panes.pop(key, None)
        self._sync_pending_recovery()

    def discard_dropped_pane(self, key: SessionKey, hc_id: str) -> None:
        if dropped := self._dropped_panes.get(key):
            dropped.discard(hc_id)
            if not dropped:
                self._dropped_panes.pop(key, None)
            self._sync_pending_recovery()

    def record_stream_drop(
        self, tm: Any, key: SessionKey, hc_id: str, *, has_other_windows: bool
    ) -> None:
        self._dropped_panes.setdefault(key, set()).add(hc_id)
        if not has_other_windows:
            self._windows.mark_detaching(tm)
            self._windows.forget_os_window(int(tm.os_window_id))
            self._recently_dropped_sessions[key] = time.monotonic()
        self._sync_pending_recovery()

    def _prune_dropped_sessions(self) -> None:
        ts = time.monotonic()
        for key, dropped_at in list(self._recently_dropped_sessions.items()):
            if ts - dropped_at > _DROPPED_SESSION_TTL_SECONDS:
                self._recently_dropped_sessions.pop(key, None)
                if self._windows.find_open_session_tm(key) is None:
                    self._dropped_panes.pop(key, None)
        self._sync_pending_recovery()

    def is_stream_loss(self, key: SessionKey, hc_id: str) -> bool:
        try:
            return self._client.is_stream_loss(key.machine, hc_id)
        except RECOVERABLE_ERRORS:
            return True

    def _recovery_key_for_addr(self, addr: str) -> SessionKey | None:
        for key, addrs in self._dropped_panes.items():
            if addr in addrs:
                return key
        if sess_name := self._session_for_addr(addr):
            return SessionKey(addr_machine(addr), sess_name)
        return None

    def reattach_pane_in_tm(
        self,
        tm: Any,
        key: SessionKey,
        hc_id: str,
        *,
        cwd: str | None = None,
        title: str | None = None,
        default_title: str | None = None,
        initial_title: str | None = None,
    ) -> Any:
        if not default_title and not title:
            with suppress(*RECOVERABLE_ERRORS):
                info = self._client.terminal_info(hc_id, session=key.display)
                if info is not None:
                    default_title = str(info.get("default_title") or "") or None
                    initial_title = str(info.get("initial_title") or "") or None
        return self._windows.launch_hc_window(
            key,
            hc_id,
            cwd=cwd,
            location="tab",
            src_win=self._windows.anchor_window_in_tm(tm),
            title=title,
            default_title=default_title,
            initial_title=initial_title,
        )

    def on_terminal_restarted(self, addr: str) -> None:
        if self._is_shutting_down():
            return
        self._windows.flush_pending_tags()
        self._prune_dropped_sessions()
        key = self._recovery_key_for_addr(addr)
        if key is None:
            return
        tm = self._windows.find_open_session_tm(key)
        if tm is not None:
            self.discard_dropped_pane(key, addr)
            if self._windows.find_window_by_hc_id(addr) is None:
                self.reattach_pane_in_tm(tm, key, addr)
        elif key in self._recently_dropped_sessions:
            self.clear_session_recovery(key)
            self._open_session(key)

    def on_missed_resync(self) -> None:
        if self._is_shutting_down():
            return
        self._prune_dropped_sessions()
        if not (self._dropped_panes or self._recently_dropped_sessions):
            return
        if self._resync_req_id is not None:
            self._resync_pending = True
            return

        dropped_panes = {
            k.display: sorted(addrs)
            for k, addrs in self._dropped_panes.items()
            if addrs
        }
        dropped_sessions = [k.display for k in self._recently_dropped_sessions]

        def _finish() -> None:
            self._resync_req_id = None
            if self._resync_pending and not self._is_shutting_down():
                self._resync_pending = False
                self.on_missed_resync()

        def _on_reply(plan: Any) -> None:
            try:
                if self._is_shutting_down() or not isinstance(plan, dict):
                    return
                self._apply_recovery_plan(plan)
            finally:
                _finish()

        def _on_error(exc: Exception) -> None:
            if not isinstance(exc, RECOVERABLE_ERRORS):
                log_kitty_error(f"herdr recovery resync failed: {exc}")
            _finish()

        try:
            self._resync_req_id = self._client.plan_recovery_async(
                dropped_panes,
                dropped_sessions,
                on_reply=_on_reply,
                on_error=_on_error,
            )
        except Exception as exc:  # noqa: BLE001
            _on_error(exc)

    def _apply_recovery_plan(self, plan: dict[str, Any]) -> None:
        self._windows.flush_pending_tags()
        self._prune_dropped_sessions()
        for item in plan.get("reattach") or ():
            if not isinstance(item, dict):
                continue
            raw_sess = str(item.get("session") or "")
            addr = str(item.get("addr") or "")
            if not raw_sess or not addr:
                continue
            try:
                key = parse_session_spec(raw_sess)
            except ValueError:
                continue
            dropped_addrs = self._dropped_panes.get(key)
            if not dropped_addrs or addr not in dropped_addrs:
                continue
            tm = self._windows.find_open_session_tm(key)
            if tm is None:
                continue
            dropped_addrs.discard(addr)
            if not dropped_addrs:
                self._dropped_panes.pop(key, None)
            if self._windows.find_window_by_hc_id(addr) is None:
                self.reattach_pane_in_tm(
                    tm,
                    key,
                    addr,
                    default_title=str(item.get("default_title") or "") or None,
                    initial_title=str(item.get("initial_title") or "") or None,
                )

        for raw_sess in plan.get("reopen_sessions") or ():
            try:
                key = parse_session_spec(str(raw_sess or ""))
            except ValueError:
                continue
            if key in self._recently_dropped_sessions:
                self.clear_session_recovery(key)
                self._open_session(key)
        self._sync_pending_recovery()

    def shutdown(self) -> None:
        if self._resync_req_id is not None:
            self._client.transport.cancel(self._resync_req_id)
            self._resync_req_id = None
        self._resync_pending = False
