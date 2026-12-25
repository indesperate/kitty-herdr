from __future__ import annotations

import importlib
import os
import posixpath
from contextlib import suppress
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, NamedTuple
from urllib.parse import unquote, urlparse

from .common import (
    HOME,
    RECOVERABLE_ERRORS,
    cancel_kitty_timer,
    encode_remote_file_dcs,
    encode_transfer_dcs,
    kitty_fdt,
    schedule_kitty_timer,
)
from .rpc import HerdrClient

if TYPE_CHECKING:
    from collections.abc import Callable

    from .hub import HubWindowManager
    from .windows import WindowRegistry

_QUIET_OPEN_BYTES = 1024 * 1024  # 1 MiB
_QUIET_OPEN_DELAY = 0.5
_DONE_CLOSE_DELAY = 1.2
_CANCELLED_CLOSE_DELAY = 1.0
_ERROR_CLOSE_DELAY = 4.0


class MachineInfo(NamedTuple):
    name: str
    target: str
    host: str
    via: bool = False
    network: bool = False


def _allow_hyperlinks() -> bool:
    with suppress(ImportError, RuntimeError, AttributeError):
        return bool(kitty_fdt().get_options().allow_hyperlinks)
    return True


def parse_machine_info(raw: Any) -> MachineInfo | None:
    if not isinstance(raw, dict):
        return None
    name = str(raw.get("name") or "").strip()
    if not name:
        return None
    return MachineInfo(
        name=name,
        target=str(raw.get("target") or "").strip(),
        host=str(raw.get("host") or "").strip(),
        via=bool(raw.get("via", False)),
        network=bool(raw.get("network", False)),
    )


def _parse_file_url(url: str, *, hyperlink_id: int) -> tuple[str, str] | None:
    """Return (netloc, unquoted_path) if url is a file URL eligible for remote download."""
    try:
        purl = urlparse(url)
    except ValueError:
        return None
    scheme = purl.scheme.lower()
    if hyperlink_id:
        if scheme not in ("", "file"):
            return None
        if scheme == "" and not purl.netloc and not purl.path.startswith("/"):
            return None
    elif scheme != "file":
        return None
    path = unquote(purl.path)
    if not path:
        return None
    return purl.netloc, path


def resolve_remote_file_target(
    netloc: str,
    path: str,
    *,
    machine_host: str,
    machine_name: str,
    remote_cwd: str | None = None,
) -> tuple[str, str] | None:
    """Resolve (hostname, remote_path) for a clicked file:// link in a remote herdr pane."""
    if not path:
        return None
    if path.startswith("/"):
        remote_path = path
    elif remote_cwd and remote_cwd.startswith("/"):
        remote_path = posixpath.normpath(posixpath.join(remote_cwd, path))
    else:
        return None

    host_part = netloc.rsplit("@", 1)[-1]
    if host_part.startswith("["):
        netloc_host = host_part[1:].partition("]")[0]
    else:
        netloc_host = host_part.partition(":")[0]
    if not netloc_host or netloc_host.lower() == "localhost":
        hostname = machine_host or machine_name
    else:
        hostname = netloc_host
    return hostname, remote_path


def _remote_basename(remote_path: str) -> str:
    clean = remote_path.rstrip("/")
    return posixpath.basename(clean) if clean else ""


def _capture_anchor_cell(window: Any) -> tuple[int, int] | None:
    getter = getattr(window, "current_mouse_position", None)
    if not callable(getter):
        return None
    with suppress(Exception):
        pos = getter()
        if isinstance(pos, dict) and "cell_x" in pos and "cell_y" in pos:
            return int(pos["cell_x"]), int(pos["cell_y"])
    return None


def _download_dir_store_path() -> str:
    xdg_cache = (os.environ.get("XDG_CACHE_HOME") or "").strip()
    cache_root = os.path.expanduser(xdg_cache) if xdg_cache else os.path.join(HOME, ".cache")
    return os.path.join(cache_root, "kitty-herdr", "download-dir.txt")


