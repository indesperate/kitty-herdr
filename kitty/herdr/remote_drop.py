from __future__ import annotations

import socket
from contextlib import suppress
from typing import TYPE_CHECKING, Any, NamedTuple
from urllib.parse import unquote, urlparse

from .common import RECOVERABLE_ERRORS

if TYPE_CHECKING:
    from collections.abc import Callable

    from .rpc import HerdrClient
    from .windows import WindowRegistry


class DropEntry(NamedTuple):
    raw: str
    local_path: str | None


def _local_hostnames() -> frozenset[str]:
    names = {"localhost", "127.0.0.1", "::1"}
    with suppress(OSError):
        host = socket.gethostname().strip().lower()
        if host:
            names.add(host)
            short = host.split(".", 1)[0]
            if short:
                names.add(short)
    return frozenset(names)


def _extract_netloc_host(netloc: str) -> str:
    host_part = netloc.rsplit("@", 1)[-1]
    if host_part.startswith("["):
        return host_part[1:].partition("]")[0].lower()
    return host_part.partition(":")[0].lower()


def parse_drop_uri_list(
    raw: bytes,
    *,
    local_hostnames: frozenset[str] | None = None,
) -> list[DropEntry]:
    """Parse an RFC 2483 text/uri-list payload into drop entries."""
    hosts = _local_hostnames() if local_hostnames is None else local_hostnames
    entries: list[DropEntry] = []
    for line in raw.decode("utf-8", "replace").splitlines():
        if not line or line.startswith("#"):
            continue
        if line[:7].lower() != "file://":
            entries.append(DropEntry(raw=line, local_path=None))
            continue
        try:
            purl = urlparse(line, allow_fragments=False)
        except ValueError:
            entries.append(DropEntry(raw=line, local_path=None))
            continue
        path = unquote(purl.path)
        if not path:
            entries.append(DropEntry(raw=line, local_path=None))
            continue
        netloc_host = _extract_netloc_host(purl.netloc)
        if not netloc_host or netloc_host in hosts:
            entries.append(DropEntry(raw=path, local_path=path))
        else:
            entries.append(DropEntry(raw=path, local_path=None))
    return entries


def _paste_drop_paths(window: Any, paths: list[str]) -> None:
    if not paths or getattr(window, "destroyed", False):
        return
    window.paste_with_actions("\n".join(paths), from_drop=True, is_uri_list=True)


class RemoteDropController:
    """Uploads local files dropped onto remote herdr panes via `kitty-herdr daemon`."""

    def __init__(
        self,
        boss: Any,
        windows: WindowRegistry,
        client: HerdrClient,
        *,
        is_shutting_down: Callable[[], bool] | None = None,
    ) -> None:
        self._boss = boss
        self._windows = windows
        self._client = client
        self._is_shutting_down = is_shutting_down or (lambda: False)

    def _show_error(self, message: str) -> None:
        if message and not self._is_shutting_down():
            self._boss.show_error("herdr-core (drop)", message)

    def handle_drop(self, window: Any, drop: dict[str, bytes]) -> bool:
        """Intercept local file drops on remote herdr panes.

        Returns True when handled (including errors), or False to fall back to
        Kitty's default Window.on_drop without mutating `drop`.
        """
        key, hc_id = self._windows.ensure_bound(window)
        if key is None or key.machine is None or not hc_id:
            return False

        raw_uri_list = drop.get("text/uri-list", b"")
        if not raw_uri_list:
            return False

        entries = parse_drop_uri_list(raw_uri_list)
        local_paths = [e.local_path for e in entries if e.local_path is not None]
        if not local_paths:
            return False

        drop.pop("text/uri-list", None)

        def _on_reply(res: Any) -> None:
            raw = res.get("results") if isinstance(res, dict) else None
            raw_results: list[Any] = raw if isinstance(raw, list) else []
            pasted: list[str] = []
            errors: list[str] = []
            res_idx = 0
            for entry in entries:
                if entry.local_path is None:
                    pasted.append(entry.raw)
                    continue
                if res_idx >= len(raw_results):
                    continue
                outcome = raw_results[res_idx]
                res_idx += 1
                if not isinstance(outcome, dict):
                    errors.append(f"{entry.local_path}: invalid daemon response")
                    continue
                if remote_path := str(outcome.get("path") or ""):
                    pasted.append(remote_path)
                elif err := str(outcome.get("error") or ""):
                    errors.append(err)
                else:
                    errors.append(f"{entry.local_path}: herdr-core returned no path")
            while res_idx < len(raw_results):
                outcome = raw_results[res_idx]
                res_idx += 1
                if isinstance(outcome, dict) and (
                    err := str(outcome.get("error") or "")
                ):
                    errors.append(err)
            _paste_drop_paths(window, pasted)
            if errors:
                self._show_error("\n".join(errors))

        def _on_error(exc: Exception) -> None:
            self._show_error(str(exc))

        try:
            self._client.terminal_put_files_async(
                hc_id,
                local_paths,
                on_reply=_on_reply,
                on_error=_on_error,
            )
        except RECOVERABLE_ERRORS as exc:
            _on_error(exc)
        return True
