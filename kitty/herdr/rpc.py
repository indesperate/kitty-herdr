from __future__ import annotations

from contextlib import suppress
from typing import TYPE_CHECKING, Any, TypedDict, Unpack

from .common import (
    RECOVERABLE_ERRORS,
    SessionKey,
    SessionSnapshot,
    log_kitty_error,
)
from .transport import DaemonTransport, HerdrRPCError

if TYPE_CHECKING:
    from collections.abc import Callable

__all__ = [
    "HcEventSubscriber",
    "HerdrClient",
    "HerdrRPCError",
]

_EVENT_STATE_TIMEOUT = 2.0


class TerminalRunOptions(TypedDict, total=False):
    machine: str | None
    name: str
    session: str
    argv: list[str] | None
    fallback_argv: list[str] | None
    cwd: str | None
    size: tuple[int, int] | None
    keep: bool
    rm: bool


def _terminal_run_payload(options: TerminalRunOptions) -> dict[str, Any]:
    # Omit unset options so both launch paths use the daemon's defaults.
    payload = {k: v for k, v in options.items() if k != "size" and v is not None}
    if (size := options.get("size")) is not None:
        payload["cols"], payload["rows"] = size
    return payload


def _snapshot_payload(
    key: SessionKey, snapshot: SessionSnapshot, touch: bool
) -> dict[str, Any]:
    return {**key._asdict(), "snapshot": snapshot, "touch": touch}


