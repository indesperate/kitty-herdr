from __future__ import annotations

import _thread
import importlib
import json
import os
import select
import shutil
import subprocess
import time
from collections import deque
from contextlib import suppress
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Protocol

from .common import find_ui_binary, log_kitty_error

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping
    from pathlib import Path

BUSY_POLL_INTERVAL = 0.016
IDLE_POLL_INTERVAL = 0.200
DEFAULT_CALL_TIMEOUT = 8.0


class HerdrRPCError(RuntimeError):
    def __init__(self, kind: str, message: str, hint: str = "") -> None:
        self.kind = kind
        self.rpc_message = message
        self.hint = hint
        super().__init__(f"{message} ({hint})" if hint else message)


class FdWatch(Protocol):
    def start(
        self, callback: Callable[[], None], interval_fn: Callable[[], float]
    ) -> None: ...
    def kick(self) -> None: ...
    def stop(self) -> None: ...


class TimerFdWatch:
    """FdWatch backed by Kitty's add_timer / remove_timer."""

    def __init__(
        self,
        add_timer: Callable[[Callable[[int | None], None], float, bool], int],
        remove_timer: Callable[[int], None] | None = None,
    ) -> None:
        self._add, self._remove = add_timer, remove_timer
        self._cb: Callable[[], None] | None = None
        self._interval: Callable[[], float] | None = None
        self._tid: int | None = None
        self._delay = float("inf")
        self._firing = False

    def start(
        self, callback: Callable[[], None], interval_fn: Callable[[], float]
    ) -> None:
        self._cb, self._interval = callback, interval_fn
        self._arm(interval_fn())

    def kick(self) -> None:
        if self._firing or self._interval is None:
            return
        d = self._interval()
        if self._tid is None or d < self._delay:
            self._arm(d)

    def stop(self) -> None:
        self._cb = self._interval = None
        self._disarm()

    def _disarm(self) -> None:
        tid, self._tid, self._delay = self._tid, None, float("inf")
        if tid is not None and self._remove is not None:
            with suppress(ImportError, RuntimeError):
                self._remove(tid)

    def _arm(self, delay: float) -> None:
        self._disarm()
        if self._cb is not None:
            self._delay = delay
            with suppress(ImportError, RuntimeError):
                self._tid = int(self._add(self._fire, delay, False))

    def _fire(self, _tid: int | None = None) -> None:
        self._tid, self._delay, self._firing = None, float("inf"), True
        try:
            if self._cb is not None:
                self._cb()
        finally:
            self._firing = False
            if self._interval is not None:
                self._arm(self._interval())


def find_hc_binary() -> str:
    which_fn: Callable[[str], str | None] | None = None
    with suppress(ImportError):
        which_fn = importlib.import_module("kitty.utils").which
    for name in ("hc", "herdr-core"):
        if which_fn is not None and (found := which_fn(name)):
            return str(found)
        if found := shutil.which(name):
            return str(found)
        local = os.path.expanduser(f"~/.local/bin/{name}")
        if os.path.isfile(local) and os.access(local, os.X_OK):
            return local
    raise FileNotFoundError(
        "Could not find `hc` or `herdr-core` in PATH or ~/.local/bin"
    )


def _decode_daemon_error(raw: Any) -> Exception:
    if not isinstance(raw, dict):
        return RuntimeError(str(raw))
    cls = str(raw.get("class") or "")
    msg = str(raw.get("message") or "unknown daemon error")
    if cls == "rpc":
        return HerdrRPCError(
            str(raw.get("kind") or ""), msg, str(raw.get("hint") or "")
        )
    if cls == "timeout":
        return TimeoutError(msg)
    if cls == "connection":
        return ConnectionError(msg)
    if cls == "value":
        return ValueError(msg)
    return RuntimeError(msg)


@dataclass(slots=True)
class _PendingOp:
    req_id: int
    deadline: float
    on_reply: Callable[[Any], None] | None = None
    on_error: Callable[[Exception], None] | None = None


