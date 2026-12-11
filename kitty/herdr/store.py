from __future__ import annotations

from .common import SessionKey, SessionSnapshot
from .rpc import HerdrClient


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

    def save_snapshot_notify(
        self,
        key: SessionKey,
        snapshot: SessionSnapshot,
        *,
        touch: bool = False,
    ) -> None:
        self.client.transport.notify(
            "store_save_snapshot",
            {
                "machine": key.machine,
                "name": key.name,
                "snapshot": snapshot,
                "touch": touch,
            },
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
