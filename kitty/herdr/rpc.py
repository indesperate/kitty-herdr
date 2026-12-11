from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import RECOVERABLE_ERRORS, listing_terms_by_addr, log_kitty_error
from .transport import DaemonTransport, HerdrRPCError, find_hc_binary

if TYPE_CHECKING:
    from collections.abc import Callable

__all__ = [
    "HcEventSubscriber",
    "HerdrClient",
    "HerdrRPCError",
    "find_hc_binary",
]

_MACHINE_ADD_TIMEOUT = 20.0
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

    def call(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        timeout: float | None = None,
    ) -> Any:
        eff_timeout = self.DEFAULT_TIMEOUT if timeout is None else timeout
        return self.transport.request_sync(
            "rpc",
            {"method": method, "params": {} if params is None else params},
            timeout=eff_timeout,
        )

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

    def _call_dict(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        res = self.call(method, params, timeout=timeout)
        return res if isinstance(res, dict) else {}

    def terminal_list(self) -> dict[str, Any]:
        return self._call_dict("terminal.list", {"all": True})

    def terminals_by_addr(self) -> dict[str, dict[str, Any]]:
        return listing_terms_by_addr(self.terminal_list())

    def terminal_get(
        self, terminal: str, *, timeout: float | None = None
    ) -> dict[str, Any]:
        return self._call_dict("terminal.get", {"terminal": terminal}, timeout=timeout)

    def terminal_label(self, terminal: str, labels: dict[str, str]) -> dict[str, Any]:
        return self._call_dict(
            "terminal.label", {"terminal": terminal, "labels": labels}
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

    def terminal_run(
        self,
        *,
        argv: list[str] | None = None,
        line: str | None = None,
        cwd: str | None = None,
        on: str | None = None,
        labels: dict[str, str] | None = None,
        size: tuple[int, int] | None = None,
        keep: bool = False,
        rm: bool = False,
    ) -> dict[str, Any]:
        return self._call_dict(
            "terminal.run",
            {
                "no_parent": True,
                "keep": keep,
                "rm": rm,
                "on": on,
                "argv": argv or [],
                "line": line,
                "cwd": cwd,
                "env": {},
                "labels": labels or {},
                "size": {"cols": size[0], "rows": size[1]} if size else None,
            },
        )

    def terminal_run_async(
        self,
        *,
        argv: list[str] | None = None,
        line: str | None = None,
        cwd: str | None = None,
        on: str | None = None,
        labels: dict[str, str] | None = None,
        size: tuple[int, int] | None = None,
        keep: bool = False,
        rm: bool = False,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        return self.call_async(
            "terminal.run",
            {
                "no_parent": True,
                "keep": keep,
                "rm": rm,
                "on": on,
                "argv": argv or [],
                "line": line,
                "cwd": cwd,
                "env": {},
                "labels": labels or {},
                "size": {"cols": size[0], "rows": size[1]} if size else None,
            },
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
        )

    def terminal_kill(self, terminal: str) -> None:
        self.transport.request_sync("terminal_kill", {"terminal": terminal})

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
        line: str | None = None,
        cwd: str | None = None,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "spawn_detached_tab",
            {
                "machine": machine,
                "name": name,
                "line": line,
                "cwd": cwd,
            },
            on_reply=on_reply,
            on_error=on_error,
        )

    def terminal_rm(self, terminal: str) -> None:
        self.transport.request_sync("terminal_rm", {"terminal": terminal})

    def machine_list(self, *, timeout: float | None = None) -> dict[str, Any]:
        return self._call_dict("machine.list", {}, timeout=timeout)

    def machine_add_async(
        self,
        target: str,
        *,
        name: str | None = None,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float = _MACHINE_ADD_TIMEOUT,
    ) -> int:
        params: dict[str, Any] = {"target": target}
        if name:
            params["name"] = name
        return self.call_async(
            "machine.add",
            params,
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
        )

    def machine_rename(self, machine: str, new_name: str) -> dict[str, Any]:
        return self._call_dict(
            "machine.rename", {"machine": machine, "new_name": new_name}
        )

    def machine_rename_async(
        self,
        machine: str,
        new_name: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.call_async(
            "machine.rename",
            {"machine": machine, "new_name": new_name},
            on_reply=on_reply,
            on_error=on_error,
        )

    def machine_rm(self, machine: str) -> dict[str, Any]:
        return self._call_dict("machine.rm", {"machine": machine})

    def machine_rm_async(
        self,
        machine: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.call_async(
            "machine.rm",
            {"machine": machine},
            on_reply=on_reply,
            on_error=on_error,
        )

    def build_hub_snapshot_async(
        self,
        open_sessions: list[str],
        win_by_hc_id: dict[str, dict[str, Any]],
        open_snaps: dict[str, Any],
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "build_hub_snapshot",
            {
                "open_sessions": open_sessions,
                "win_by_hc_id": win_by_hc_id,
                "open_snaps": open_snaps,
            },
            on_reply=on_reply,
            on_error=on_error,
        )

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

    def invalidate_detached_cache(
        self, machine: str | None = None, *, all_machines: bool = False
    ) -> None:
        self.transport.notify(
            "invalidate_detached_cache",
            {"machine": machine, "all": all_machines},
        )

    def set_pending_recovery(self, pending: bool) -> None:
        self.transport.notify("set_pending_recovery", {"pending": pending})


class HcEventSubscriber:
    """Dispatches high-level herdr-core events pushed by `kitty-herdr daemon`."""

    def __init__(
        self,
        client: HerdrClient,
        *,
        on_bell: Callable[[str], None] | None = None,
        on_restarted: Callable[[str], None] | None = None,
        on_resync: Callable[[], None] | None = None,
        on_ui_dirty: Callable[[bool], None] | None = None,
    ) -> None:
        self._client = client
        self._on_bell = on_bell
        self._on_restarted = on_restarted
        self._on_resync = on_resync
        self._on_ui_dirty = on_ui_dirty

    def session_for_addr(self, addr: str) -> str | None:
        with suppress(*RECOVERABLE_ERRORS):
            raw = self._client.event_state(addr).get("session")
            return str(raw) if raw else None
        return None

    def is_lost_or_restarted(self, addr: str) -> bool:
        with suppress(*RECOVERABLE_ERRORS):
            return bool(self._client.event_state(addr).get("lost_or_restarted"))
        return False

    def handle_message(self, msg: dict[str, Any]) -> None:
        ev = msg.get("event")
        if ev == "bell":
            if (addr := str(msg.get("addr") or "")) and self._on_bell is not None:
                self._on_bell(addr)
        elif ev == "restarted":
            if (addr := str(msg.get("addr") or "")) and self._on_restarted is not None:
                self._on_restarted(addr)
        elif ev == "resync":
            if self._on_resync is not None:
                self._on_resync()
        elif ev == "ui_dirty":
            if self._on_ui_dirty is not None:
                self._on_ui_dirty(bool(msg.get("bar")))
        elif ev == "log" and (text := str(msg.get("message") or "")):
            log_kitty_error(text)