def load_default_save_dir() -> str:
    with suppress(OSError):
        with open(_download_dir_store_path(), encoding="utf-8") as fh:
            saved = fh.read().strip()
        if saved and os.path.isdir(os.path.expanduser(saved)):
            return os.path.expanduser(saved)
    downloads = os.path.join(HOME, "Downloads")
    if os.path.isdir(downloads):
        return downloads
    return HOME


def save_last_download_dir(dest: str, *, is_dir: bool = False) -> None:
    clean = dest.strip()
    expanded = os.path.expanduser(clean)
    if not expanded:
        return
    if clean.endswith("/") or (not is_dir and os.path.isdir(expanded)):
        target_dir = os.path.abspath(expanded)
    else:
        target_dir = os.path.dirname(os.path.abspath(expanded))
    if not target_dir:
        return
    store = _download_dir_store_path()
    with suppress(OSError):
        os.makedirs(os.path.dirname(store), exist_ok=True)
        with open(store, "w", encoding="utf-8") as fh:
            fh.write(target_dir)


def open_local_file(boss: Any, local_path: str, temp_dir: str | None = None) -> None:
    if temp_dir:
        atexit_mgr = getattr(boss, "atexit", None)
        rmtree = getattr(atexit_mgr, "rmtree", None)
        if callable(rmtree):
            with suppress(Exception):
                rmtree(temp_dir)
    try:
        utils_mod = importlib.import_module("kitty.utils")
        opts = kitty_fdt().get_options()
        cmd = utils_mod.command_for_open(opts.open_url_with)
        utils_mod.open_cmd(cmd, local_path)
        return
    except (ImportError, AttributeError, RuntimeError):
        pass
    opener = getattr(boss, "open_url", None)
    if callable(opener):
        opener(local_path)


@dataclass
class _PromptState:
    prompt_id: int
    target_wid: int
    machine: str
    hostname: str
    remote_path: str
    name: str
    anchor_cell: tuple[int, int] | None
    float_wid: int | None = None
    float_ready: bool = False
    ever_focused: bool = False
    probe_req_id: int | None = None
    kind: str = "probing"
    size: int = 0
    route: str = ""
    can_download: bool = False
    payload: dict[str, Any] = field(default_factory=dict)


@dataclass
class _DownloadState:
    req_id: int
    target_wid: int
    label: str
    open_temp: bool
    anchor_cell: tuple[int, int] | None
    float_wid: int | None = None
    float_launched: bool = False
    float_ready: bool = False
    quiet_timer_id: int | None = None
    close_timer_id: int | None = None
    settled: bool = False
    cancelled: bool = False
    payload: dict[str, Any] = field(default_factory=dict)


