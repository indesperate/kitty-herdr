from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    cancel_kitty_timer,
    encode_hub_hidden_dcs,
    encode_toast_dcs,
    kitty_fdt,
    schedule_kitty_timer,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from .hub import HubWindowManager
    from .windows import WindowRegistry

_TOAST_URGENT_DURATION_SECONDS = 6.0
_TOAST_DONE_DURATION_SECONDS = 3.5


def _duration_for_state(state: str) -> float:
    if state in ("blocked", "error"):
        return _TOAST_URGENT_DURATION_SECONDS
    return _TOAST_DONE_DURATION_SECONDS


class ToastController:
    """Manages bottom-right floating attention toasts and auto-hide timers."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        *,
        jump_to_attention: Callable[..., None],
        is_shutting_down: Callable[[], bool],
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._jump_to_attention = jump_to_attention
        self._is_shutting_down = is_shutting_down
        self._ready_wids: set[int] = set()
        self._pending_payload_by_os_wid: dict[int, dict[str, Any]] = {}
        self._active_addr: str | None = None
        self._active_os_wid: int | None = None
        self._hide_timer: int | None = None

    @property
    def active_addr(self) -> str | None:
        return self._active_addr

    def _cancel_hide_timer(self) -> None:
        cancel_kitty_timer(self._hide_timer)
        self._hide_timer = None

    def _arm_hide_timer(self, duration: float) -> None:
        self._cancel_hide_timer()
        if self._is_shutting_down():
            return
        self._hide_timer = schedule_kitty_timer(duration, self._on_hide_timer)

    def _on_hide_timer(self, _timer_id: int | None = None) -> None:
        self._hide_timer = None
        if not self._is_shutting_down():
            self.hide_all()

    def _write_to_toast(self, wid: int, data: bytes) -> bool:
        ok = bool(self._windows.boss.child_monitor.needs_write(wid, data))
        if not ok:
            self._ready_wids.discard(wid)
        return ok

    def _pick_target_tm(self) -> Any:
        boss = self._windows.boss
        with suppress(ImportError, RuntimeError):
            focused_os_wid = int(kitty_fdt().current_focused_os_window_id())
            if (
                focused_os_wid
                and (tm := boss.os_window_map.get(focused_os_wid)) is not None
            ):
                return tm
        return self._windows.find_last_session_tm() or boss.active_tab_manager

    def on_attention(self, msg: dict[str, Any]) -> None:
        if self._is_shutting_down():
            return
        addr = str(msg.get("addr") or "")
        if not addr:
            return
        self._windows.flush_pending_tags()
        target_win = self._windows.find_window_by_hc_id(addr)
        if target_win is not None and self._windows.is_window_focused(target_win):
            return

        tm = self._pick_target_tm()
        if tm is None:
            return

        state = str(msg.get("state") or "")
        try:
            unseen_count = int(msg.get("unseen_count", 1) or 0)
        except (TypeError, ValueError):
            unseen_count = 1
        payload: dict[str, Any] = {
            "addr": addr,
            "state": state,
            "kind": str(msg.get("kind") or ""),
            "app": str(msg.get("app") or ""),
            "session": str(msg.get("session") or ""),
            "title": str(msg.get("title") or ""),
            "msg": str(msg.get("msg") or ""),
            "extra_count": max(0, unseen_count - 1),
        }

        os_wid = int(tm.os_window_id)
        toast_win = self._hub.show_toast_in_tm(tm)
        if toast_win is None and not self._hub.is_toast_launching(os_wid):
            return

        self._active_addr = addr
        self._active_os_wid = os_wid
        self._pending_payload_by_os_wid.clear()

        if toast_win is not None:
            toast_wid = int(toast_win.id)
            if toast_wid in self._ready_wids and self._write_to_toast(
                toast_wid, encode_toast_dcs(payload)
            ):
                pass
            else:
                self._pending_payload_by_os_wid[os_wid] = payload
        else:
            self._pending_payload_by_os_wid[os_wid] = payload

        self._arm_hide_timer(_duration_for_state(state))

    def handle_osc(self, toast_win: Any, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        os_wid = int(toast_win.os_window_id)
        toast_wid = int(toast_win.id)

        if action == "toast_ready":
            self._hub.note_toast_ready(os_wid)
            self._ready_wids.add(toast_wid)
            pending = self._pending_payload_by_os_wid.pop(os_wid, None)
            if pending is not None and self._active_os_wid == os_wid:
                if self._write_to_toast(toast_wid, encode_toast_dcs(pending)):
                    self._arm_hide_timer(_duration_for_state(str(pending.get("state") or "")))
            else:
                self._write_to_toast(toast_wid, encode_hub_hidden_dcs())
                self._hub.hide_toast_in_os_window(os_wid)
            return

        if action == "jump_attention":
            raw_addr = payload.get("addr")
            target_addr = str(raw_addr) if raw_addr else (self._active_addr or "")
            self.hide_all()
            self._jump_to_attention(
                source_window_id=toast_wid,
                target_addr=target_addr or None,
            )
            return

        if action == "dismiss_toast":
            self.hide_all()
            return

    def hide_if_addr(self, addr: str | None) -> None:
        if addr and self._active_addr == addr:
            self.hide_all()

    def hide_all(self) -> None:
        self._cancel_hide_timer()
        self._pending_payload_by_os_wid.clear()
        self._active_addr = None
        self._active_os_wid = None
        for wid in list(self._ready_wids):
            win = self._windows.boss.window_id_map.get(wid)
            if win is not None and self._hub.is_float_visible(win):
                self._write_to_toast(wid, encode_hub_hidden_dcs())
        self._hub.hide_all_toasts()

    def discard_ready_wid(self, wid: int) -> None:
        self._ready_wids.discard(wid)

    def shutdown(self) -> None:
        self._cancel_hide_timer()
        self._pending_payload_by_os_wid.clear()
        self._active_addr = None
        self._active_os_wid = None
        self._ready_wids.clear()
