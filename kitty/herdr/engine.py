from __future__ import annotations

import time
import weakref
from contextlib import suppress
from typing import Any

from .bar import BarBridge
from .common import (
    RECOVERABLE_ERRORS,
    USER_VAR_HC_ACTION,
    USER_VAR_HC_ID,
    USER_VAR_HC_SESSION,
    SessionKey,
    addr_machine,
    decode_hub_osc_value,
    iter_tm_windows,
    kitty_fdt,
    log_kitty_error,
    schedule_kitty_timer,
)
from .drop import RemoteDropController
from .hub import HubHostController, HubWindowManager
from .hub_bridge import HubBridge
from .recovery import RecoveryManager
from .remote_file import RemoteFileController
from .rpc import HcEventSubscriber, HerdrClient
from .sessions import SessionManager
from .toast import ToastController
from .transfer_float import TransferFloatManager
from .transport import DaemonTransport
from .windows import WindowRegistry

__all__ = ["HerdrEngine", "get_engine"]

_HUB_FOCUS_REFRESH_MIN_INTERVAL_SECONDS = 0.25

_engines: weakref.WeakKeyDictionary[Any, HerdrEngine] = weakref.WeakKeyDictionary()


def _clear_done_program_status(win: Any) -> bool:
    """Unlike Kitty's on_seen_by_user, keep errors until explicitly cleared."""
    if not win.program_status.remove(lambda record: record.state.value == "done"):
        return False
    win.program_status_changed()
    return True


