from __future__ import annotations

import os
import re
import socket
import tempfile
from contextlib import suppress
from typing import TYPE_CHECKING, Any
from urllib.parse import unquote, urlparse

from .transfer_float import (
    DONE_CLOSE_DELAY,
    ERROR_CLOSE_DELAY,
    TransferFloatManager,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from .common import SessionKey
    from .hub import HubWindowManager
    from .rpc import HerdrClient
    from .windows import WindowRegistry

_SAFE_UNQUOTED_RE = re.compile(r"^[A-Za-z0-9/._+=:@%~,-]+$")
_IMAGE_MIME_SUFFIXES: dict[str, str] = {
    "image/png": ".png",
    "image/jpeg": ".jpg",
    "image/jpg": ".jpg",
    "image/webp": ".webp",
    "image/gif": ".gif",
    "image/bmp": ".bmp",
    "image/tiff": ".tiff",
    "image/svg+xml": ".svg",
}


def _local_hostnames() -> frozenset[str]:
    names = {"localhost", "127.0.0.1", "::1"}
    with suppress(OSError):
        host = socket.gethostname().strip().lower()
        if host:
            names.add(host)
            if short := host.split(".", 1)[0]:
                names.add(short)
    return frozenset(names)


def parse_uri_list_paths(raw: bytes) -> list[str]:
    """Parse RFC 2483 `text/uri-list` bytes and return local `file://` paths."""
    if not raw:
        return []
    local_hosts = _local_hostnames()
    paths: list[str] = []
    for raw_line in raw.decode("utf-8", "replace").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        try:
            purl = urlparse(line, allow_fragments=False)
        except ValueError:
            continue
        if purl.scheme.lower() != "file":
            continue
        host_part = (purl.netloc or "").rsplit("@", 1)[-1]
        if host_part.startswith("["):
            host = host_part[1:].partition("]")[0].lower()
        else:
            host = host_part.partition(":")[0].lower()
        if host and host not in local_hosts:
            continue
        path = unquote(purl.path)
        if path:
            paths.append(path)
    return paths


def _has_control_char(text: str) -> bool:
    return any(ord(ch) < 0x20 or 0x7F <= ord(ch) <= 0x9F for ch in text)


def _quote_posix_path(path: str) -> str:
    if _SAFE_UNQUOTED_RE.match(path):
        return path
    return "'" + path.replace("'", "'\\''") + "'"


def quote_paste_paths(paths: list[str]) -> str | None:
    """Quote paths for a local or remote shell, with a trailing space, never a newline."""
    if not paths or any(
        not isinstance(path, str) or not path or _has_control_char(path) for path in paths
    ):
        return None
    return " ".join(_quote_posix_path(path) for path in paths) + " "


def _unlink_paths(paths: list[str]) -> None:
    for path in paths:
        with suppress(OSError):
            os.unlink(path)


def _image_suffix_for_mime(mime: str) -> str:
    base = mime.split(";", 1)[0].strip().lower()
    if suffix := _IMAGE_MIME_SUFFIXES.get(base):
        return suffix
    if base.startswith("image/"):
        sub = re.sub(r"[^a-z0-9]", "", base.partition("/")[2])
        if sub:
            return f".{sub[:8]}"
    return ".png"


def _write_temp_image(raw: bytes, mime: str) -> str:
    suffix = _image_suffix_for_mime(mime)
    with tempfile.NamedTemporaryFile(
        prefix="herdr-drop-", suffix=suffix, delete=False
    ) as fh:
        fh.write(raw)
        return fh.name


def _paste_quoted_text(window: Any, quoted: str) -> None:
    if window is None or not quoted or getattr(window, "destroyed", False):
        return
    # Kitty's `Window.paste_text` delegates to C `Screen.paste(bytes)`, which
    # automatically wraps in bracketed paste when `in_bracketed_paste_mode` is set.
    paste_text = getattr(window, "paste_text", None)
    if callable(paste_text):
        paste_text(quoted)
        return
    data = quoted.encode("utf-8")
    screen = getattr(window, "screen", None)
    screen_paste = getattr(screen, "paste", None) if screen is not None else None
    if callable(screen_paste):
        screen_paste(data)
        return
    in_bp = bool(getattr(screen, "in_bracketed_paste_mode", False))
    wire = b"\x1b[200~" + data + b"\x1b[201~" if in_bp else data
    paste_bytes = getattr(window, "paste_bytes", None)
    if callable(paste_bytes):
        paste_bytes(wire)
        return
    write_to_child = getattr(window, "write_to_child", None)
    if callable(write_to_child):
        write_to_child(wire)


def _extract_image(
    mimes: dict[str, str], read_mime: Callable[[str], Any]
) -> tuple[str, bytes] | None:
    ordered = ["image/png"] if "image/png" in mimes else []
    ordered.extend(m for m in mimes if m.startswith("image/") and m != "image/png")
    for low in ordered:
        raw = b""
        with suppress(Exception):
            raw = bytes(read_mime(mimes[low]) or b"")
        if raw:
            return low, raw
    return None


def _has_plain_text_mime(mimes: Any) -> bool:
    for m in mimes:
        low = str(m).strip().lower()
        if low == "text/plain" or low.startswith("text/plain;"):
            return True
    return False


def _initial_label(paths: list[str], label: str | None) -> str:
    if label:
        return label
    if not paths:
        return "transfer"
    first = os.path.basename(paths[0].rstrip("/")) or paths[0]
    if len(paths) == 1:
        return first
    return f"{first} +{len(paths) - 1}"


class RemoteDropController:
    """Handles file/folder/image drag-and-drop and clipboard paste for local and remote panes."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        client: HerdrClient,
        *,
        transfers: TransferFloatManager | None = None,
        is_shutting_down: Callable[[], bool] = lambda: False,
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._client = client
        self._is_shutting_down = is_shutting_down
        self._transfers = transfers or TransferFloatManager(
            windows, hub, client, is_shutting_down=is_shutting_down
        )
        self._orig_paste_from_clipboard: Callable[[], Any] | None = None

    @property
    def transfers(self) -> TransferFloatManager:
        return self._transfers

    def install_clipboard_hook(self) -> None:
        if self._orig_paste_from_clipboard is not None:
            return
        boss = self._windows.boss
        orig = getattr(boss, "paste_from_clipboard", None)
        if not callable(orig):
            return
        self._orig_paste_from_clipboard = orig
        boss.paste_from_clipboard = self._paste_from_clipboard

    def _uninstall_clipboard_hook(self) -> None:
        if self._orig_paste_from_clipboard is not None:
            self._windows.boss.paste_from_clipboard = self._orig_paste_from_clipboard
            self._orig_paste_from_clipboard = None

    def _try_consume_mime_transfer(
        self,
        window: Any,
        key: SessionKey | None,
        hc_id: str | None,
        mime_map: dict[str, str],
        read_mime: Callable[[str], Any],
    ) -> bool:
        if "text/uri-list" in mime_map:
            raw_uris = b""
            with suppress(Exception):
                raw_uris = bytes(read_mime(mime_map["text/uri-list"]) or b"")
            if paths := parse_uri_list_paths(raw_uris):
                self._handle_paths(window, key, hc_id, paths)
                return True
        if not _has_plain_text_mime(mime_map) and (
            img := _extract_image(mime_map, read_mime)
        ) is not None:
            self._handle_image_bytes(window, key, hc_id, img[1], img[0])
            return True
        return False

    def handle_window_drop(
        self,
        window: Any,
        drop: dict[str, bytes],
        orig_on_drop: Callable[[dict[str, bytes]], None],
    ) -> None:
        if self._is_shutting_down() or self._hub.is_float_window(window):
            orig_on_drop(drop)
            return
        key, hc_id = self._windows.ensure_bound(window)
        mime_map = {str(k).strip().lower(): k for k, v in drop.items() if k and v}
        if self._try_consume_mime_transfer(
            window, key, hc_id, mime_map, drop.__getitem__
        ):
            return
        orig_on_drop(drop)

    def _paste_from_clipboard(self) -> None:
        orig = self._orig_paste_from_clipboard
        if self._is_shutting_down():
            if orig is not None:
                orig()
            return
        boss = self._windows.boss
        win = getattr(boss, "window_for_dispatch", None) or getattr(
            boss, "active_window", None
        )
        if (
            win is None
            or getattr(win, "destroyed", False)
            or self._hub.is_float_window(win)
            or bool(getattr(getattr(win, "screen", None), "paste_events", False))
        ):
            if orig is not None:
                orig()
            return

        key, hc_id = self._windows.ensure_bound(win)
        clipboard = getattr(boss, "clipboard", None)
        get_mimes = getattr(clipboard, "get_available_mime_types_for_paste", None)
        get_data = getattr(clipboard, "get_mime_data", None)
        if not callable(get_mimes) or not callable(get_data):
            if orig is not None:
                orig()
            return

        try:
            mimes = tuple(get_mimes() or ())
        except Exception:  # noqa: BLE001 — fall back to Kitty default paste
            if orig is not None:
                orig()
            return

        mime_map = {str(m).strip().lower(): str(m) for m in mimes if m}
        if self._try_consume_mime_transfer(win, key, hc_id, mime_map, get_data):
            return

        if orig is not None:
            orig()

    def _register_atexit_unlink(self, paths: list[str]) -> None:
        atexit_mgr = getattr(self._windows.boss, "atexit", None)
        unlink_fn = getattr(atexit_mgr, "unlink", None)
        if callable(unlink_fn):
            for path in paths:
                with suppress(Exception):
                    unlink_fn(path)

    def _handle_paths(
        self,
        window: Any,
        key: SessionKey | None,
        hc_id: str | None,
        paths: list[str],
        *,
        unlink_after: bool = False,
        stage_only: bool = False,
        label: str | None = None,
    ) -> None:
        if key is None or key.machine is None:
            if quoted := quote_paste_paths(paths):
                if unlink_after:
                    self._register_atexit_unlink(paths)
                _paste_quoted_text(window, quoted)
                return
            error = "Refused path containing control characters."
        elif not hc_id:
            error = "Remote pane is still connecting; try dropping again in a moment."
        else:
            remote_cwd: str | None = None
            if not stage_only and not unlink_after:
                with suppress(Exception):
                    raw_cwd = self._windows.resolve_cwd(
                        window, target_machine=key.machine
                    )
                    if isinstance(raw_cwd, str) and raw_cwd.startswith("/"):
                        remote_cwd = raw_cwd
            self._start_remote_upload(
                window,
                hc_id,
                paths,
                cwd=remote_cwd,
                unlink_after=unlink_after,
                stage_only=stage_only,
                label=_initial_label(paths, label),
            )
            return

        if unlink_after:
            _unlink_paths(paths)
        self._windows.boss.show_error("herdr-core (file drop)", error)

    def _handle_image_bytes(
        self,
        window: Any,
        key: SessionKey | None,
        hc_id: str | None,
        raw: bytes,
        mime: str,
    ) -> None:
        try:
            tmp_path = _write_temp_image(raw, mime)
        except OSError as exc:
            self._windows.boss.show_error("herdr-core (file drop)", str(exc))
            return
        self._handle_paths(
            window,
            key,
            hc_id,
            [tmp_path],
            unlink_after=True,
            stage_only=True,
            label=f"image{_image_suffix_for_mime(mime)}",
        )

    # --- Upload start & callbacks ---

    def _start_remote_upload(
        self,
        window: Any,
        hc_id: str,
        paths: list[str],
        *,
        cwd: str | None,
        unlink_after: bool,
        stage_only: bool,
        label: str,
    ) -> None:
        target_wid = int(window.id)
        ephemeral = stage_only or unlink_after
        state = self._transfers.create_state(
            target_wid=target_wid,
            label=label,
            phase="uploading",
            dest=cwd or "",
            files_total=len(paths),
            ephemeral=ephemeral,
        )
        finished = False

        def _on_reply(res: Any) -> None:
            nonlocal finished
            if finished:
                return
            finished = True
            if state.cancelled or self._is_shutting_down():
                return
            if not isinstance(res, dict):
                self._transfers.cleanup(state.req_id, close_float=True)
                return

            uploaded = res.get("paths")
            pasted_paths: list[str] = (
                [p for p in uploaded if isinstance(p, str)]
                if isinstance(uploaded, list)
                else []
            )
            if pasted_paths and (quoted := quote_paste_paths(pasted_paths)):
                target_win = self._windows.boss.window_id_map.get(target_wid)
                if target_win is not None:
                    _paste_quoted_text(target_win, quoted)

            raw_refused = res.get("refused")
            refused_lines = [
                f"{item.get('name', '?')}: {item.get('reason', 'refused')}"
                for item in (raw_refused if isinstance(raw_refused, list) else [])
                if isinstance(item, dict)
            ]
            if refused_lines:
                err_msg = "; ".join(refused_lines)
                shown = self._transfers.settle(
                    state,
                    phase="error",
                    message=err_msg,
                    delay=ERROR_CLOSE_DELAY,
                    open_if_hidden=True,
                )
                if not shown:
                    self._windows.boss.show_error(
                        "herdr-core (file drop)", "\n".join(refused_lines)
                    )
                return

            if pasted_paths:
                done_msg = (
                    pasted_paths[0]
                    if len(pasted_paths) == 1
                    else f"{len(pasted_paths)} items pasted"
                )
                self._transfers.settle(
                    state,
                    phase="done",
                    message=done_msg,
                    delay=DONE_CLOSE_DELAY,
                    open_if_hidden=False,
                )
            else:
                self._transfers.cleanup(state.req_id, close_float=True)

        def _on_error(exc: Exception) -> None:
            nonlocal finished
            if finished:
                return
            finished = True
            if state.cancelled or self._is_shutting_down():
                return
            err_msg = str(exc) or type(exc).__name__
            shown = self._transfers.settle(
                state,
                phase="error",
                message=err_msg,
                delay=ERROR_CLOSE_DELAY,
                open_if_hidden=True,
            )
            if not shown:
                self._windows.boss.show_error("herdr-core (file drop)", err_msg)

        try:
            req_id = self._client.put_files_async(
                hc_id,
                paths,
                cwd=cwd,
                unlink_after=unlink_after,
                stage_only=stage_only,
                on_reply=_on_reply,
                on_error=_on_error,
            )
        except Exception as exc:  # noqa: BLE001
            if unlink_after:
                _unlink_paths(paths)
            _on_error(exc)
            return

        if not finished:
            self._transfers.register(state, req_id, open_immediately=False)

    def shutdown(self) -> None:
        self._uninstall_clipboard_hook()
