from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import RECOVERABLE_ERRORS, log_kitty_error
from .transport import DaemonTransport, HerdrRPCError, find_hc_binary

if TYPE_CHECKING:
    from collections.abc import Callable

__all__ = [
    "HcEventSubscriber",
    "HerdrClient",
    "HerdrRPCError",
    "find_hc_binary",
]

_EVENT_STATE_TIMEOUT = 2.0


class HerdrClient:
    DEFAULT_TIMEOUT = 8.0
    REMOTE_CWD_TIMEOUT = 2.0

    def __init__(
        self,
        transport: DaemonTransport | None = None,
        *,
        env: dict[str, str] | None = None,
    ) -> None:
        self.transport = transport or DaemonTransport(env=env)

    def close(self) -> None:
        self.transport.close()

    def call_async(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = self.DEFAULT_TIMEOUT if timeout is None else timeout
        return self.transport.request_async(
            "rpc",
            {"method": method, "params": {} if params is None else params},
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def terminal_label_async(
        self,
        terminal: str,
        labels: dict[str, str],
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        return self.call_async(
            "terminal.label",
            {"terminal": terminal, "labels": labels},
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
        )

    @staticmethod
    def _terminal_run_payload(
        *,
        machine: str | None = None,
        name: str = "",
        session: str = "",
        argv: list[str] | None = None,
        fallback_argv: list[str] | None = None,
        cwd: str | None = None,
        size: tuple[int, int] | None = None,
        keep: bool = True,
        rm: bool = True,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "machine": machine,
            "name": name,
            "session": session,
            "argv": argv or [],
            "fallback_argv": fallback_argv or [],
            "cwd": cwd,
            "keep": keep,
            "rm": rm,
        }
        if size is not None:
            payload["cols"] = size[0]
            payload["rows"] = size[1]
        return payload

    def terminal_run(
        self,
        *,
        machine: str | None = None,
        name: str = "",
        session: str = "",
        argv: list[str] | None = None,
        fallback_argv: list[str] | None = None,
        cwd: str | None = None,
        size: tuple[int, int] | None = None,
        keep: bool = True,
        rm: bool = True,
    ) -> dict[str, Any]:
        res = self.transport.request_sync(
            "terminal_run",
            self._terminal_run_payload(
                machine=machine,
                name=name,
                session=session,
                argv=argv,
                fallback_argv=fallback_argv,
                cwd=cwd,
                size=size,
                keep=keep,
                rm=rm,
            ),
            timeout=self.DEFAULT_TIMEOUT,
        )
        return res if isinstance(res, dict) else {}

    def terminal_run_async(
        self,
        *,
        machine: str | None = None,
        name: str = "",
        session: str = "",
        argv: list[str] | None = None,
        fallback_argv: list[str] | None = None,
        cwd: str | None = None,
        size: tuple[int, int] | None = None,
        keep: bool = True,
        rm: bool = True,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = self.DEFAULT_TIMEOUT if timeout is None else timeout
        return self.transport.request_async(
            "terminal_run",
            self._terminal_run_payload(
                machine=machine,
                name=name,
                session=session,
                argv=argv,
                fallback_argv=fallback_argv,
                cwd=cwd,
                size=size,
                keep=keep,
                rm=rm,
            ),
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def plan_recovery_async(
        self,
        dropped_panes: dict[str, list[str]],
        dropped_sessions: list[str],
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "plan_recovery",
            {
                "dropped_panes": dropped_panes,
                "dropped_sessions": dropped_sessions,
            },
            on_reply=on_reply,
            on_error=on_error,
        )

    def terminal_kill_async(
        self,
        terminal: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "terminal_kill",
            {"terminal": terminal},
            on_reply=on_reply,
            on_error=on_error,
        )

    def terminal_kill_many_async(
        self,
        terminals: list[str],
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "terminal_kill_many",
            {"terminals": list(terminals)},
            on_reply=on_reply,
            on_error=on_error,
        )

    def create_session_async(
        self,
        machine: str | None,
        name: str,
        *,
        open_sessions: list[str] | None = None,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "create_session",
            {
                "machine": machine,
                "name": name,
                "open_sessions": open_sessions or [],
            },
            on_reply=on_reply,
            on_error=on_error,
        )

    def spawn_detached_tab_async(
        self,
        machine: str | None,
        name: str,
        *,
        cwd: str | None = None,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "spawn_detached_tab",
            {
                "machine": machine,
                "name": name,
                "cwd": cwd,
            },
            on_reply=on_reply,
            on_error=on_error,
        )

    def sync_kitty_windows(
        self,
        open_sessions: list[str],
        win_by_hc_id: dict[str, dict[str, Any]],
        open_snaps: dict[str, Any],
        *,
        hub_visible: bool,
        has_bars: bool,
        force_push: bool = False,
        shown: bool = False,
        view: str | None = None,
        target_wid: int | None = None,
    ) -> None:
        self.transport.notify(
            "sync_kitty_windows",
            {
                "open_sessions": open_sessions,
                "win_by_hc_id": win_by_hc_id,
                "open_snaps": open_snaps,
                "hub_visible": hub_visible,
                "has_bars": has_bars,
                "force_push": force_push,
                "shown": shown,
                "view": view,
                "target_wid": target_wid,
            },
        )

    def lookup_machine(
        self, name: str, *, timeout: float | None = None
    ) -> dict[str, Any] | None:
        eff_timeout = self.REMOTE_CWD_TIMEOUT if timeout is None else timeout
        res = self.transport.request_sync(
            "lookup_machine", {"name": name}, timeout=eff_timeout
        )
        return res if isinstance(res, dict) else None

    def terminal_info(
        self, addr: str, *, session: str = "", timeout: float | None = None
    ) -> dict[str, Any] | None:
        eff_timeout = self.REMOTE_CWD_TIMEOUT if timeout is None else timeout
        res = self.transport.request_sync(
            "terminal_info",
            {"addr": addr, "session": session},
            timeout=eff_timeout,
        )
        return res if isinstance(res, dict) else None

    def terminal_info_async(
        self,
        addr: str,
        *,
        session: str = "",
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = self.DEFAULT_TIMEOUT if timeout is None else timeout
        return self.transport.request_async(
            "terminal_info",
            {"addr": addr, "session": session},
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def is_stream_loss(
        self, machine: str | None, addr: str, *, timeout: float | None = None
    ) -> bool:
        eff_timeout = self.REMOTE_CWD_TIMEOUT if timeout is None else timeout
        res = self.transport.request_sync(
            "is_stream_loss",
            {"machine": machine, "addr": addr},
            timeout=eff_timeout,
        )
        return bool(res)

    def pick_new_session_key(
        self, machine: str | None, *, open_sessions: list[str] | None = None
    ) -> dict[str, Any]:
        res = self.transport.request_sync(
            "pick_new_session_key",
            {"machine": machine, "open_sessions": open_sessions or []},
            timeout=_EVENT_STATE_TIMEOUT,
        )
        return res if isinstance(res, dict) else {}

    def plan_host_replacement(
        self,
        closing_session: str | None,
        *,
        open_sessions: list[str] | None = None,
    ) -> str | None:
        res = self.transport.request_sync(
            "plan_host_replacement",
            {
                "session": closing_session or "",
                "open_sessions": open_sessions or [],
            },
        )
        if isinstance(res, dict) and (raw := res.get("session")):
            return str(raw)
        return None

    def plan_open_session(self, machine: str | None, name: str) -> dict[str, Any]:
        res = self.transport.request_sync(
            "plan_open_session",
            {"machine": machine, "name": name},
        )
        return res if isinstance(res, dict) else {}

    def plan_open_session_async(
        self,
        machine: str | None,
        name: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "plan_open_session",
            {"machine": machine, "name": name},
            on_reply=on_reply,
            on_error=on_error,
        )

    def claim_startup(self) -> dict[str, Any] | None:
        res = self.transport.request_sync("claim_startup", {})
        return res if isinstance(res, dict) else None

    def next_attention(self, exclude_addr: str = "") -> dict[str, Any] | None:
        res = self.transport.request_sync(
            "next_attention",
            {"addr": exclude_addr},
            timeout=_EVENT_STATE_TIMEOUT,
        )
        return res if isinstance(res, dict) else None

    def event_state(self, addr: str) -> dict[str, Any]:
        res = self.transport.request_sync(
            "event_state", {"addr": addr}, timeout=_EVENT_STATE_TIMEOUT
        )
        return res if isinstance(res, dict) else {}

    def mark_seen(self, addr: str) -> None:
        if addr:
            self.transport.notify("mark_seen", {"addr": addr})

    def put_files_async(
        self,
        addr: str,
        paths: list[str],
        *,
        unlink_after: bool = False,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = (
            max(125.0, 120.0 * max(1, len(paths)) + 5.0) if timeout is None else timeout
        )
        return self.transport.request_async(
            "put_files",
            {
                "addr": addr,
                "paths": list(paths),
                "unlink_after": bool(unlink_after),
            },
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def set_pending_recovery(self, pending: bool) -> None:
        self.transport.notify("set_pending_recovery", {"pending": pending})


class HcEventSubscriber:
    """Dispatches high-level herdr-core events pushed by `kitty-herdr daemon`."""

    def __init__(
        self,
        client: HerdrClient,
        *,
        on_attention: Callable[[dict[str, Any]], None] | None = None,
        on_restarted: Callable[[str], None] | None = None,
        on_resync: Callable[[], None] | None = None,
        on_ui_dirty: Callable[[bool], None] | None = None,
        on_hub_snapshot: Callable[
            [str, tuple[int, int, int, int], bool, str | None, int | None], None
        ]
        | None = None,
    ) -> None:
        self._client = client
        self._on_attention = on_attention
        self._on_restarted = on_restarted
        self._on_resync = on_resync
        self._on_ui_dirty = on_ui_dirty
        self._on_hub_snapshot = on_hub_snapshot

    def session_for_addr(self, addr: str) -> str | None:
        with suppress(*RECOVERABLE_ERRORS):
            raw = self._client.event_state(addr).get("session")
            return str(raw) if raw else None
        return None

    def handle_message(self, msg: dict[str, Any]) -> None:
        ev = msg.get("event")
        if ev == "attention":
            if str(msg.get("addr") or "") and self._on_attention is not None:
                self._on_attention(msg)
        elif ev == "restarted":
            if (addr := str(msg.get("addr") or "")) and self._on_restarted is not None:
                self._on_restarted(addr)
        elif ev == "resync":
            if self._on_resync is not None:
                self._on_resync()
        elif ev == "ui_dirty":
            if self._on_ui_dirty is not None:
                self._on_ui_dirty(bool(msg.get("bar")))
        elif ev == "hub_snapshot":
            if self._on_hub_snapshot is not None:
                snap_json = msg.get("snapshot_json")
                raw_counts = msg.get("counts") or (0, 0, 0, 0)
                if isinstance(snap_json, str) and snap_json:
                    counts = (
                        int(raw_counts[0]),
                        int(raw_counts[1]),
                        int(raw_counts[2]),
                        int(raw_counts[3]),
                    )
                    raw_view = msg.get("view")
                    raw_twid = msg.get("target_wid")
                    self._on_hub_snapshot(
                        snap_json,
                        counts,
                        bool(msg.get("shown")),
                        str(raw_view) if raw_view else None,
                        int(raw_twid) if raw_twid is not None else None,
                    )
        elif ev == "log" and (text := str(msg.get("message") or "")):
            log_kitty_error(text)
