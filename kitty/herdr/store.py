from __future__ import annotations

from typing import TYPE_CHECKING, Any

from .common import SessionKey, SessionSnapshot
from .rpc import HerdrClient

if TYPE_CHECKING:
    from collections.abc import Callable


class WorkspaceStore:
    """Thin client delegating kitty-sessions CAS document operations to `kitty-herdr daemon`."""

    def __init__(self, client: HerdrClient | None = None) -> None:
        self.client = client or HerdrClient()

    def get_snapshot(self, key: SessionKey) -> SessionSnapshot | None:
        res = self.client.transport.request_sync(
            "store_get_snapshot",
            {"machine": key.machine, "name": key.name},
        )
        return res if isinstance(res, dict) else None  # type: ignore[return-value]

    def get_all_snapshots(self, *, on: str | None = None) -> dict[str, SessionSnapshot]:
        res = self.client.transport.request_sync(
            "store_get_all_snapshots",
            {"machine": on},
        )
        return res if isinstance(res, dict) else {}  # type: ignore[return-value]

    def save_snapshot(
        self,
        key: SessionKey,
        snapshot: SessionSnapshot,
        *,
        touch: bool = False,
        timeout: float | None = None,
    ) -> bool:
        return bool(
            self.client.transport.request_sync(
                "store_save_snapshot",
                {
                    "machine": key.machine,
                    "name": key.name,
                    "snapshot": snapshot,
                    "touch": touch,
                },
                timeout=timeout,
            )
        )

    def save_snapshot_async(
        self,
        key: SessionKey,
        snapshot: SessionSnapshot,
        *,
        touch: bool = False,
        on_done: Callable[[bool], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
    ) -> int:
        return self.client.transport.request_async(
            "store_save_snapshot",
            {
                "machine": key.machine,
                "name": key.name,
                "snapshot": snapshot,
                "touch": touch,
            },
            on_reply=(lambda res: on_done(bool(res))) if on_done is not None else None,
            on_error=on_error,
        )

    def drop_snapshot(self, key: SessionKey) -> None:
        self.client.transport.request_sync(
            "store_drop_snapshot",
            {"machine": key.machine, "name": key.name},
        )

    def rename(
        self,
        old_key: SessionKey,
        new_name: str,
        *,
        open_sessions: set[SessionKey] | None = None,
    ) -> SessionKey:
        res = self.client.transport.request_sync(
            "store_rename",
            {
                "machine": old_key.machine,
                "old_name": old_key.name,
                "new_name": new_name,
                "open_sessions": (
                    sorted(k.display for k in open_sessions) if open_sessions else []
                ),
            },
        )
        return SessionKey(old_key.machine, str(res))

    def delete(self, key: SessionKey) -> None:
        self.client.transport.request_sync(
            "store_delete",
            {"machine": key.machine, "name": key.name},
        )
