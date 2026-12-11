from __future__ import annotations

import os
import re
import socket
import tempfile
from contextlib import suppress
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any
from urllib.parse import unquote, urlparse

from .common import RECOVERABLE_ERRORS, cancel_kitty_timer, schedule_kitty_timer

if TYPE_CHECKING:
    from collections.abc import Callable

    from .common import SessionKey
    from .hub import HubWindowManager
    from .rpc import HerdrClient
    from .windows import WindowRegistry

_SLOW_UPLOAD_NOTICE_DELAY = 1.0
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


def validate_and_quote_local_paths(paths: list[str]) -> str | None:
    """Validate paths (reject empty or control chars) and POSIX-quote with trailing space."""
    if not paths:
        return None
    for path in paths:
        if not path or _has_control_char(path):
            return None
    return " ".join(_quote_posix_path(path) for path in paths) + " "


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


def _extract_drop_image(drop: dict[str, bytes]) -> tuple[str, bytes] | None:
    if png := drop.get("image/png"):
        return "image/png", png
    for mime, raw in drop.items():
        if raw and mime.strip().lower().startswith("image/"):
            return mime, raw
    return None


def _has_plain_text_mime(mimes: Any) -> bool:
    for m in mimes:
        low = str(m).strip().lower()
        if low == "text/plain" or low.startswith("text/plain;"):
            return True
    return False


@dataclass(slots=True)
class _UploadState:
    req_id: int
    os_wid: int
    target_wid: int
    label: str
    timer_id: int | None = None
    notice_shown: bool = False