class RemoteFileController:
    """Replaces Kitty's native remote_file kitten with Catppuccin glass action/prompt & progress floats."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        client: HerdrClient,
        *,
        is_shutting_down: Callable[[], bool] = lambda: False,
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._client = client
        self._is_shutting_down = is_shutting_down
        self._prompt_seq = 0
        self._prompts: dict[int, _PromptState] = {}
        self._prompt_float_wid_to_id: dict[int, int] = {}
        self._downloads: dict[int, _DownloadState] = {}
        self._download_float_wid_to_req: dict[int, int] = {}

    def _lookup_machine(self, machine_name: str) -> MachineInfo | None:
        raw = self._client.lookup_machine(
            machine_name, timeout=HerdrClient.REMOTE_CWD_TIMEOUT
        )
        return parse_machine_info(raw)

    def _write_dcs(self, wid: int, raw: bytes) -> bool:
        cm = getattr(self._windows.boss, "child_monitor", None)
        needs_write = getattr(cm, "needs_write", None)
        if not callable(needs_write):
            return False
        return bool(needs_write(wid, raw))

    def _push_prompt_payload(self, prompt: _PromptState) -> None:
        if prompt.float_wid is None or not prompt.float_ready or not prompt.payload:
            return
        if not self._write_dcs(prompt.float_wid, encode_remote_file_dcs(prompt.payload)):
            prompt.float_ready = False

    def _push_download_payload(self, state: _DownloadState) -> None:
        if state.float_wid is None or not state.float_ready or not state.payload:
            return
        if not self._write_dcs(state.float_wid, encode_transfer_dcs(state.payload)):
            state.float_ready = False

    def _restore_focus(self, target_wid: int) -> None:
        target = self._windows.boss.window_id_map.get(target_wid)
        if target is None or getattr(target, "destroyed", False):
            return
        setter = getattr(self._windows.boss, "set_active_window", None)
        if callable(setter):
            with suppress(*RECOVERABLE_ERRORS, AttributeError):
                setter(target_wid, switch_os_window_if_needed=False)

    def _close_prompt(
        self,
        prompt_id: int,
        *,
        close_float: bool,
        cancel_probe: bool,
        restore_focus: bool = False,
    ) -> _PromptState | None:
        prompt = self._prompts.pop(prompt_id, None)
        if prompt is None:
            return None
        if cancel_probe and prompt.probe_req_id is not None:
            with suppress(*RECOVERABLE_ERRORS, AttributeError):
                self._client.transport.cancel(prompt.probe_req_id)
            prompt.probe_req_id = None
        float_wid = prompt.float_wid
        prompt.float_wid = None
        prompt.float_ready = False
        if float_wid is not None:
            self._prompt_float_wid_to_id.pop(float_wid, None)
            if close_float:
                float_win = self._windows.boss.window_id_map.get(float_wid)
                closer = getattr(self._hub, "close_remote_file_float", None)
                if float_win is not None and callable(closer):
                    closer(float_win)
        if restore_focus:
            self._restore_focus(prompt.target_wid)
        return prompt

    def _close_all_prompts(self) -> None:
        for pid in list(self._prompts):
            self._close_prompt(pid, close_float=True, cancel_probe=True)

    # --- URL click entry point ---

    def handle_open_url(
        self,
        boss: Any,
        window: Any,
        url: str,
        hyperlink_id: int,
        _cwd: str = "",
    ) -> bool:
        if hyperlink_id and not _allow_hyperlinks():
            return False

        key, _ = self._windows.ensure_bound(window)
        if key is None or key.machine is None:
            return False

        parsed = _parse_file_url(url, hyperlink_id=hyperlink_id)
        if parsed is None:
            return False
        netloc, raw_path = parsed

        try:
            machine = self._lookup_machine(key.machine)
        except RECOVERABLE_ERRORS as exc:
            boss.show_error("herdr-core (remote file)", str(exc))
            return True
        if machine is None:
            boss.show_error(
                "herdr-core (remote file)",
                f"Unknown herdr-core machine {key.machine!r}.",
            )
            return True

        remote_cwd = (
            None
            if raw_path.startswith("/")
            else self._windows.resolve_cwd(window, target_machine=key.machine)
        )
        resolved = resolve_remote_file_target(
            netloc,
            raw_path,
            machine_host=machine.host,
            machine_name=machine.name,
            remote_cwd=remote_cwd,
        )
        if resolved is None:
            return False
        hostname, remote_path = resolved
        name = _remote_basename(remote_path)
        if not name:
            boss.show_error(
                "herdr-core (remote file)",
                f"Cannot download root directory {remote_path!r}.",
            )
            return True

        anchor_cell = _capture_anchor_cell(window)
        self._close_all_prompts()

        self._prompt_seq += 1
        prompt_id = self._prompt_seq
        route_hint = "ssh" if (not machine.via and not machine.network and machine.target) else "hc"
        prompt = _PromptState(
            prompt_id=prompt_id,
            target_wid=int(window.id),
            machine=machine.name,
            hostname=hostname,
            remote_path=remote_path,
            name=name,
            anchor_cell=anchor_cell,
            route=route_hint,
            payload={
                "req_id": prompt_id,
                "machine": machine.name,
                "hostname": hostname,
                "remote_path": remote_path,
                "name": name,
                "kind": "probing",
                "size": 0,
                "route": route_hint,
                "can_download": False,
                "default_save_dir": load_default_save_dir(),
                "error": "",
            },
        )

        opener = getattr(self._hub, "open_remote_file_float_for_window", None)
        float_win = (
            opener(window, prompt_id, anchor_cell=anchor_cell)
            if callable(opener)
            else None
        )
        raw_wid = getattr(float_win, "id", None) if float_win is not None else None
        if not isinstance(raw_wid, int) or raw_wid <= 0:
            boss.show_error(
                "herdr-core (remote file)",
                "Could not open remote file action float.",
            )
            return True

        prompt.float_wid = raw_wid
        self._prompts[prompt_id] = prompt
        self._prompt_float_wid_to_id[raw_wid] = prompt_id

        def _on_stat_reply(res: Any) -> None:
            cur = self._prompts.get(prompt_id)
            if cur is None or self._is_shutting_down():
                return
            cur.probe_req_id = None
            if not isinstance(res, dict):
                cur.kind = "error"
                cur.can_download = False
                cur.payload = {
                    **cur.payload,
                    "kind": "error",
                    "can_download": False,
                    "error": "Invalid stat reply from daemon",
                }
                self._push_prompt_payload(cur)
                return
            kind = str(res.get("kind") or "error")
            size = int(res.get("size") or 0)
            route = str(res.get("route") or cur.route)
            can_dl = bool(res.get("can_download", False))
            refusal = str(res.get("refusal") or "")
            cur.kind = kind
            cur.size = size
            cur.route = route
            cur.can_download = can_dl
            cur.payload = {
                **cur.payload,
                "kind": kind,
                "size": size,
                "route": route,
                "can_download": can_dl,
                "error": refusal,
            }
            self._push_prompt_payload(cur)

        def _on_stat_error(exc: Exception) -> None:
            cur = self._prompts.get(prompt_id)
            if cur is None or self._is_shutting_down():
                return
            cur.probe_req_id = None
            cur.kind = "error"
            cur.can_download = False
            cur.payload = {
                **cur.payload,
                "kind": "error",
                "can_download": False,
                "error": str(exc) or type(exc).__name__,
            }
            self._push_prompt_payload(cur)

        try:
            prompt.probe_req_id = self._client.stat_remote_async(
                machine.name,
                remote_path,
                on_reply=_on_stat_reply,
                on_error=_on_stat_error,
            )
        except Exception as exc:  # noqa: BLE001
            _on_stat_error(exc)

        return True

    # --- Prompt float OSC / focus / close ---

    def _resolve_prompt_id(
        self, float_win: Any, payload: dict[str, Any] | None = None
    ) -> int | None:
        float_wid = int(float_win.id)
        pid = self._prompt_float_wid_to_id.get(float_wid)
        if pid is None:
            getter = getattr(self._hub, "remote_file_req_id", None)
            if callable(getter):
                pid = getter(float_win)
        if pid is None and payload is not None:
            raw = payload.get("req_id")
            if isinstance(raw, int) and raw > 0:
                pid = raw
        return pid

    def handle_remote_file_osc(
        self, float_win: Any, payload: dict[str, Any]
    ) -> None:
        if self._is_shutting_down():
            return
        action = payload.get("action")
        pid = self._resolve_prompt_id(float_win, payload)

        if action == "remote_file_ready":
            prompt = self._prompts.get(pid) if pid is not None else None
            if prompt is None:
                self._hub.close_remote_file_float(float_win)
                return
            prompt.float_wid = int(float_win.id)
            prompt.float_ready = True
            self._prompt_float_wid_to_id[int(float_win.id)] = prompt.prompt_id
            self._push_prompt_payload(prompt)
            return

        if action == "remote_file_cancel":
            if pid is not None:
                self._close_prompt(
                    pid, close_float=True, cancel_probe=True, restore_focus=True
                )
            else:
                self._hub.close_remote_file_float(float_win)
            return

        if action == "remote_file_open":
            if pid is None:
                self._hub.close_remote_file_float(float_win)
                return
            prompt = self._close_prompt(
                pid, close_float=True, cancel_probe=True, restore_focus=True
            )
            if prompt is not None and prompt.kind == "file" and prompt.can_download:
                self._start_download(prompt, open_temp=True, dest="")
            return

        if action == "remote_file_save":
            if pid is None:
                self._hub.close_remote_file_float(float_win)
                return
            dest = str(payload.get("dest") or "").strip()
            prompt = self._close_prompt(
                pid, close_float=True, cancel_probe=True, restore_focus=True
            )
            if prompt is not None and prompt.can_download:
                if not dest:
                    dest = os.path.join(load_default_save_dir(), prompt.name)
                save_last_download_dir(dest, is_dir=(prompt.kind == "dir"))
                self._start_download(prompt, open_temp=False, dest=dest)
            return

    def on_remote_file_focus_change(self, float_win: Any, focused: bool) -> None:
        pid = self._resolve_prompt_id(float_win)
        if pid is None:
            return
        prompt = self._prompts.get(pid)
        if prompt is None:
            return
        if focused:
            prompt.ever_focused = True
        elif prompt.ever_focused:
            self._close_prompt(pid, close_float=True, cancel_probe=True)

    def on_remote_file_float_closed(self, float_wid: int) -> None:
        pid = self._prompt_float_wid_to_id.pop(float_wid, None)
        if pid is not None:
            self._close_prompt(pid, close_float=False, cancel_probe=True)

    # --- Download progress float lifecycle ---

    def _dismiss_settled_downloads_for_target(
        self, target_wid: int, *, except_req: int
    ) -> None:
        for req_id, st in list(self._downloads.items()):
            if req_id != except_req and st.target_wid == target_wid and st.settled:
                self._cleanup_download(req_id, close_float=True)

    def _ensure_download_float_open(self, state: _DownloadState) -> bool:
        if self._is_shutting_down():
            return False
        if state.float_launched:
            return state.float_wid is not None
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        state.float_launched = True
        self._dismiss_settled_downloads_for_target(
            state.target_wid, except_req=state.req_id
        )

        target_win = self._windows.boss.window_id_map.get(state.target_wid)
        if target_win is None or getattr(target_win, "destroyed", False):
            return False
        opener = getattr(self._hub, "open_transfer_float_for_window", None)
        if not callable(opener):
            return False
        float_win = opener(target_win, state.req_id, anchor_cell=state.anchor_cell)
        if float_win is None:
            return False
        raw_wid = getattr(float_win, "id", None)
        if not isinstance(raw_wid, int) or raw_wid <= 0:
            return False
        state.float_wid = raw_wid
        self._download_float_wid_to_req[raw_wid] = state.req_id
        return True

    def _cleanup_download(self, req_id: int, *, close_float: bool) -> None:
        state = self._downloads.pop(req_id, None)
        if state is None:
            return
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        cancel_kitty_timer(state.close_timer_id)
        state.close_timer_id = None
        float_wid = state.float_wid
        state.float_wid = None
        state.float_ready = False
        if float_wid is not None:
            self._download_float_wid_to_req.pop(float_wid, None)
            if close_float:
                float_win = self._windows.boss.window_id_map.get(float_wid)
                closer = getattr(self._hub, "close_transfer_float", None)
                if float_win is not None and callable(closer):
                    closer(float_win)

    def _schedule_download_auto_close(
        self, state: _DownloadState, delay: float
    ) -> None:
        cancel_kitty_timer(state.close_timer_id)
        req_id = state.req_id

        def _on_close_timer(_timer_id: int | None = None) -> None:
            cur = self._downloads.get(req_id)
            if cur is not None:
                cur.close_timer_id = None
            self._cleanup_download(req_id, close_float=True)

        state.close_timer_id = schedule_kitty_timer(delay, _on_close_timer)

    def _settle_download(
        self,
        state: _DownloadState,
        *,
        phase: str,
        message: str,
        delay: float,
        open_if_hidden: bool,
        final_bytes: int | None = None,
    ) -> bool:
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        state.settled = True
        payload = {
            **state.payload,
            "req_id": state.req_id,
            "phase": phase,
            "label": state.payload.get("label") or state.label,
            "message": message,
            "duration_ms": int(delay * 1000),
        }
        if final_bytes is not None and final_bytes > 0:
            payload["bytes_sent"] = final_bytes
            payload["bytes_total"] = max(int(payload.get("bytes_total") or 0), final_bytes)
        state.payload = payload

        if not state.float_launched:
            if not open_if_hidden:
                self._cleanup_download(state.req_id, close_float=False)
                return False
            if not self._ensure_download_float_open(state):
                self._cleanup_download(state.req_id, close_float=False)
                return False
        elif state.float_wid is None:
            self._cleanup_download(state.req_id, close_float=False)
            return False

        self._push_download_payload(state)
        self._schedule_download_auto_close(state, delay)
        return True

    def _start_download(
        self, prompt: _PromptState, *, open_temp: bool, dest: str
    ) -> None:
        label = f"{prompt.name}/" if prompt.kind == "dir" else prompt.name
        state = _DownloadState(
            req_id=0,
            target_wid=prompt.target_wid,
            label=label,
            open_temp=open_temp,
            anchor_cell=prompt.anchor_cell,
            payload={
                "req_id": 0,
                "phase": "downloading",
                "label": label,
                "route": prompt.route,
                "dest": os.path.dirname(dest) if dest else "",
                "bytes_sent": 0,
                "bytes_total": prompt.size,
                "speed_bps": 0,
                "files_done": 0,
                "files_total": 1,
                "message": "",
                "duration_ms": 0,
            },
        )
        finished = False

        def _on_quiet_timer(_timer_id: int | None = None) -> None:
            state.quiet_timer_id = None
            if finished or state.settled or state.cancelled or self._is_shutting_down():
                return
            self._ensure_download_float_open(state)

        def _on_reply(res: Any) -> None:
            nonlocal finished
            if finished:
                return
            finished = True
            cancel_kitty_timer(state.quiet_timer_id)
            state.quiet_timer_id = None
            if state.cancelled or self._is_shutting_down():
                return
            if not isinstance(res, dict) or not res.get("path"):
                self._cleanup_download(state.req_id, close_float=True)
                return

            local_path = str(res["path"])
            temp_dir = str(res.get("temp_dir") or "") or None
            dl_bytes = int(res.get("bytes") or 0)
            if open_temp:
                open_local_file(self._windows.boss, local_path, temp_dir=temp_dir)
                self._settle_download(
                    state,
                    phase="done",
                    message=local_path,
                    delay=_DONE_CLOSE_DELAY,
                    open_if_hidden=False,
                    final_bytes=dl_bytes,
                )
            else:
                self._settle_download(
                    state,
                    phase="done",
                    message=local_path,
                    delay=_DONE_CLOSE_DELAY,
                    open_if_hidden=True,
                    final_bytes=dl_bytes,
                )

        def _on_error(exc: Exception) -> None:
            nonlocal finished
            if finished:
                return
            finished = True
            cancel_kitty_timer(state.quiet_timer_id)
            state.quiet_timer_id = None
            if state.cancelled or self._is_shutting_down():
                return
            err_msg = str(exc) or type(exc).__name__
            shown = self._settle_download(
                state,
                phase="error",
                message=err_msg,
                delay=_ERROR_CLOSE_DELAY,
                open_if_hidden=True,
            )
            if not shown:
                self._windows.boss.show_error("herdr-core (remote file)", err_msg)

        try:
            req_id = self._client.get_file_async(
                prompt.machine,
                prompt.remote_path,
                dest=dest,
                open_temp=open_temp,
                expected_kind=prompt.kind if prompt.kind in ("file", "dir") else None,
                expected_size=prompt.size if prompt.kind == "file" else None,
                on_reply=_on_reply,
                on_error=_on_error,
            )
        except Exception as exc:  # noqa: BLE001
            _on_error(exc)
            return

        if not finished:
            state.req_id = req_id
            state.payload["req_id"] = req_id
            self._downloads[req_id] = state
            if not open_temp or prompt.size > _QUIET_OPEN_BYTES:
                self._ensure_download_float_open(state)
            else:
                state.quiet_timer_id = schedule_kitty_timer(
                    _QUIET_OPEN_DELAY, _on_quiet_timer
                )

    def on_transfer_progress(self, msg: dict[str, Any]) -> None:
        if self._is_shutting_down():
            return
        try:
            req_id = int(msg.get("req_id") or 0)
        except (TypeError, ValueError):
            return
        state = self._downloads.get(req_id)
        if state is None or state.settled or state.cancelled:
            return
        state.payload = {
            "req_id": req_id,
            "phase": str(msg.get("phase") or "downloading"),
            "label": str(msg.get("label") or state.label),
            "route": str(msg.get("route") or state.payload.get("route") or ""),
            "dest": str(msg.get("dest") or state.payload.get("dest") or ""),
            "bytes_sent": int(msg.get("bytes_sent") or 0),
            "bytes_total": int(msg.get("bytes_total") or 0),
            "speed_bps": int(msg.get("speed_bps") or 0),
            "files_done": int(msg.get("files_done") or 0),
            "files_total": int(msg.get("files_total") or 1),
            "message": "",
            "duration_ms": 0,
        }
        if not state.float_launched and state.payload["bytes_total"] > _QUIET_OPEN_BYTES:
            self._ensure_download_float_open(state)
        self._push_download_payload(state)

    def owns_transfer_window(self, float_win: Any) -> bool:
        float_wid = int(float_win.id)
        if float_wid in self._download_float_wid_to_req:
            return True
        req_id = self._hub.transfer_req_id(float_win)
        return req_id is not None and req_id in self._downloads

    def handle_transfer_osc(
        self, float_win: Any, payload: dict[str, Any]
    ) -> bool:
        if self._is_shutting_down():
            return False
        float_wid = int(float_win.id)
        req_id = self._download_float_wid_to_req.get(float_wid)
        if req_id is None:
            req_id = self._hub.transfer_req_id(float_win)
        if req_id is None:
            raw_req = payload.get("req_id")
            if isinstance(raw_req, int) and raw_req > 0:
                req_id = raw_req
        if req_id is None or req_id not in self._downloads:
            return False

        action = payload.get("action")
        if action == "transfer_ready":
            state = self._downloads[req_id]
            state.float_wid = float_wid
            state.float_ready = True
            self._download_float_wid_to_req[float_wid] = req_id
            self._push_download_payload(state)
            return True

        if action == "cancel_transfer":
            self.cancel_download(req_id)
            return True

        if action == "dismiss_transfer":
            self._cleanup_download(req_id, close_float=True)
            return True

        return False

    def cancel_download(self, req_id: int) -> None:
        state = self._downloads.get(req_id)
        if state is None or state.settled or state.cancelled:
            return
        state.cancelled = True
        self._client.transport.cancel(req_id)
        self._settle_download(
            state,
            phase="cancelled",
            message="Cancelled · partial cleaned",
            delay=_CANCELLED_CLOSE_DELAY,
            open_if_hidden=False,
        )

    def on_transfer_float_closed(self, float_wid: int) -> None:
        req_id = self._download_float_wid_to_req.pop(float_wid, None)
        if req_id is None:
            return
        state = self._downloads.get(req_id)
        if state is None:
            return
        state.float_wid = None
        state.float_ready = False
        if state.settled:
            self._cleanup_download(req_id, close_float=False)

    def on_target_window_closed(self, target_wid: int) -> None:
        for pid, prompt in list(self._prompts.items()):
            if prompt.target_wid == target_wid:
                self._close_prompt(pid, close_float=True, cancel_probe=True)
        for req_id, state in list(self._downloads.items()):
            if state.target_wid != target_wid:
                continue
            if not state.settled and not state.cancelled:
                self._client.transport.cancel(req_id)
            self._cleanup_download(req_id, close_float=True)

    def shutdown(self) -> None:
        self._close_all_prompts()
        for req_id, state in list(self._downloads.items()):
            if not state.settled and not state.cancelled:
                self._client.transport.cancel(req_id)
            self._cleanup_download(req_id, close_float=True)
        self._prompts.clear()
        self._prompt_float_wid_to_id.clear()
        self._downloads.clear()
        self._download_float_wid_to_req.clear()
