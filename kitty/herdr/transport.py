from __future__ import annotations

import _thread
import importlib
import json
import os
import select
import shutil
import socket
import subprocess
import tempfile
import time
from collections import deque
from contextlib import suppress
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from .common import find_ui_binary, log_kitty_error

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping
    from pathlib import Path

DEFAULT_CALL_TIMEOUT = 8.0
DEFAULT_FALLBACK_POLL_INTERVAL = 0.05
_NOTIFY_ACCEPT_TIMEOUT = 5.0


class HerdrRPCError(RuntimeError):
    def __init__(self, kind: str, message: str, hint: str = "") -> None:
        self.kind = kind
        self.rpc_message = message
        self.hint = hint
        super().__init__(f"{message} ({hint})" if hint else message)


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


def _notify_socket_base_dir() -> str:
    # Keep Unix sun_path comfortably under macOS's 104-byte limit after
    # appending `/kh-XXXXXXXX/w.sock`.
    xdg = (os.environ.get("XDG_RUNTIME_DIR") or "").strip()
    if (
        xdg
        and len(xdg) <= 80
        and os.path.isdir(xdg)
        and os.access(xdg, os.W_OK | os.X_OK)
    ):
        return xdg
    tmp = tempfile.gettempdir()
    if len(tmp) <= 80:
        return tmp
    return "/tmp"


@dataclass(slots=True)
class _PendingOp:
    req_id: int
    deadline: float
    on_reply: Callable[[Any], None] | None = None
    on_error: Callable[[Exception], None] | None = None