class DaemonTransport:
    """Thin Boss-side NDJSON pipe client for the `kitty-herdr daemon` sidecar."""

    def __init__(
        self,
        *,
        socket_path: str | Path | None = None,
        daemon_bin: str | None = None,
        env: Mapping[str, str] | None = None,
    ) -> None:
        self._tid = _thread.get_ident()
        self._socket_path = str(socket_path) if socket_path is not None else None
        self._daemon_bin = daemon_bin
        self._env = dict(env) if env is not None else None

        self._proc: subprocess.Popen[bytes] | None = None
        self._stdout_fd: int | None = None
        self._rx = bytearray()
        self._next_id = 0
        self._pending: dict[int, _PendingOp] = {}
        self._sync_req_id: int | None = None
        self._sync_result: tuple[bool, Any] | None = None
        self._deferred_replies: deque[tuple[Callable[[Any], None], Any]] = deque()
        self._deferred_events: deque[dict[str, Any]] = deque()
        self._event_handler: Callable[[dict[str, Any]], Any] | None = None
        self._watch: FdWatch | None = None
        self._is_busy_ui: Callable[[], bool] | None = None
        self._closed = False
        self._pending_recovery = False

    def _check_thread(self) -> None:
        if _thread.get_ident() != self._tid:
            raise RuntimeError("DaemonTransport must only run on its owning thread")

    def is_busy(self) -> bool:
        self._check_thread()
        return bool(
            self._pending
            or self._deferred_replies
            or self._deferred_events
            or (self._is_busy_ui is not None and self._is_busy_ui())
        )

    def poll_interval(self) -> float:
        self._check_thread()
        return BUSY_POLL_INTERVAL if self.is_busy() else IDLE_POLL_INTERVAL

    def kick(self) -> None:
        self._check_thread()
        if self._watch is not None:
            self._watch.kick()

    def subscribe(self, on_event: Callable[[dict[str, Any]], Any]) -> None:
        self._check_thread()
        self._event_handler = on_event

    def start(
        self,
        add_timer: Callable[[Callable[[int | None], None], float, bool], int]
        | None = None,
        *,
        remove_timer: Callable[[int], None] | None = None,
        watch: FdWatch | None = None,
        is_busy_ui: Callable[[], bool] | None = None,
    ) -> None:
        self._check_thread()
        self._closed = False
        self._is_busy_ui = is_busy_ui or self._is_busy_ui
        with suppress(OSError):
            self._ensure_proc()
        new_watch = watch or (
            TimerFdWatch(add_timer, remove_timer) if add_timer is not None else None
        )
        if new_watch is not None:
            if self._watch is not None:
                self._watch.stop()
            self._watch = new_watch
            self._watch.start(self.poll, self.poll_interval)

    def _ensure_proc(self) -> subprocess.Popen[bytes]:
        if self._closed:
            raise ConnectionError("kitty-herdr daemon transport is closed")
        if self._proc is not None and self._proc.poll() is None:
            return self._proc
        self._drop_proc(ConnectionError("kitty-herdr daemon exited"))
        cmd = [self._daemon_bin or find_ui_binary(), "daemon"]
        if self._socket_path:
            cmd.extend(["--socket", self._socket_path])
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            close_fds=True,
            env=self._env,
        )
        assert proc.stdin is not None and proc.stdout is not None
        fd = proc.stdout.fileno()
        os.set_blocking(fd, False)
        self._proc = proc
        self._stdout_fd = fd
        self._rx.clear()
        if self._pending_recovery:
            self._send_raw({"op": "set_pending_recovery", "pending": True})
        return proc

    def _drop_proc(self, error: Exception) -> None:
        proc, self._proc, self._stdout_fd = self._proc, None, None
        self._rx.clear()
        if proc is not None:
            with suppress(OSError):
                if proc.stdin is not None:
                    proc.stdin.close()
            with suppress(OSError):
                if proc.stdout is not None:
                    proc.stdout.close()
            if proc.poll() is None:
                with suppress(OSError, subprocess.SubprocessError):
                    proc.wait(timeout=0.3)
            if proc.poll() is None:
                with suppress(OSError):
                    proc.terminate()
                with suppress(OSError, subprocess.SubprocessError):
                    proc.wait(timeout=0.3)
        for req_id in list(self._pending):
            op = self._pending.pop(req_id)
            if req_id == self._sync_req_id:
                self._sync_result = (False, error)
            elif op.on_error is not None:
                self._deferred_replies.append((op.on_error, error))

    def _send_raw(self, msg: dict[str, Any]) -> None:
        proc = self._ensure_proc()
        line = (
            json.dumps(msg, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            + b"\n"
        )
        try:
            assert proc.stdin is not None
            proc.stdin.write(line)
            proc.stdin.flush()
        except OSError as exc:
            err = ConnectionError(f"kitty-herdr daemon write failed: {exc}")
            self._drop_proc(err)
            raise err from exc

    def notify(self, op: str, payload: dict[str, Any] | None = None) -> None:
        self._check_thread()
        if op == "set_pending_recovery" and payload is not None:
            self._pending_recovery = bool(payload.get("pending"))
        if self._closed:
            return
        if self._proc is None or self._proc.poll() is not None:
            return
        with suppress(OSError):
            self._send_raw({"op": op, **(payload or {})})

    def cancel(self, req_id: int) -> None:
        self._check_thread()
        self._pending.pop(req_id, None)
        self.notify("cancel", {"target_id": req_id})

    def request_async(
        self,
        op: str,
        payload: dict[str, Any] | None = None,
        *,
        on_reply: Callable[[Any], None] | None = None,
        on_error: Callable[[Exception], None] | None = None,
        timeout: float | None = None,
    ) -> int:
        self._check_thread()
        if self._closed:
            raise ConnectionError("kitty-herdr daemon transport is closed")
        eff = DEFAULT_CALL_TIMEOUT if timeout is None else timeout
        self._next_id += 1
        req_id = self._next_id
        self._pending[req_id] = _PendingOp(
            req_id=req_id,
            deadline=time.monotonic() + eff,
            on_reply=on_reply,
            on_error=on_error,
        )
        msg: dict[str, Any] = {
            "id": req_id,
            "op": op,
            "timeout_ms": max(1, int(eff * 1000)),
            **(payload or {}),
        }
        try:
            self._send_raw(msg)
        except Exception:
            self._pending.pop(req_id, None)
            raise
        self.kick()
        return req_id

    def request_sync(
        self,
        op: str,
        payload: dict[str, Any] | None = None,
        *,
        timeout: float | None = None,
    ) -> Any:
        self._check_thread()
        if self._closed:
            raise ConnectionError("kitty-herdr daemon transport is closed")
        eff = DEFAULT_CALL_TIMEOUT if timeout is None else timeout
        deadline = time.monotonic() + eff
        prev_sync, prev_res = self._sync_req_id, self._sync_result
        req_id: int | None = None
        try:
            self._next_id += 1
            req_id = self._next_id
            self._sync_req_id, self._sync_result = req_id, None
            self._pending[req_id] = _PendingOp(req_id=req_id, deadline=deadline)
            self._send_raw(
                {
                    "id": req_id,
                    "op": op,
                    "timeout_ms": max(1, int(eff * 1000)),
                    **(payload or {}),
                }
            )
            while self._sync_result is None:
                rem = deadline - time.monotonic()
                if rem <= 0:
                    self.cancel(req_id)
                    raise TimeoutError(f"herdr daemon {op} timed out after {eff:.1f}s")
                fd = self._stdout_fd
                if fd is None:
                    raise ConnectionError("kitty-herdr daemon disconnected")
                try:
                    select.select([fd], [], [], min(rem, 0.25))
                except InterruptedError:
                    continue
                except OSError as exc:
                    err = ConnectionError(f"kitty-herdr daemon select failed: {exc}")
                    self._drop_proc(err)
                    raise err from exc
                self._drain_rx()
            ok, value = self._sync_result
        finally:
            self._sync_req_id, self._sync_result = prev_sync, prev_res
            if req_id is not None:
                self._pending.pop(req_id, None)
            if self._deferred_replies or self._deferred_events:
                self.kick()
        if not ok:
            raise value
        return value

    def poll(self) -> None:
        self._check_thread()
        if self._closed:
            return
        if self._proc is None or self._proc.poll() is not None:
            if self._proc is not None:
                self._drop_proc(ConnectionError("kitty-herdr daemon exited"))
        else:
            self._drain_rx()
        self._expire_pending(time.monotonic())
        self._dispatch()

    def _drain_rx(self) -> None:
        fd = self._stdout_fd
        if fd is None:
            return
        while self._stdout_fd == fd:
            try:
                chunk = os.read(fd, 65536)
            except BlockingIOError:
                break
            except InterruptedError:
                continue
            except OSError as exc:
                self._drop_proc(
                    ConnectionError(f"kitty-herdr daemon read failed: {exc}")
                )
                return
            if not chunk:
                self._drop_proc(ConnectionError("kitty-herdr daemon closed stdout"))
                return
            self._rx.extend(chunk)
            while (nl := self._rx.find(b"\n")) >= 0:
                raw = bytes(self._rx[:nl])
                del self._rx[: nl + 1]
                if not raw:
                    continue
                try:
                    msg = json.loads(raw.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                    log_kitty_error(f"herdr daemon malformed JSON: {exc}")
                    continue
                if isinstance(msg, dict):
                    self._handle_message(msg)

    def _handle_message(self, msg: dict[str, Any]) -> None:
        req_id = msg.get("id")
        if isinstance(req_id, int):
            op = self._pending.pop(req_id, None)
            if op is None:
                return
            if msg.get("ok"):
                res = msg.get("result")
                if req_id == self._sync_req_id:
                    self._sync_result = (True, res)
                elif op.on_reply is not None:
                    self._deferred_replies.append((op.on_reply, res))
            else:
                err = _decode_daemon_error(msg.get("error"))
                if req_id == self._sync_req_id:
                    self._sync_result = (False, err)
                elif op.on_error is not None:
                    self._deferred_replies.append((op.on_error, err))
            return
        if "event" in msg:
            self._deferred_events.append(msg)

    def _expire_pending(self, now: float) -> None:
        for req_id in list(self._pending):
            if req_id == self._sync_req_id:
                continue
            op = self._pending[req_id]
            if now >= op.deadline:
                self._pending.pop(req_id, None)
                self.notify("cancel", {"target_id": req_id})
                if op.on_error is not None:
                    self._deferred_replies.append(
                        (op.on_error, TimeoutError("herdr daemon request timed out"))
                    )

    def _dispatch(self) -> None:
        while self._deferred_replies and not self._closed:
            cb, arg = self._deferred_replies.popleft()
            try:
                cb(arg)
            except Exception as exc:  # noqa: BLE001 — isolate callback errors
                log_kitty_error(f"herdr daemon callback error: {exc!r}")
        while self._deferred_events and not self._closed:
            msg = self._deferred_events.popleft()
            if self._event_handler is not None:
                try:
                    self._event_handler(msg)
                except Exception as exc:  # noqa: BLE001 — isolate event handler errors
                    log_kitty_error(f"herdr daemon event handler error: {exc!r}")

    def close(self) -> None:
        self._check_thread()
        self._closed = True
        if self._watch is not None:
            self._watch.stop()
            self._watch = None
        self._drop_proc(ConnectionError("kitty-herdr daemon transport closed"))
        self._deferred_replies.clear()
        self._deferred_events.clear()