class HerdrClient:
    REMOTE_CWD_TIMEOUT = 2.0

    def __init__(self, transport: DaemonTransport | None = None) -> None:
        self.transport = transport or DaemonTransport()

    def set_terminal_session_async(
        self,
        terminal: str,
        name: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "set_terminal_session",
            {"terminal": terminal, "name": name},
            on_reply=on_reply,
            on_error=on_error,
        )

    def terminal_run(self, **options: Unpack[TerminalRunOptions]) -> dict[str, Any]:
        res = self.transport.request_sync(
            "terminal_run", _terminal_run_payload(options)
        )
        return res if isinstance(res, dict) else {}

    def terminal_run_async(
        self,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
        **options: Unpack[TerminalRunOptions],
    ) -> int:
        return self.transport.request_async(
            "terminal_run",
            _terminal_run_payload(options),
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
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

    def save_snapshot(
        self,
        key: SessionKey,
        snapshot: SessionSnapshot,
        *,
        touch: bool = False,
        timeout: float | None = None,
    ) -> bool:
        return bool(
            self.transport.request_sync(
                "store_save_snapshot",
                _snapshot_payload(key, snapshot, touch),
                timeout=timeout,
            )
        )

    def save_snapshot_notify(
        self,
        key: SessionKey,
        snapshot: SessionSnapshot,
        *,
        touch: bool = False,
    ) -> None:
        self.transport.notify(
            "store_save_snapshot", _snapshot_payload(key, snapshot, touch)
        )

    def drop_snapshot(self, key: SessionKey) -> None:
        self.transport.request_sync("store_drop_snapshot", key._asdict())

    def drop_snapshot_notify(self, key: SessionKey) -> None:
        self.transport.notify("store_drop_snapshot", key._asdict())

    def rename_session_async(
        self,
        old_key: SessionKey,
        new_name: str,
        *,
        open_sessions: set[SessionKey] | None = None,
        on_reply: Callable[[SessionKey], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        def _wrap(res: Any) -> None:
            if on_reply is not None:
                on_reply(SessionKey(old_key.machine, str(res)))

        return self.transport.request_async(
            "store_rename",
            {
                "machine": old_key.machine,
                "old_name": old_key.name,
                "new_name": new_name,
                "open_sessions": (
                    sorted(k.display for k in open_sessions) if open_sessions else []
                ),
            },
            on_reply=_wrap,
            on_error=on_error,
        )

    def delete_session_async(
        self,
        key: SessionKey,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "store_delete",
            key._asdict(),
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
        return self.transport.request_async(
            "terminal_info",
            {"addr": addr, "session": session},
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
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
        cwd: str | None = None,
        unlink_after: bool = False,
        stage_only: bool = False,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = 3600.0 if timeout is None else timeout
        payload: dict[str, Any] = {
            "addr": addr,
            "paths": list(paths),
            "unlink_after": bool(unlink_after),
            "stage_only": bool(stage_only),
        }
        if cwd:
            payload["cwd"] = cwd
        return self.transport.request_async(
            "put_files",
            payload,
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def stat_remote_async(
        self,
        machine: str,
        path: str,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float = 12.0,
    ) -> int:
        return self.transport.request_async(
            "stat_remote",
            {"machine": machine, "path": path},
            on_reply=on_reply,
            on_error=on_error,
            timeout=timeout,
        )

    def get_file_async(
        self,
        machine: str,
        path: str,
        *,
        dest: str = "",
        open_temp: bool = False,
        expected_kind: str | None = None,
        expected_size: int | None = None,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        eff_timeout = 3600.0 if timeout is None else timeout
        payload: dict[str, Any] = {
            "machine": machine,
            "path": path,
            "dest": dest,
            "open_temp": bool(open_temp),
        }
        if expected_kind:
            payload["expected_kind"] = expected_kind
        if expected_size is not None:
            payload["expected_size"] = int(expected_size)
        return self.transport.request_async(
            "get_file",
            payload,
            on_reply=on_reply,
            on_error=on_error,
            timeout=eff_timeout,
        )

    def set_pending_recovery(self, pending: bool) -> None:
        self.transport.notify("set_pending_recovery", {"pending": pending})

    def set_session_hidden_async(
        self,
        machine: str | None,
        name: str,
        hidden: bool,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "set_session_hidden",
            {"machine": machine, "name": name, "hidden": bool(hidden)},
            on_reply=on_reply,
            on_error=on_error,
        )

    def set_show_hidden_async(
        self,
        show_hidden: bool,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.transport.request_async(
            "set_show_hidden",
            {"show_hidden": bool(show_hidden)},
            on_reply=on_reply,
            on_error=on_error,
        )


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
        on_hub_snapshot: Callable[[str, bool, str | None, int | None], None]
        | None = None,
        on_bar_meta: Callable[
            [tuple[int, int, int, int], dict[str, tuple[str, str, str]] | None], None
        ]
        | None = None,
        on_transfer_progress: Callable[[dict[str, Any]], None] | None = None,
    ) -> None:
        self._client = client
        self._on_attention = on_attention
        self._on_restarted = on_restarted
        self._on_resync = on_resync
        self._on_ui_dirty = on_ui_dirty
        self._on_hub_snapshot = on_hub_snapshot
        self._on_bar_meta = on_bar_meta
        self._on_transfer_progress = on_transfer_progress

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
        elif ev == "transfer_progress":
            if self._on_transfer_progress is not None:
                self._on_transfer_progress(msg)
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
            raw_counts = msg.get("counts")
            counts = (
                (
                    int(raw_counts[0]),
                    int(raw_counts[1]),
                    int(raw_counts[2]),
                    int(raw_counts[3]),
                )
                if isinstance(raw_counts, (list, tuple)) and len(raw_counts) >= 4
                else (0, 0, 0, 0)
            )
            if self._on_bar_meta is not None:
                parsed_meta: dict[str, tuple[str, str, str]] | None = None
                if isinstance(raw_meta := msg.get("pane_meta"), dict):
                    parsed_meta = {
                        str(k): (str(v[0]), str(v[1]), str(v[2]))
                        for k, v in raw_meta.items()
                        if k and isinstance(v, list) and len(v) == 3
                    }
                self._on_bar_meta(counts, parsed_meta)
            if self._on_hub_snapshot is not None:
                snap_json = msg.get("snapshot_json")
                if isinstance(snap_json, str) and snap_json:
                    raw_view = msg.get("view")
                    raw_twid = msg.get("target_wid")
                    self._on_hub_snapshot(
                        snap_json,
                        bool(msg.get("shown")),
                        str(raw_view) if raw_view else None,
                        int(raw_twid) if raw_twid is not None else None,
                    )
        elif ev == "log" and (text := str(msg.get("message") or "")):
            log_kitty_error(text)