class RemoteDropController:
    """Handles file/image drag-and-drop and clipboard paste for local and remote panes."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        client: HerdrClient,
        *,
        set_status_notice: Callable[[int, str], None],
        is_shutting_down: Callable[[], bool],
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._client = client
        self._set_status_notice = set_status_notice
        self._is_shutting_down = is_shutting_down
        self._uploads: dict[int, _UploadState] = {}
        self._orig_paste_from_clipboard: Callable[[], Any] | None = None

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
        if key is None:
            orig_on_drop(drop)
            return

        if (raw_uris := drop.get("text/uri-list")) and (
            paths := parse_uri_list_paths(raw_uris)
        ):
            self._handle_paths(window, key, hc_id, paths)
            return

        if key.machine is not None and hc_id:
            has_plain = _has_plain_text_mime(k for k, v in drop.items() if v)
            if not has_plain and (img := _extract_drop_image(drop)) is not None:
                img_mime, img_bytes = img
                self._upload_image_bytes(window, hc_id, img_bytes, img_mime)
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
        ):
            if orig is not None:
                orig()
            return

        key, hc_id = self._windows.ensure_bound(win)
        if key is None:
            if orig is not None:
                orig()
            return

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
        if "text/uri-list" in mime_map:
            raw_uris = b""
            with suppress(Exception):
                raw_uris = bytes(get_data(mime_map["text/uri-list"]) or b"")
            if paths := parse_uri_list_paths(raw_uris):
                self._handle_paths(win, key, hc_id, paths)
                return

        if key.machine is not None and hc_id:
            has_plain = _has_plain_text_mime(mime_map)
            if not has_plain and "image/png" in mime_map:
                raw_png = b""
                with suppress(Exception):
                    raw_png = bytes(get_data(mime_map["image/png"]) or b"")
                if raw_png:
                    self._upload_image_bytes(win, hc_id, raw_png, "image/png")
                    return

        if orig is not None:
            orig()

    def _handle_paths(
        self,
        window: Any,
        key: SessionKey,
        hc_id: str | None,
        paths: list[str],
    ) -> None:
        if key.machine is None:
            quoted = validate_and_quote_local_paths(paths)
            if quoted is None:
                self._windows.boss.show_error(
                    "herdr-core (file drop)",
                    "Refused path containing control characters.",
                )
                return
            _paste_quoted_text(window, quoted)
            return

        if not hc_id:
            self._windows.boss.show_error(
                "herdr-core (file drop)",
                "Remote pane is still connecting; try dropping again in a moment.",
            )
            return

        if validate_and_quote_local_paths(paths) is None:
            self._windows.boss.show_error(
                "herdr-core (file drop)",
                "Refused path containing control characters.",
            )
            return

        label = "↑ Sending file…" if len(paths) == 1 else "↑ Sending files…"
        self._start_remote_upload(
            window, hc_id, paths, unlink_after=False, label=label
        )

    def _upload_image_bytes(
        self, window: Any, hc_id: str, raw: bytes, mime: str
    ) -> None:
        try:
            tmp_path = _write_temp_image(raw, mime)
        except OSError as exc:
            self._windows.boss.show_error("herdr-core (file drop)", str(exc))
            return
        self._start_remote_upload(
            window, hc_id, [tmp_path], unlink_after=True, label="↑ Sending image…"
        )

    def _sync_os_window_notice(self, os_wid: int) -> None:
        active_label = ""
        for state in self._uploads.values():
            if state.os_wid == os_wid and state.notice_shown:
                active_label = state.label
                break
        self._set_status_notice(os_wid, active_label)

    def _start_remote_upload(
        self,
        window: Any,
        hc_id: str,
        paths: list[str],
        *,
        unlink_after: bool,
        label: str,
    ) -> None:
        os_wid = int(window.os_window_id)
        target_wid = int(window.id)
        state = _UploadState(
            req_id=0, os_wid=os_wid, target_wid=target_wid, label=label
        )
        finished = False

        def _finish() -> None:
            nonlocal finished
            if finished:
                return
            finished = True
            if state.req_id:
                self._uploads.pop(state.req_id, None)
            cancel_kitty_timer(state.timer_id)
            state.timer_id = None
            if state.notice_shown:
                state.notice_shown = False
                self._sync_os_window_notice(state.os_wid)

        def _on_slow_timer(_timer_id: int | None = None) -> None:
            state.timer_id = None
            if finished or self._is_shutting_down():
                return
            state.notice_shown = True
            self._sync_os_window_notice(state.os_wid)

        def _on_reply(res: Any) -> None:
            _finish()
            if self._is_shutting_down() or not isinstance(res, dict):
                return
            quoted = str(res.get("quoted") or "")
            if quoted:
                target_win = self._windows.boss.window_id_map.get(target_wid)
                if target_win is not None:
                    _paste_quoted_text(target_win, quoted)
            raw_refused = res.get("refused")
            if isinstance(raw_refused, list) and raw_refused:
                lines = [
                    f"{item.get('name', '?')}: {item.get('reason', 'refused')}"
                    for item in raw_refused
                    if isinstance(item, dict)
                ]
                if lines:
                    self._windows.boss.show_error(
                        "herdr-core (file drop)", "\n".join(lines)
                    )

        def _on_error(exc: Exception) -> None:
            _finish()
            if not self._is_shutting_down():
                self._windows.boss.show_error(
                    "herdr-core (file drop)", str(exc) or type(exc).__name__
                )

        try:
            req_id = self._client.put_files_async(
                hc_id,
                paths,
                unlink_after=unlink_after,
                on_reply=_on_reply,
                on_error=_on_error,
            )
        except (*RECOVERABLE_ERRORS, Exception) as exc:  # noqa: BLE001
            if unlink_after:
                for p in paths:
                    with suppress(OSError):
                        os.unlink(p)
            _on_error(exc)
            return

        if not finished:
            state.req_id = req_id
            self._uploads[req_id] = state
            state.timer_id = schedule_kitty_timer(
                _SLOW_UPLOAD_NOTICE_DELAY, _on_slow_timer
            )

    def shutdown(self) -> None:
        self._uninstall_clipboard_hook()
        for req_id, state in list(self._uploads.items()):
            cancel_kitty_timer(state.timer_id)
            state.timer_id = None
            self._client.transport.cancel(req_id)
        self._uploads.clear()