class DaemonTransport:
    """Event-driven Boss-side NDJSON pipe client for `kitty-herdr daemon`.

    When started with Kitty's Boss (`child_monitor.inject_peer` +
    `peer_message_received`), wakeup notifications arrive over a short-lived
    Unix socket injected into Kitty's C `KittyPeerMon` thread with zero idle
    timer polling. A single-shot deadline timer is armed ONLY while async calls
    are in flight or deferred callbacks are queued. If peer wakeup is
    unavailable or fails, a lightweight fallback poll timer keeps async calls
    and events flowing automatically.
    """

    def __init__(
        self,
        *,
        boss: Any = None,
        socket_path: str | Path | None = None,
        daemon_bin: str | None = None,
        env: Mapping[str, str] | None = None,
    ) -> None:
        self._tid = _thread.get_ident()
        self._socket_path = str(socket_path) if socket_path is not None else None
        self._daemon_bin = daemon_bin
        self._env = dict(env) if env is not None else None

        self._boss: Any = boss
        self._orig_peer_msg_received: Callable[..., Any] | None = None
        self._wake_peer_id: int | None = None
        self._peer_wakeup_disabled = False
        self._stale_peer_ids: set[int] = set()

        self._add_timer: (
            Callable[[Callable[[int | None], None], float, bool], int] | None
        ) = None
        self._remove_timer: Callable[[int], None] | None = None
        self._deadline_timer: int | None = None
        self._deadline_target = float("inf")
        self._fallback_poll_interval: float = DEFAULT_FALLBACK_POLL_INTERVAL
        self._fallback_timer: int | None = None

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
        self._closed = False
        self._pending_recovery = False

    @property
    def socket_path(self) -> str | None:
        return self._socket_path

    def _check_thread(self) -> None:
        if _thread.get_ident() != self._tid:
            raise RuntimeError("DaemonTransport must only run on its owning thread")

    def _can_use_peer_wakeup(self) -> bool:
        if self._peer_wakeup_disabled:
            return False
        boss = self._boss
        if boss is None:
            return False
        cm = getattr(boss, "child_monitor", None)
        return callable(getattr(cm, "inject_peer", None)) and callable(
            getattr(boss, "peer_message_received", None)
        )

    def _install_peer_hook(self) -> None:
        if self._orig_peer_msg_received is not None or self._boss is None:
            return
        orig = self._boss.peer_message_received
        self._orig_peer_msg_received = orig

        def _peer_message_received(
            msg_bytes: bytes, peer_id: int, is_remote_control: bool
        ) -> Any:
            if peer_id == self._wake_peer_id:
                if msg_bytes == b"peer_death":
                    self._handle_wake_peer_death()
                    return False
                self.drain()
                return None
            if peer_id in self._stale_peer_ids:
                if msg_bytes == b"peer_death":
                    self._stale_peer_ids.discard(peer_id)
                    return False
                return None
            return orig(msg_bytes, peer_id, is_remote_control)

        self._boss.peer_message_received = _peer_message_received

    def _uninstall_peer_hook(self) -> None:
        if self._boss is not None and self._orig_peer_msg_received is not None:
            self._boss.peer_message_received = self._orig_peer_msg_received
        self._orig_peer_msg_received = None

    def _handle_wake_peer_death(self) -> None:
        self._wake_peer_id = None
        if self._closed:
            return
        if self._proc is not None:
            self._drain_rx()
            if self._proc is not None:
                self._drop_proc(ConnectionError("kitty-herdr daemon exited"))
        self._dispatch()
        self._sync_fallback_timer()
        self._sync_deadline_timer()

    def _cancel_deadline_timer(self) -> None:
        tid = self._deadline_timer
        self._deadline_timer = None
        self._deadline_target = float("inf")
        if tid is not None and self._remove_timer is not None:
            with suppress(ImportError, RuntimeError):
                self._remove_timer(tid)

    def _on_deadline_timer(self, _tid: int | None = None) -> None:
        self._deadline_timer = None
        self._deadline_target = float("inf")
        self.drain()

    def _sync_deadline_timer(self) -> None:
        if self._closed or self._add_timer is None:
            self._cancel_deadline_timer()
            return
        if self._deferred_replies or (
            self._deferred_events and self._event_handler is not None
        ):
            target = 0.0
        else:
            earliest = float("inf")
            for req_id, op in self._pending.items():
                if req_id != self._sync_req_id and op.deadline < earliest:
                    earliest = op.deadline
            if earliest == float("inf"):
                self._cancel_deadline_timer()
                return
            target = earliest

        if (
            self._deadline_timer is not None
            and abs(self._deadline_target - target) <= 0.005
        ):
            return
        self._cancel_deadline_timer()
        delay = 0.0 if target == 0.0 else max(0.0, target - time.monotonic())
        with suppress(ImportError, RuntimeError):
            self._deadline_timer = int(
                self._add_timer(self._on_deadline_timer, delay, False)
            )
            self._deadline_target = target

    def _cancel_fallback_timer(self) -> None:
        tid = self._fallback_timer
        self._fallback_timer = None
        if tid is not None and self._remove_timer is not None:
            with suppress(ImportError, RuntimeError):
                self._remove_timer(tid)

    def _sync_fallback_timer(self) -> None:
        if (
            self._closed
            or self._add_timer is None
            or self._wake_peer_id is not None
            or self._proc is None
            or self._fallback_poll_interval <= 0
        ):
            self._cancel_fallback_timer()
            return
        self._arm_fallback_timer()

    def _arm_fallback_timer(self) -> None:
        interval = self._fallback_poll_interval
        if (
            self._closed
            or self._add_timer is None
            or interval <= 0
            or self._fallback_timer is not None
        ):
            return
        with suppress(ImportError, RuntimeError):
            self._fallback_timer = int(
                self._add_timer(self._on_fallback_timer, interval, False)
            )

    def _on_fallback_timer(self, _tid: int | None = None) -> None:
        self._fallback_timer = None
        if self._closed:
            return
        self.drain()
        self._sync_fallback_timer()

    def subscribe(self, on_event: Callable[[dict[str, Any]], Any]) -> None:
        self._check_thread()
        self._event_handler = on_event
        if self._deferred_events:
            self._sync_deadline_timer()

    def start(
        self,
        boss: Any = None,
        *,
        add_timer: Callable[[Callable[[int | None], None], float, bool], int]
        | None = None,
        remove_timer: Callable[[int], None] | None = None,
        fallback_poll_interval: float | None = None,
    ) -> None:
        self._check_thread()
        self._closed = False
        if boss is not None and boss is not self._boss:
            self._uninstall_peer_hook()
            self._boss = boss
            self._peer_wakeup_disabled = False
        if add_timer is not None:
            self._add_timer = add_timer
        if remove_timer is not None:
            self._remove_timer = remove_timer
        if fallback_poll_interval is not None:
            self._fallback_poll_interval = fallback_poll_interval

        if self._can_use_peer_wakeup():
            self._install_peer_hook()
            # If the daemon was spawned earlier without `--notify-sock` (e.g. a
            # sync call in `prefix_for_launch` before `start(boss, ...)`),
            # recycle it while idle so KittyPeerMon zero-poll wakeup attaches.
            if (
                self._proc is not None
                and self._proc.poll() is None
                and self._wake_peer_id is None
                and not self._pending
            ):
                self._drain_rx()
                self._drop_proc(
                    ConnectionError("restarting daemon with peer wakeup socket")
                )

        with suppress(OSError):
            self._ensure_proc()
        self._sync_fallback_timer()
        self._sync_deadline_timer()

    def _bind_notify_listener(self) -> tuple[socket.socket, str, str]:
        notify_dir = tempfile.mkdtemp(prefix="kh-", dir=_notify_socket_base_dir())
        notify_path = os.path.join(notify_dir, "w.sock")
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            srv.bind(notify_path)
            os.chmod(notify_path, 0o600)
            srv.listen(1)
            srv.settimeout(_NOTIFY_ACCEPT_TIMEOUT)
        except OSError:
            with suppress(OSError):
                srv.close()
            with suppress(OSError):
                os.unlink(notify_path)
            with suppress(OSError):
                os.rmdir(notify_dir)
            raise
        return srv, notify_path, notify_dir

    @staticmethod
    def _terminate_proc(proc: subprocess.Popen[bytes]) -> None:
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

    def _ensure_proc(self) -> subprocess.Popen[bytes]:
        if self._closed:
            raise ConnectionError("kitty-herdr daemon transport is closed")
        if self._proc is not None:
            if self._proc.poll() is None:
                return self._proc
            self._drop_proc(ConnectionError("kitty-herdr daemon exited"))

        cmd = [self._daemon_bin or find_ui_binary(), "daemon"]
        if self._socket_path:
            cmd.extend(["--socket", self._socket_path])

        use_peer = self._can_use_peer_wakeup()
        notify_srv: socket.socket | None = None
        notify_path = ""
        notify_dir = ""
        if use_peer:
            try:
                notify_srv, notify_path, notify_dir = self._bind_notify_listener()
                cmd.extend(["--notify-sock", notify_path])
            except OSError as exc:
                log_kitty_error(
                    f"kitty-herdr wakeup socket bind failed, using fallback poll: {exc}"
                )
                self._peer_wakeup_disabled = True
                notify_srv = None

        try:
            proc = subprocess.Popen(
                cmd,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                close_fds=True,
                env=self._env,
            )
        except OSError:
            if notify_srv is not None:
                with suppress(OSError):
                    os.unlink(notify_path)
                with suppress(OSError):
                    os.rmdir(notify_dir)
                with suppress(OSError):
                    notify_srv.close()
            raise

        if notify_srv is not None:
            conn: socket.socket | None = None
            try:
                conn, _ = notify_srv.accept()
            except OSError as exc:
                log_kitty_error(
                    f"kitty-herdr daemon wakeup socket accept failed, using fallback poll: {exc}"
                )
                self._peer_wakeup_disabled = True
            finally:
                with suppress(OSError):
                    os.unlink(notify_path)
                with suppress(OSError):
                    os.rmdir(notify_dir)
                with suppress(OSError):
                    notify_srv.close()

            if conn is not None:
                conn.setblocking(False)
                self._install_peer_hook()
                wake_fd = conn.detach()
                try:
                    peer_id = int(self._boss.child_monitor.inject_peer(wake_fd))
                except Exception as exc:  # noqa: BLE001 — degrade cleanly to fallback poll
                    with suppress(OSError):
                        os.close(wake_fd)
                    log_kitty_error(
                        f"kitty inject_peer failed, using fallback poll: {exc}"
                    )
                    self._peer_wakeup_disabled = True
                else:
                    if peer_id > 0:
                        self._wake_peer_id = peer_id
                    else:
                        log_kitty_error(
                            "kitty inject_peer returned 0 (peer table full), using fallback poll"
                        )

        assert proc.stdin is not None and proc.stdout is not None
        fd = proc.stdout.fileno()
        os.set_blocking(fd, False)
        self._proc = proc
        self._stdout_fd = fd
        self._rx.clear()
        self._sync_fallback_timer()
        if self._pending_recovery:
            self._send_raw({"op": "set_pending_recovery", "pending": True})
        return proc

    def _drop_proc(self, error: Exception) -> None:
        if self._wake_peer_id is not None:
            self._stale_peer_ids.add(self._wake_peer_id)
            self._wake_peer_id = None
        proc, self._proc, self._stdout_fd = self._proc, None, None
        self._rx.clear()
        self._cancel_fallback_timer()
        if proc is not None:
            self._terminate_proc(proc)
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
            self._sync_deadline_timer()
            raise err from exc

    def notify(self, op: str, payload: dict[str, Any] | None = None) -> None:
        self._check_thread()
        if op == "set_pending_recovery" and payload is not None:
            self._pending_recovery = bool(payload.get("pending"))
        if self._closed:
            return
        if op == "cancel" and (self._proc is None or self._proc.poll() is not None):
            return
        with suppress(OSError):
            self._send_raw({"op": op, **(payload or {})})

    def cancel(self, req_id: int) -> None:
        self._check_thread()
        self._pending.pop(req_id, None)
        self.notify("cancel", {"target_id": req_id})
        self._sync_deadline_timer()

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
        msg: dict[str, Any] = {
            "id": req_id,
            "op": op,
            "timeout_ms": max(1, int(eff * 1000)),
            **(payload or {}),
        }
        self._send_raw(msg)
        self._pending[req_id] = _PendingOp(
            req_id=req_id,
            deadline=time.monotonic() + eff,
            on_reply=on_reply,
            on_error=on_error,
        )
        self._sync_deadline_timer()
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
            self._send_raw(
                {
                    "id": req_id,
                    "op": op,
                    "timeout_ms": max(1, int(eff * 1000)),
                    **(payload or {}),
                }
            )
            self._sync_req_id, self._sync_result = req_id, None
            self._pending[req_id] = _PendingOp(req_id=req_id, deadline=deadline)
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
            self._sync_deadline_timer()
        if not ok:
            raise value
        return value

    def drain(self) -> None:
        self._check_thread()
        if self._closed:
            return
        if self._proc is None or self._proc.poll() is not None:
            if self._proc is not None:
                self._drain_rx()
                if self._proc is not None:
                    self._drop_proc(ConnectionError("kitty-herdr daemon exited"))
        else:
            self._drain_rx()
        self._expire_pending(time.monotonic())
        self._dispatch()
        self._sync_deadline_timer()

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
        while (
            self._deferred_events
            and self._event_handler is not None
            and not self._closed
        ):
            msg = self._deferred_events.popleft()
            try:
                self._event_handler(msg)
            except Exception as exc:  # noqa: BLE001 — isolate event handler errors
                log_kitty_error(f"herdr daemon event handler error: {exc!r}")

    def close(self) -> None:
        self._check_thread()
        self._closed = True
        self._cancel_deadline_timer()
        self._cancel_fallback_timer()
        self._uninstall_peer_hook()
        self._boss = None
        self._peer_wakeup_disabled = False
        self._stale_peer_ids.clear()
        self._drop_proc(ConnectionError("kitty-herdr daemon transport closed"))
        self._deferred_replies.clear()
        self._deferred_events.clear()