class HerdrEngine:
    """Composition root and Kitty watcher hook dispatcher for herdr."""

    def __init__(
        self,
        boss: Any,
        *,
        transport: DaemonTransport | None = None,
        client: HerdrClient | None = None,
        subscriber: HcEventSubscriber | None = None,
        hub: HubWindowManager | None = None,
    ) -> None:
        self._started = False
        self._shutting_down = False

        self.boss = boss
        self.transport = transport or (
            client.transport if client is not None else DaemonTransport(boss=boss)
        )
        self.client = client or HerdrClient(self.transport)
        self.hub = hub or HubWindowManager(boss, on_hidden=self._notify_hub_hidden)
        self.windows = WindowRegistry(
            boss,
            self.hub,
            self.client,
            on_window_bound=self._on_window_bound,
        )
        self._transfers = TransferFloatManager(
            self.windows,
            self.hub,
            self.client,
            is_shutting_down=lambda: self._shutting_down,
        )
        self._remote_file = RemoteFileController(
            self.windows,
            self.hub,
            self.client,
            transfers=self._transfers,
            is_shutting_down=lambda: self._shutting_down,
        )
        self.windows.set_open_url_handler(self._remote_file.handle_open_url)
        self.hub_host = HubHostController(
            self.windows,
            self.hub,
            self.client,
            on_migrated=self._schedule_bar_push,
        )
        self._recovery = RecoveryManager(
            self.windows,
            self.client,
            open_session=lambda key: self.sessions.open_session(key, hide_hub=False),
            session_for_addr=lambda addr: self.subscriber.session_for_addr(addr),
            is_shutting_down=lambda: self._shutting_down,
            on_pending_recovery_changed=self.client.set_pending_recovery,
        )
        self.sessions = SessionManager(
            self.windows,
            self.client,
            self.hub,
            self.hub_host,
            self._recovery,
            on_bar_dirty=self._schedule_bar_push,
        )
        self._bar_bridge = BarBridge(
            self.windows,
            self.hub,
            self.sessions,
            toggle_hub=self.toggle_hub,
            is_shutting_down=lambda: self._shutting_down,
            on_layout_dirty=self._recovery.save_if_changed,
            on_bars_changed=self._on_bars_changed,
        )
        self._drop = RemoteDropController(
            self.windows,
            self.hub,
            self.client,
            transfers=self._transfers,
            is_shutting_down=lambda: self._shutting_down,
        )
        self.windows.set_drop_handler(self._drop.handle_window_drop)
        self._hub_bridge = HubBridge(
            self.windows,
            self.hub,
            self.client,
            self.sessions,
            on_bar_dirty=self._bar_bridge.schedule_push,
            has_live_bars=self._bar_bridge.has_live_bars,
            is_shutting_down=lambda: self._shutting_down,
        )
        self._toast = ToastController(
            self.windows,
            self.hub,
            jump_to_attention=self.jump_to_attention,
            is_shutting_down=lambda: self._shutting_down,
        )
        self.subscriber = subscriber or HcEventSubscriber(
            self.client,
            on_attention=self._toast.on_attention,
            on_restarted=self._recovery.on_terminal_restarted,
            on_resync=self._recovery.on_missed_resync,
            on_ui_dirty=self._on_ui_dirty,
            on_hub_snapshot=self._hub_bridge.on_daemon_snapshot,
            on_bar_meta=self._bar_bridge.on_daemon_bar_meta,
            on_transfer_progress=self._transfers.on_transfer_progress,
        )

    # --- Internal wiring callbacks ---

    def _schedule_bar_push(self, tm: Any) -> None:
        self._bar_bridge.schedule_push(tm)

    def _on_bars_changed(self) -> None:
        if not self._shutting_down:
            self._hub_bridge.sync_kitty_state()

    def _on_window_bound(self, tm: Any, key: SessionKey) -> None:
        self.hub.ensure_bar_in_tm(tm)
        self._bar_bridge.schedule_push(tm)
        self._recovery.save_if_changed(tm, key_hint=key)
        self._hub_bridge.sync_kitty_state()

    def _on_ui_dirty(self, bar_event: bool) -> None:
        if self._shutting_down:
            return
        if self.hub.is_any_hub_visible() or (
            bar_event and self._bar_bridge.has_live_bars()
        ):
            self._hub_bridge.push_hub_snapshot()

    def _notify_hub_hidden(self, hub_win: Any) -> None:
        if hub_win is not None:
            self.hub_host.clear_pin(int(hub_win.os_window_id))
        self._hub_bridge.notify_hub_hidden(hub_win)

    def _mark_pane_seen(self, hc_id: str | None) -> None:
        if hc_id:
            self.client.mark_seen(hc_id)
            self._toast.hide_if_addr(hc_id)

    def toggle_hub(
        self,
        *,
        toggle: bool = False,
        view: str | None = None,
        source_window_id: int | None = None,
    ) -> None:
        self._remote_file.close_all_prompts()
        self._toast.hide_all()
        self._hub_bridge.toggle_hub(
            toggle=toggle, view=view, source_window_id=source_window_id
        )

    def jump_to_attention(
        self,
        source_window_id: int | None = None,
        target_addr: str | None = None,
    ) -> None:
        if self._shutting_down:
            return
        self._remote_file.close_all_prompts()
        self._toast.hide_all()
        self.hub.hide_all_floats()
        self.windows.flush_pending_tags()

        addr = str(target_addr or "").strip()
        session = ""
        if not addr:
            src_win, src_tm = self.windows.resolve_source(source_window_id)
            if src_win is not None and self.hub.is_float_window(src_win):
                active = (
                    getattr(src_tm, "active_window", None)
                    if src_tm is not None
                    else None
                ) or self.boss.active_window
                src_win = (
                    active
                    if active is not None and not self.hub.is_float_window(active)
                    else None
                )
            exclude_addr = (
                (self.windows.hc_id(src_win) or "") if src_win is not None else ""
            )
            target = self.client.next_attention(exclude_addr=exclude_addr)
            if not target:
                return
            addr = str(target.get("addr") or "").strip()
            session = str(target.get("session") or "").strip()
            if not addr:
                return

        if (win := self.windows.find_window_by_hc_id(addr)) is not None:
            self.sessions.focus_window(int(win.id))
            self.client.mark_seen(addr)
            self._hub_bridge.sync_kitty_state()
            return

        if not session and (sess_name := self.subscriber.session_for_addr(addr)):
            session = SessionKey(addr_machine(addr), sess_name).display
        self.client.mark_seen(addr)
        self.sessions.attach_hc_async(
            addr,
            session=session,
            on_done=self._hub_bridge.sync_kitty_state,
            on_error=lambda exc: self.boss.show_error(
                "herdr-core (jump-attention)", str(exc) or type(exc).__name__
            ),
        )

    # --- Boot & Kitty watcher hooks ---

    def on_load(self, _data: dict[str, Any]) -> None:
        if not self._started:
            self._started = True
            self._drop.install_clipboard_hook()
            self.transport.subscribe(self.subscriber.handle_message)
            add_timer = None
            remove_timer = None
            with suppress(ImportError, RuntimeError):
                fdt = kitty_fdt()
                add_timer = fdt.add_timer
                remove_timer = fdt.remove_timer
            self.transport.start(
                self.boss,
                add_timer=add_timer,
                remove_timer=remove_timer,
            )
            schedule_kitty_timer(0.0, self._on_initial_boot)

    def _on_initial_boot(self, _timer_id: int | None = None) -> None:
        if self._shutting_down:
            return
        self.windows.flush_pending_tags()
        self.sessions.restore_pending_startup()
        for tm in list(self.boss.all_tab_managers):
            self.hub.ensure_bar_in_tm(tm)
            for win in iter_tm_windows(tm):
                if not self.hub.is_float_window(win):
                    self.windows.ensure_bound(win)
        if not self._hub_bridge.has_cached_snapshot():
            self._hub_bridge.push_hub_snapshot()
        else:
            self._hub_bridge.sync_kitty_state()

    def on_cwd_change(self, window: Any, data: dict[str, Any]) -> None:
        if (
            not self.hub.is_float_window(window)
            and self.windows.note_cwd(int(window.id), str(data.get("cwd") or ""))
            and (tm := self.windows.window_tm(window)) is not None
        ):
            self._bar_bridge.schedule_push(tm)

    def _visible_tab_windows(self, window: Any) -> list[Any]:
        tab = window.tabref()
        if tab is None:
            return [window]
        return [
            window,
            *(
                w
                for w in tab
                if w is not window
                and w.is_visible_in_layout
                and not self.hub.is_float_window(w)
            ),
        ]

    def on_focus_change(self, window: Any, data: dict[str, Any]) -> None:
        focused = bool(data.get("focused"))
        self.hub.sync_visible_floats_bg_opacity(self.windows.window_tm(window))
        if self.hub.is_remote_file_window(window):
            self._remote_file.on_remote_file_focus_change(window, focused)
            return
        if (
            self.hub.is_bar_window(window)
            or self.hub.is_toast_window(window)
            or self.hub.is_transfer_window(window)
            or self.hub.is_peek_window(window)
        ):
            return
        if self.hub.is_hub_window(window):
            if (
                focused
                and time.monotonic() - self._hub_bridge.last_push_at
                > _HUB_FOCUS_REFRESH_MIN_INTERVAL_SECONDS
            ):
                self._hub_bridge.push_hub_snapshot()
            return
        if not focused:
            # Clear `done` that arrived while this tab was already focused so it never
            # bounces back onto the Top Bar when the user switches away.
            cleared = False
            for win in self._visible_tab_windows(window):
                if _clear_done_program_status(win):
                    cleared = True
                    self._mark_pane_seen(self.windows.hc_id(win))
            if cleared and (tm := self.windows.window_tm(window)) is not None:
                self._bar_bridge.schedule_push(tm)
            return
        if not window.is_focused:
            return
        tm = self.windows.window_tm(window)
        if tm is not None and tm.active_window is not window:
            return
        # Clicking or focusing a pane behind a floating Hub or Peek dismisses it cleanly.
        os_wid = int(window.os_window_id)
        if self.hub_host.is_keeping_open or self.hub_host.restore_pinned(os_wid):
            return
        self.hub.hide_in_os_window(os_wid)
        key, hc_id = self.windows.ensure_bound(window)
        for win in self._visible_tab_windows(window):
            _clear_done_program_status(win)
            self._mark_pane_seen(hc_id if win is window else self.windows.hc_id(win))
        if key is not None or self.windows.tm_session_key(tm) is not None:
            self.windows.note_last_session_os_window(os_wid)
        if tm is not None:
            self.hub.ensure_bar_in_tm(tm)
            self._bar_bridge.schedule_push(tm)

    def on_tab_bar_dirty(self, window: Any, data: dict[str, Any]) -> None:
        tm = data.get("tab_manager") or self.windows.window_tm(window)
        if tm is not None:
            self.hub.ensure_bar_in_tm(tm)
            self.hub.sync_visible_floats_bg_opacity(tm)
            self._bar_bridge.schedule_push(tm)
        if self.windows.tm_session_key(tm) is not None:
            self._hub_bridge.sync_kitty_state()

    def on_set_user_var(self, window: Any, data: dict[str, Any]) -> None:
        key = str(data.get("key") or "")
        if key in (
            USER_VAR_HC_SESSION,
            USER_VAR_HC_ID,
        ) and not self.hub.is_float_window(window):
            sess_key, hc_id = self.windows.ensure_bound(window)
            if (tm := self.windows.window_tm(window)) is not None:
                self.hub.ensure_bar_in_tm(tm)
                with suppress(AttributeError, RuntimeError):
                    tm.mark_tab_bar_dirty()
                self._bar_bridge.schedule_push(tm)
                if sess_key is not None and hc_id:
                    self._recovery.save_if_changed(tm, key_hint=sess_key)
                    self._hub_bridge.sync_kitty_state()
            if sess_key is not None and getattr(window, "is_focused", False):
                self.windows.note_last_session_os_window(int(window.os_window_id))
                self._mark_pane_seen(hc_id)
            return
        is_hub = self.hub.is_hub_window(window)
        is_bar = self.hub.is_bar_window(window)
        is_toast = self.hub.is_toast_window(window)
        is_transfer = self.hub.is_transfer_window(window)
        is_remote_file = self.hub.is_remote_file_window(window)
        if key != USER_VAR_HC_ACTION or not (
            is_hub or is_bar or is_toast or is_transfer or is_remote_file
        ):
            return
        with suppress(AttributeError):
            window.user_vars.pop(USER_VAR_HC_ACTION, None)
        raw = data.get("value")
        if not isinstance(raw, str) or not raw:
            return
        try:
            payload = decode_hub_osc_value(raw)
        except (TypeError, ValueError) as exc:
            kind = (
                "bar"
                if is_bar
                else (
                    "toast"
                    if is_toast
                    else (
                        "transfer"
                        if is_transfer
                        else ("remote_file" if is_remote_file else "hub")
                    )
                )
            )
            log_kitty_error(f"herdr invalid {kind} OSC payload: {exc}")
            return
        if is_bar:
            self._bar_bridge.handle_osc(window, payload)
        elif is_toast:
            self._toast.handle_osc(window, payload)
        elif is_remote_file:
            self._remote_file.handle_remote_file_osc(window, payload)
        elif is_transfer:
            self._transfers.handle_transfer_osc(window, payload)
        else:
            self._hub_bridge.handle_hub_osc(window, payload)
        if payload.get("action") in (
            "ready",
            "toast_ready",
            "transfer_ready",
            "remote_file_ready",
        ):
            self.hub.sync_window_bg_opacity(window)

    def on_close(self, window: Any, data: dict[str, Any]) -> None:
        self.hub.forget_window_bg_opacity(int(window.id))
        if self.hub.is_bar_window(window):
            self._bar_bridge.discard_ready_wid(int(window.id))
            self.hub.note_bar_closed(int(window.os_window_id))
            return
        if self.hub.is_toast_window(window):
            self._toast.discard_ready_wid(int(window.id))
            self.hub.note_toast_closed(int(window.os_window_id))
            return
        if self.hub.is_remote_file_window(window):
            self._remote_file.on_remote_file_float_closed(int(window.id))
            return
        if self.hub.is_transfer_window(window):
            self._transfers.on_transfer_float_closed(int(window.id))
            return
        if self.hub.is_peek_window(window):
            self.hub.restore_hub_float_spec(int(window.os_window_id))
            return
        wid = int(window.id)
        self._transfers.on_target_window_closed(wid)
        self._remote_file.on_target_window_closed(wid)
        win_key, hc_id = self.windows.ensure_bound(window)
        self.windows.forget_window(wid)

        if self.hub.is_hub_window(window):
            self.hub_host.clear_pin(int(window.os_window_id))
            self._hub_bridge.discard_ready_wid(wid)
            return

        self.hub_host.on_window_closed(int(window.os_window_id), wid)

        tm = self.windows.window_tm(window)
        if tm is None or self.windows.is_detaching(tm):
            return

        key = win_key or self.windows.tm_session_key(tm)
        if key is None:
            return

        reason = data.get("reason")
        cause = data.get("cause")
        if reason in ("os_window", "quit"):
            self.windows.mark_detaching(tm)
            self.windows.forget_os_window(int(window.os_window_id))
            self._recovery.clear_session_recovery(key)
            try:
                self._recovery.save_snapshot_sync(tm, key)
            except RECOVERABLE_ERRORS as exc:
                log_kitty_error(f"herdr on_close save failed: {exc}")
            self._hub_bridge.sync_kitty_state()
            return

        if reason == "window" and hc_id:
            other_hc_windows = self.windows.has_surviving_hc_window(
                iter_tm_windows(tm), {wid}
            )
            if cause == "program_exit" and self._recovery.is_stream_loss(key, hc_id):
                # Preserve pre-drop layout untouched so recovery can reattach or reopen cleanly.
                self._recovery.record_stream_drop(
                    tm, key, hc_id, has_other_windows=other_hc_windows
                )
                self._hub_bridge.sync_kitty_state()
                return

            if cause == "closed":
                with suppress(*RECOVERABLE_ERRORS):
                    self.client.terminal_kill_async(
                        hc_id,
                        on_error=lambda exc: log_kitty_error(
                            f"herdr on_close kill failed for {hc_id}: {exc}"
                        ),
                    )
                self._recovery.discard_dropped_pane(key, hc_id)

            if other_hc_windows:
                self._recovery.save_if_changed(tm, key_hint=key, exclude_wids={wid})
                self._bar_bridge.schedule_push(tm)
            else:
                self.windows.forget_os_window(int(window.os_window_id))
                self._recovery.clear_session_recovery(key)
                try:
                    self._recovery.drop_snapshot_sync(key)
                except RECOVERABLE_ERRORS as exc:
                    log_kitty_error(
                        f"herdr on_close drop failed for {key.display}: {exc}"
                    )
            self._hub_bridge.sync_kitty_state()

    def on_quit(self, _window: Any, data: dict[str, Any]) -> None:
        if not data.get("confirmed"):
            return
        to_save: list[tuple[Any, SessionKey]] = []
        for tm in list(self.boss.all_tab_managers):
            if self.windows.is_detaching(tm):
                continue
            key = self.windows.tm_session_key(tm)
            if key is None:
                continue
            self.windows.mark_detaching(tm)
            to_save.append((tm, key))
        last_wid = self.windows.last_session_os_wid
        to_save.sort(key=lambda pair: 1 if int(pair[0].os_window_id) == last_wid else 0)
        base_ms = int(time.time() * 1000)
        for idx, (tm, key) in enumerate(to_save):
            with suppress(*RECOVERABLE_ERRORS):
                self._recovery.save_snapshot_sync(tm, key, updated_ms=base_ms + idx)
        self.shutdown()

    def shutdown(self) -> None:
        if self._shutting_down:
            return
        self._shutting_down = True
        self._remote_file.shutdown()
        self._drop.shutdown()
        self._transfers.shutdown()
        self._toast.shutdown()
        self.windows.shutdown()
        self._recovery.shutdown()
        self._bar_bridge.shutdown()
        self._hub_bridge.shutdown()
        self.transport.close()


def get_engine(boss: Any) -> HerdrEngine:
    engine = _engines.get(boss)
    if engine is None:
        engine = HerdrEngine(boss)
        _engines[boss] = engine
    return engine
