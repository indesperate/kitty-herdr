from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    FLOAT_BORDER_DONE,
    FLOAT_BORDER_ERROR,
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

_TOAST_URGENT_DURATION_SECONDS = 10.0
_TOAST_DONE_DURATION_SECONDS = 6.0
_TOAST_HOVER_RESUME_MIN_SECONDS = 2.0
_TOAST_BORDER_DEFAULT = 0x45475A
_TOAST_BORDER_DONE = FLOAT_BORDER_DONE
_TOAST_BORDER_BLOCKED = 0x5A5243
_TOAST_BORDER_ERROR = FLOAT_BORDER_ERROR
_TOAST_BORDER_HOVER = 0x547B7D


def _duration_for_state(state: str) -> float:
    if state in ("blocked", "error"):
        return _TOAST_URGENT_DURATION_SECONDS
    return _TOAST_DONE_DURATION_SECONDS


def _border_color_for_state(state: str) -> int:
    if state == "done":
        return _TOAST_BORDER_DONE
    if state == "blocked":
        return _TOAST_BORDER_BLOCKED
    if state == "error":
        return _TOAST_BORDER_ERROR
    return _TOAST_BORDER_DEFAULT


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
        self._active_state: str = ""
        self._hide_timer: int | None = None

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

    def _notify_visible_toasts_hidden(
        self, *, except_os_wid: int | None = None
    ) -> None:
        for wid in list(self._ready_wids):
            win = self._windows.boss.window_id_map.get(wid)
            if (
                win is not None
                and (
                    except_os_wid is None
                    or getattr(win, "os_window_id", None) != except_os_wid
                )
                and self._hub.is_float_visible(win)
            ):
                self._write_to_toast(wid, encode_hub_hidden_dcs())

    def _reset_active_state(self) -> None:
        self._cancel_hide_timer()
        self._pending_payload_by_os_wid.clear()
        self._active_addr = None
        self._active_os_wid = None
        self._active_state = ""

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
        duration = _duration_for_state(state)
        try:
            unseen_count = int(msg.get("unseen_count", 1) or 0)
        except (TypeError, ValueError):
            unseen_count = 1
        payload = {
            **{k: v for k, v in msg.items() if k not in ("event", "unseen_count")},
            "extra_count": max(0, unseen_count - 1),
            "duration_ms": int(duration * 1000),
        }

        os_wid = int(tm.os_window_id)
        if self._active_os_wid is not None and self._active_os_wid != os_wid:
            self._notify_visible_toasts_hidden(except_os_wid=os_wid)
        toast_win = self._hub.show_toast_in_tm(tm)
        if toast_win is None:
            return

        self._active_addr = addr
        self._active_os_wid = os_wid
        self._active_state = state
        self._pending_payload_by_os_wid.clear()

        self._hub.set_float_border_color(toast_win, _border_color_for_state(state))

        if (
            (toast_wid := int(toast_win.id)) not in self._ready_wids
            or not self._write_to_toast(toast_wid, encode_toast_dcs(payload))
        ):
            self._pending_payload_by_os_wid[os_wid] = payload

        self._arm_hide_timer(duration)

    def handle_osc(self, toast_win: Any, payload: dict[str, Any]) -> None:
        action = payload.get("action")
        os_wid = int(toast_win.os_window_id)
        toast_wid = int(toast_win.id)

        if action == "toast_ready":
            self._ready_wids.add(toast_wid)
            pending = self._pending_payload_by_os_wid.pop(os_wid, None)
            if pending is not None and self._active_os_wid == os_wid:
                state = str(pending.get("state") or "")
                self._active_state = state
                self._hub.set_float_border_color(
                    toast_win, _border_color_for_state(state)
                )
                if self._write_to_toast(toast_wid, encode_toast_dcs(pending)):
                    self._arm_hide_timer(_duration_for_state(state))
            else:
                self._write_to_toast(toast_wid, encode_hub_hidden_dcs())
                self._hub.hide_toast_in_os_window(os_wid)
            return

        if action == "toast_hover":
            if self._active_os_wid != os_wid:
                return
            if bool(payload.get("hovered")):
                self._cancel_hide_timer()
                self._hub.set_float_border_color(toast_win, _TOAST_BORDER_HOVER)
            else:
                self._hub.set_float_border_color(
                    toast_win, _border_color_for_state(self._active_state)
                )
                try:
                    rem_ms = int(payload.get("remaining_ms") or 0)
                except (TypeError, ValueError):
                    rem_ms = 0
                delay = (
                    max(0.2, rem_ms / 1000.0)
                    if rem_ms > 0
                    else _TOAST_HOVER_RESUME_MIN_SECONDS
                )
                self._arm_hide_timer(delay)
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
        self._reset_active_state()
        self._notify_visible_toasts_hidden()
        self._hub.hide_all_toasts()

    def discard_ready_wid(self, wid: int) -> None:
        self._ready_wids.discard(wid)

    def shutdown(self) -> None:
        self._reset_active_state()
        self._ready_wids.clear()
