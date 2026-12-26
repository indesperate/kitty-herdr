#!/usr/bin/env python3
"""End-to-end test: Python Boss -> kitty-herdr daemon / launch-pane -> mock herdr-core -> hub."""

from __future__ import annotations

import base64
import fcntl
import json
import os
import pty
import queue
import select
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path
from typing import Any
from unittest.mock import MagicMock, patch

TESTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TESTS_DIR.parent
BIN = REPO_ROOT / "target" / "debug" / "kitty-herdr"
sys.path.insert(0, str(TESTS_DIR))
sys.path.insert(0, str(REPO_ROOT / "kitty"))

from _bin import find_test_binary
from herdr.common import SessionKey, encode_hub_snapshot_dcs
from herdr.drop import parse_uri_list_paths, quote_paste_paths
from herdr.layout import materialize_session_plan
from herdr.rpc import HcEventSubscriber, HerdrClient
from herdr.transport import DaemonTransport

FRAME_HDR = struct.Struct("<IBI")


def _send_frame(conn: socket.socket, ch: int, kind: int, payload: bytes) -> None:
    conn.sendall(FRAME_HDR.pack(ch, kind, len(payload)) + payload)


class FakeKittyPeerBoss:
    """Simulates Kitty's C KittyPeerMon (child_monitor.inject_peer) + main-loop dispatch."""

    def __init__(self) -> None:
        self._peer_seq = 0
        self._stop = threading.Event()
        self._threads: list[threading.Thread] = []
        self._main_q: queue.Queue[tuple[bytes, int, bool]] = queue.Queue()
        self.wake_frames = 0
        self.timers: dict[int, tuple[float, Any]] = {}
        self._timer_seq = 0
        self.child_monitor = self

    def inject_peer(self, fd: int) -> int:
        self._peer_seq += 1
        peer_id = self._peer_seq
        t = threading.Thread(
            target=self._pump_peer, args=(fd, peer_id), daemon=True
        )
        self._threads.append(t)
        t.start()
        return peer_id

    def _pump_peer(self, fd: int, peer_id: int) -> None:
        sock = socket.fromfd(fd, socket.AF_UNIX, socket.SOCK_STREAM)
        os.close(fd)
        sock.settimeout(0.05)
        buf = bytearray()
        prefix = b"\x1bP@kitty-cmd{"
        try:
            while not self._stop.is_set():
                try:
                    chunk = sock.recv(4096)
                except TimeoutError:
                    continue
                except OSError:
                    break
                if not chunk:
                    self._main_q.put((b"peer_death", peer_id, True))
                    return
                buf.extend(chunk)
                while buf.startswith(prefix):
                    end = buf.find(b"\x1b\\", len(prefix))
                    if end < 0:
                        break
                    frame = bytes(buf[: end + 2])
                    del buf[: end + 2]
                    self.wake_frames += 1
                    self._main_q.put((frame, peer_id, True))
        finally:
            sock.close()

    def pump_main_loop(self, timeout: float = 0.05) -> None:
        """Deliver queued KittyPeerMon messages on the owning main thread."""
        try:
            item = self._main_q.get(timeout=timeout)
        except queue.Empty:
            return
        self.peer_message_received(*item)
        while True:
            try:
                item = self._main_q.get_nowait()
            except queue.Empty:
                break
            self.peer_message_received(*item)

    def peer_message_received(
        self, msg_bytes: bytes, peer_id: int, is_remote_control: bool
    ) -> Any:
        return None

    def add_timer(self, cb: Any, delay: float, repeats: bool = False) -> int:
        self._timer_seq += 1
        self.timers[self._timer_seq] = (time.monotonic() + delay, cb)
        return self._timer_seq

    def remove_timer(self, tid: int) -> None:
        self.timers.pop(tid, None)

    def pump_due_timers(self) -> int:
        now = time.monotonic()
        due = [
            (tid, cb)
            for tid, (fire_at, cb) in list(self.timers.items())
            if fire_at <= now
        ]
        for tid, cb in due:
            if self.timers.pop(tid, None) is not None:
                cb(tid)
        return len(due)

    def close(self) -> None:
        self._stop.set()
        for t in self._threads:
            t.join(timeout=1.0)


class MockHerdrCore:
    def __init__(self, sock_path: Path) -> None:
        self.sock_path = sock_path
        self.doc_version = 1
        self.doc_val: dict[str, Any] = {
            "detached": {
                "active_tab_index": 0,
                "tabs": [
                    {
                        "title": "editor",
                        "layout": "splits",
                        "enabled_layouts": ["splits", "stack"],
                        "layout_state": None,
                        "active_hc_id": "t2",
                        "windows": [{"hc_id": "t2", "kitty_window_id": 10}],
                    }
                ],
            }
        }
        self.conflict_once = True
        self.terminal_list_calls = 0
        self.terminal_get_calls = 0
        self.doc_set_calls = 0
        self.labeled: list[tuple[str, dict[str, Any]]] = []
        self.killed: list[str] = []
        self.removed: list[str] = []
        self.puts: list[tuple[str, str, bytes]] = []
        self.runs: list[dict[str, Any]] = []
        self._ev_lock = threading.Lock()
        self._ev_conn: socket.socket | None = None
        self._ev_seq = 12
        self._stop = threading.Event()
        self._srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._srv.bind(str(sock_path))
        self._srv.listen(8)
        self._srv.settimeout(0.2)
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def _send(self, conn: socket.socket, ch: int, kind: int, payload: bytes) -> None:
        with self._ev_lock:
            _send_frame(conn, ch, kind, payload)

    def push_status_event(
        self,
        terminal: str,
        status: dict[str, Any],
        *,
        status_ms: int | None = None,
    ) -> None:
        with self._ev_lock:
            conn = self._ev_conn
            assert conn is not None, "events.subscribe has not established a stream"
            self._ev_seq += 1
            data: dict[str, Any] = {"status": status}
            if status_ms is not None:
                data["status_ms"] = status_ms
            ev = {
                "jsonrpc": "2.0",
                "method": "event",
                "params": {
                    "seq": self._ev_seq,
                    "type": "status",
                    "terminal": terminal,
                    "data": data,
                },
            }
            _send_frame(conn, 7, 0, (json.dumps(ev) + "\n").encode("utf-8"))

    def push_foreground_event(
        self,
        terminal: str,
        argv: list[str] | None,
        *,
        cwd: str | None = None,
    ) -> None:
        with self._ev_lock:
            conn = self._ev_conn
            assert conn is not None, "events.subscribe has not established a stream"
            self._ev_seq += 1
            data: dict[str, Any] = {}
            if argv is not None:
                data["pid"] = 777
                data["name"] = argv[0] if argv else ""
                data["argv"] = argv
            if cwd is not None:
                data["cwd"] = cwd
            ev = {
                "jsonrpc": "2.0",
                "method": "event",
                "params": {
                    "seq": self._ev_seq,
                    "type": "foreground",
                    "terminal": terminal,
                    "data": data,
                },
            }
            _send_frame(conn, 7, 0, (json.dumps(ev) + "\n").encode("utf-8"))

    def close(self) -> None:
        self._stop.set()
        self._thread.join(timeout=2.0)
        self._srv.close()

    def _run(self) -> None:
        while not self._stop.is_set():
            try:
                conn, _ = self._srv.accept()
            except TimeoutError:
                continue
            except OSError:
                break
            t = threading.Thread(target=self._serve_conn, args=(conn,), daemon=True)
            t.start()

    def _serve_conn(self, conn: socket.socket) -> None:
        try:
            with conn:
                conn.settimeout(0.2)
                buf = bytearray()
                while not self._stop.is_set() and b"\n" not in buf:
                    try:
                        chunk = conn.recv(4096)
                    except TimeoutError:
                        continue
                    except OSError:
                        return
                    if not chunk:
                        return
                    buf.extend(chunk)
                if b"\n" not in buf:
                    return
                nl = buf.index(b"\n")
                hello = json.loads(buf[:nl].decode("utf-8"))
                del buf[: nl + 1]
                assert hello["method"] == "hello"
                framed = bool((hello.get("params") or {}).get("framed", False))
                hello_reply = {
                    "jsonrpc": "2.0",
                    "id": hello.get("id", 0),
                    "result": {
                        "generation": 1,
                        "framed": framed,
                        "core": {"id": "local-core-id", "name": "workstation"},
                        "features": ["size_control", "put_chunks"],
                    },
                }
                conn.sendall((json.dumps(hello_reply) + "\n").encode("utf-8"))

                if not framed:
                    # Plain line-delimited JSON-RPC (used by `kitty-herdr launch-pane`).
                    while not self._stop.is_set():
                        while b"\n" not in buf:
                            try:
                                chunk = conn.recv(8192)
                            except TimeoutError:
                                continue
                            except OSError:
                                return
                            if not chunk:
                                return
                            buf.extend(chunk)
                        nl = buf.index(b"\n")
                        req = json.loads(buf[:nl].decode("utf-8"))
                        del buf[: nl + 1]
                        reply = self._dispatch_plain(req)
                        conn.sendall((json.dumps(reply) + "\n").encode("utf-8"))
                    return

                while not self._stop.is_set():
                    try:
                        chunk = conn.recv(8192)
                    except TimeoutError:
                        continue
                    except OSError:
                        return
                    if not chunk:
                        return
                    buf.extend(chunk)
                    while len(buf) >= FRAME_HDR.size:
                        ch, kind, length = FRAME_HDR.unpack_from(buf, 0)
                        if len(buf) < FRAME_HDR.size + length:
                            break
                        payload = bytes(buf[FRAME_HDR.size : FRAME_HDR.size + length])
                        del buf[: FRAME_HDR.size + length]
                        if ch != 0 or kind != 0:
                            continue
                        req = json.loads(payload.decode("utf-8"))
                        self._handle_rpc(conn, req)
        except (BrokenPipeError, ConnectionResetError):
            # The boot tests intentionally recycle a daemon with requests in flight.
            return
        finally:
            with self._ev_lock:
                if self._ev_conn is conn:
                    self._ev_conn = None

    def _dispatch_plain(self, req: dict[str, Any]) -> dict[str, Any]:
        rid = req["id"]
        method = req["method"]
        params = req.get("params") or {}
        if method == "terminal.run":
            self.runs.append(params)
            on = params.get("on")
            addr = f"{on}/t99" if on else "t99"
            return {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "address": addr,
                    "title": "remote-shell",
                    "argv": params.get("argv") or ["fish"],
                },
            }
        return {"jsonrpc": "2.0", "id": rid, "result": {}}

    def _handle_rpc(self, conn: socket.socket, req: dict[str, Any]) -> None:
        rid = req["id"]
        method = req["method"]
        params = req.get("params") or {}

        if method == "machine.list":
            reply = {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "machines": [
                        {
                            "name": "vps",
                            "id": "vps-core-id",
                            "host": "vps-host.lan",
                            "state": "connected",
                            "connected_since": 1700000000,
                        }
                    ]
                },
            }
            self._send(conn, 0, 0, json.dumps(reply).encode("utf-8"))
            return

        if method == "events.subscribe":
            reply = {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "channel": 7,
                    "seq": 10,
                    "terminals": [
                        {
                            "address": "t1",
                            "state": "live",
                            "pid": 101,
                            "rm": True,
                            "cwd": "/tmp/work",
                            "argv": ["nvim"],
                            "labels": {"kitty_session": "dev"},
                        },
                        {
                            "address": "t2",
                            "state": "live",
                            "pid": 202,
                            "rm": True,
                            "cwd": "/tmp/other",
                            "argv": ["fish"],
                            "labels": {"kitty_session": "detached"},
                        },
                        {
                            "address": "t4",
                            "state": "live",
                            "pid": 404,
                            "rm": True,
                            "parent": "local-core-id/t1",
                            "cwd": "/tmp/work",
                            "argv": ["cargo", "test"],
                            "labels": {},
                        },
                        {
                            "address": "vps/t1",
                            "state": "live",
                            "pid": 501,
                            "rm": True,
                            "cwd": "/srv/init",
                            "argv": ["bash"],
                            "labels": {"kitty_session": "api"},
                        },
                        {
                            "address": "vps/t3",
                            "state": "live",
                            "pid": 503,
                            "rm": True,
                            "parent": "vps-host.lan/t1",
                            "cwd": "/srv/init",
                            "argv": ["claude"],
                            "labels": {},
                        },
                    ],
                },
            }
            events = [
                {
                    "jsonrpc": "2.0",
                    "method": "event",
                    "params": {
                        "seq": 11,
                        "type": "status",
                        "terminal": "t1",
                        "data": {
                            "status": {
                                "state": "blocked",
                                "kind": "permission",
                                "app": "claude",
                                "title": "Approve tool",
                                "msg": "Run cargo test?",
                            },
                            "status_ms": 1700001000000,
                        },
                    },
                },
                {
                    "jsonrpc": "2.0",
                    "method": "event",
                    "params": {
                        "seq": 12,
                        "type": "foreground",
                        "terminal": "vps/t3",
                        "data": {
                            "pid": 600,
                            "name": "claude",
                            "argv": ["claude"],
                            "cwd": "/srv/remote/app",
                        },
                    },
                },
            ]
            with self._ev_lock:
                self._ev_conn = conn
                self._ev_seq = 12
                _send_frame(conn, 0, 0, json.dumps(reply).encode("utf-8"))
                for ev in events:
                    _send_frame(conn, 7, 0, (json.dumps(ev) + "\n").encode("utf-8"))
            return

        if method == "terminal.list":
            self.terminal_list_calls += 1
            self._send(
                conn,
                0,
                0,
                json.dumps(
                    {"jsonrpc": "2.0", "id": rid, "result": {"machines": [], "terminals": []}}
                ).encode(),
            )
            return

        if method == "terminal.get":
            self.terminal_get_calls += 1
            self._send(
                conn,
                0,
                0,
                json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode(),
            )
            return

        if method == "doc.get":
            self._send(
                conn,
                0,
                0,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": rid,
                        "result": {"version": self.doc_version, "value": self.doc_val},
                    }
                ).encode(),
            )
            return

        if method == "doc.set":
            self.doc_set_calls += 1
            if self.conflict_once:
                self.conflict_once = False
                self.doc_version += 1
                self._send(
                    conn,
                    0,
                    0,
                    json.dumps(
                        {
                            "jsonrpc": "2.0",
                            "id": rid,
                            "error": {
                                "code": -32000,
                                "message": "conflict",
                                "data": {"kind": "conflict", "hint": "retry"},
                            },
                        }
                    ).encode(),
                )
                return
            assert params["version"] == self.doc_version, (
                f"CAS mismatch: got {params['version']}, expected {self.doc_version}"
            )
            self.doc_version += 1
            self.doc_val = params["value"] or {}
            self._send(
                conn,
                0,
                0,
                json.dumps(
                    {"jsonrpc": "2.0", "id": rid, "result": {"version": self.doc_version}}
                ).encode(),
            )
            return

        if method == "terminal.label":
            self.labeled.append((params["terminal"], params["labels"]))
            self._send(
                conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
            )
            return

        if method == "terminal.run":
            self.runs.append(params)
            on = params.get("on")
            idx = 100 + len(self.runs)
            addr = f"{on}/t{idx}" if on else f"t{idx}"
            self._send(
                conn,
                0,
                0,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": rid,
                        "result": {
                            "address": addr,
                            "state": "live",
                            "pid": 9000 + idx,
                            "title": "shell",
                            "labels": params.get("labels") or {},
                            "argv": params.get("argv") or ["fish"],
                        },
                    }
                ).encode(),
            )
            return

        if method == "terminal.put":
            raw = base64.b64decode(params["data"])
            name = params["name"]
            self.puts.append((params["terminal"], name, raw))
            remote_path = f"/tmp/hc-files/{name}"
            self._send(
                conn,
                0,
                0,
                json.dumps(
                    {"jsonrpc": "2.0", "id": rid, "result": {"path": remote_path}}
                ).encode(),
            )
            return

        if method == "terminal.kill":
            self.killed.append(params["terminal"])
            if params["terminal"] == "t_fin":
                self._send(
                    conn,
                    0,
                    0,
                    json.dumps(
                        {
                            "jsonrpc": "2.0",
                            "id": rid,
                            "error": {
                                "code": -32000,
                                "message": "already finished",
                                "data": {"kind": "finished"},
                            },
                        }
                    ).encode(),
                )
            else:
                self._send(
                    conn,
                    0,
                    0,
                    json.dumps(
                        {"jsonrpc": "2.0", "id": rid, "result": {"state": "finished"}}
                    ).encode(),
                )
            return

        if method == "terminal.rm":
            self.removed.append(params["terminal"])
            self._send(
                conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
            )
            return

        self._send(
            conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
        )


def _verify_hub_consumes_snapshot_dcs(
    activity_dcs: bytes, sessions_dcs: bytes
) -> None:
    master_fd, slave_fd = pty.openpty()
    fcntl.ioctl(
        slave_fd,
        termios.TIOCSWINSZ,
        struct.pack("HHHH", 40, 120, 960, 800),
    )
    proc = subprocess.Popen(
        [str(BIN), "hub", "--view", "activity"],
        stdin=slave_fd,
        stdout=slave_fd,
        stderr=subprocess.DEVNULL,
        close_fds=True,
    )
    os.close(slave_fd)
    try:
        ready_needle = b"SetUserVar=hc_act="
        out = bytearray()
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline and ready_needle not in out:
            r, _, _ = select.select([master_fd], [], [], 0.05)
            if r:
                out.extend(os.read(master_fd, 65536))
        assert ready_needle in out, f"Hub never emitted ready OSC: {out!r}"

        # 1. Compact Activity view renders the blocked OSC alert message.
        out.clear()
        os.write(master_fd, activity_dcs)
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            r, _, _ = select.select([master_fd], [], [], 0.05)
            if r:
                out.extend(os.read(master_fd, 65536))
            if b"Run cargo test?" in out:
                break
        assert b"Run cargo test?" in out, (
            f"Hub failed to render daemon activity snapshot: {out!r}"
        )

        # 2. Switching live to Full Hub `sessions` view renders the `vps` Host Bar.
        out.clear()
        os.write(master_fd, sessions_dcs)
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            r, _, _ = select.select([master_fd], [], [], 0.05)
            if r:
                out.extend(os.read(master_fd, 65536))
            if b"vps" in out:
                break
        assert b"vps" in out, f"Hub failed to render machine rail: {out!r}"
    finally:
        proc.terminate()
        proc.wait(timeout=2)
        os.close(master_fd)


def _test_kitty_session_plan(plan: dict[str, Any]) -> None:
    # Use real daemon output, without a running Kitty GUI.
    fake_session = MagicMock()
    with (
        patch("herdr.layout.find_hc_binary", return_value="/bin/hc"),
        patch("herdr.layout.kitty_fdt"),
        patch("herdr.layout.importlib") as modules,
    ):
        modules.import_module.return_value.Session.return_value = fake_session
        session, titles = materialize_session_plan(plan)
    tab = plan["tabs"][0]
    fake_session.set_layout.assert_called_with(tab["layout"])
    fake_session.set_enabled_layouts.assert_called_with(",".join(tab["enabled_layouts"]))
    assert session.num_of_windows_in_definition == session.add_window.call_count
    assert session.num_of_windows_in_definition == plan["pane_count"]
    session.focus_tab.assert_called_once_with(str(plan["active_tab_index"]))
    assert titles["t1"] == ("nvim", "nvim")


def _test_launch_pane(sock: Path, td: Path) -> None:
    fake_bin = td / "bin"
    fake_bin.mkdir()
    hc_script = fake_bin / "hc"
    hc_script.write_text('#!/bin/sh\necho "FAKE_HC:$*"\n', encoding="utf-8")
    hc_script.chmod(hc_script.stat().st_mode | stat.S_IEXEC)

    env = os.environ.copy()
    env["PATH"] = f"{fake_bin}:{env.get('PATH', '')}"
    proc = subprocess.run(
        [
            str(BIN),
            "launch-pane",
            "--machine",
            "vps",
            "--session",
            "api",
            "--cwd",
            "/srv/remote/app",
            "--cols",
            "120",
            "--rows",
            "40",
            "--default-shell",
            "--socket",
            str(sock),
            "--",
            "/usr/bin/login",
            "-fp",
            "user",
        ],
        env=env,
        capture_output=True,
        timeout=5.0,
        check=True,
    )
    out = proc.stdout.decode("utf-8", "replace")
    id_b64 = base64.b64encode(b"vps/t99").decode("ascii")
    sess_b64 = base64.b64encode(b"vps:api").decode("ascii")
    assert f"\x1b]1337;SetUserVar=hc_id={id_b64}\x07" in out, f"missing hc_id OSC: {out!r}"
    assert f"\x1b]1337;SetUserVar=hc_session={sess_b64}\x07" in out, f"missing hc_session OSC: {out!r}"
    assert "\x1b]0;remote-shell\x07" in out, f"missing title OSC: {out!r}"
    assert "FAKE_HC:attach --history 2000 vps/t99" in out, f"missing hc attach exec: {out!r}"


def _test_first_launch_boot_sequences(sock: Path) -> None:
    # A. Real Kitty HerdrEngine path: DaemonTransport(boss=boss) runs request_sync
    #    inside prefix_for_launch BEFORE on_load calls subscribe() + start().
    boss_a = FakeKittyPeerBoss()
    tr_a = DaemonTransport(boss=boss_a, socket_path=sock, daemon_bin=str(BIN))
    cl_a = HerdrClient(tr_a)
    try:
        ev_a = cl_a.event_state("t1")
        assert isinstance(ev_a, dict) and "seeded" in ev_a
        first_pid = tr_a._proc.pid if tr_a._proc is not None else None
        assert first_pid is not None
        assert tr_a._wake_peer_id is not None

        events_a: list[dict[str, Any]] = []
        tr_a.subscribe(events_a.append)
        tr_a.start(
            boss_a,
            add_timer=boss_a.add_timer,
            remove_timer=boss_a.remove_timer,
        )
        # Same daemon reused (zero wasted respawn on cold launch).
        assert tr_a._proc is not None and tr_a._proc.pid == first_pid

        cl_a.sync_kitty_windows(
            [], {}, {}, hub_visible=True, has_bars=True, force_push=True
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and (
            not any(
                e.get("event") == "hub_snapshot" and e.get("snapshot_json")
                for e in events_a
            )
            or not any(e.get("event") != "hub_snapshot" for e in events_a)
        ):
            boss_a.pump_main_loop(0.05)
            boss_a.pump_due_timers()
        assert any(
            e.get("event") == "hub_snapshot" and e.get("snapshot_json")
            for e in events_a
        ), "first-launch hub snapshot stalled (boss in __init__)"
        assert any(e.get("event") != "hub_snapshot" for e in events_a), (
            "expected pre-subscribe daemon events to be preserved and delivered"
        )
        assert boss_a.wake_frames >= 1
        assert not boss_a.timers, f"expected 0 idle timers, got {boss_a.timers}"
    finally:
        tr_a.close()
        boss_a.close()

    # B. Upgrade path: DaemonTransport() created without boss runs request_sync
    #    first, then start(boss) recycles the daemon to attach --notify-sock.
    boss_b = FakeKittyPeerBoss()
    tr_b = DaemonTransport(socket_path=sock, daemon_bin=str(BIN))
    cl_b = HerdrClient(tr_b)
    try:
        ev_b = cl_b.event_state("t1")
        assert isinstance(ev_b, dict) and "seeded" in ev_b
        pre_pid = tr_b._proc.pid if tr_b._proc is not None else None
        assert pre_pid is not None
        assert tr_b._wake_peer_id is None

        events_b: list[dict[str, Any]] = []
        tr_b.subscribe(events_b.append)
        tr_b.start(
            boss_b,
            add_timer=boss_b.add_timer,
            remove_timer=boss_b.remove_timer,
        )
        assert tr_b._proc is not None and tr_b._proc.pid != pre_pid
        assert tr_b._wake_peer_id is not None

        cl_b.sync_kitty_windows(
            [], {}, {}, hub_visible=True, has_bars=True, force_push=True
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and not any(
            e.get("event") == "hub_snapshot" and e.get("snapshot_json")
            for e in events_b
        ):
            boss_b.pump_main_loop(0.05)
            boss_b.pump_due_timers()
        assert any(
            e.get("event") == "hub_snapshot" and e.get("snapshot_json")
            for e in events_b
        ), "upgraded daemon hub snapshot stalled"
        assert boss_b.wake_frames >= 1
        assert not boss_b.timers, f"expected 0 idle timers, got {boss_b.timers}"
    finally:
        tr_b.close()
        boss_b.close()

    # C. Degradation path: inject_peer fails -> automatically arms fallback poll
    #    timer so Hub never hangs waiting for the 8s RPC deadline.
    class FailingPeerBoss(FakeKittyPeerBoss):
        def inject_peer(self, fd: int) -> int:
            raise RuntimeError("inject_peer unavailable")

    boss_c = FailingPeerBoss()
    tr_c = DaemonTransport(boss=boss_c, socket_path=sock, daemon_bin=str(BIN))
    cl_c = HerdrClient(tr_c)
    try:
        events_c: list[dict[str, Any]] = []
        tr_c.subscribe(events_c.append)
        tr_c.start(
            boss_c,
            add_timer=boss_c.add_timer,
            remove_timer=boss_c.remove_timer,
            fallback_poll_interval=0.02,
        )
        assert tr_c._wake_peer_id is None
        cl_c.sync_kitty_windows(
            [], {}, {}, hub_visible=True, has_bars=True, force_push=True
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and not any(
            e.get("event") == "hub_snapshot" and e.get("snapshot_json")
            for e in events_c
        ):
            boss_c.pump_due_timers()
            time.sleep(0.01)
        assert any(
            e.get("event") == "hub_snapshot" and e.get("snapshot_json")
            for e in events_c
        ), "fallback poll did not deliver hub snapshot"
    finally:
        tr_c.close()
        boss_c.close()


def main() -> None:
    global BIN
    BIN = find_test_binary(REPO_ROOT)
    print(f"Testing daemon binary: {BIN}")
    with tempfile.TemporaryDirectory(prefix="kitty-herdr-daemon-e2e.") as td_str:
        td = Path(td_str)
        sock = td / "hc.sock"
        srv = MockHerdrCore(sock)
        fake_boss = FakeKittyPeerBoss()
        attentions: list[dict[str, Any]] = []
        dirty: list[bool] = []
        pushed_snaps: list[tuple[str, bool, str | None, int | None]] = []
        pushed_counts: list[tuple[int, int, int, int]] = []
        pushed_meta: list[dict[str, tuple[str, str, str]]] = []
        transport = DaemonTransport(socket_path=sock, daemon_bin=str(BIN))
        client = HerdrClient(transport)

        def _on_bar_meta(
            cnt: tuple[int, int, int, int],
            meta: dict[str, tuple[str, str, str]] | None,
        ) -> None:
            pushed_counts.append(cnt)
            if meta is not None:
                pushed_meta.append(meta)

        sub = HcEventSubscriber(
            client,
            on_attention=attentions.append,
            on_ui_dirty=dirty.append,
            on_hub_snapshot=lambda sj, sh, vw, tw: pushed_snaps.append(
                (sj, sh, vw, tw)
            ),
            on_bar_meta=_on_bar_meta,
        )
        transport.subscribe(sub.handle_message)
        # Start with KittyPeerMon wakeup (ZERO polling!).
        transport.start(
            fake_boss,
            add_timer=fake_boss.add_timer,
            remove_timer=fake_boss.remove_timer,
        )
        try:
            def _wait_seen_label(addr: str) -> None:
                dl = time.monotonic() + 2.0
                while time.monotonic() < dl and not any(
                    a == addr and "herdr.seen" in lbls for a, lbls in srv.labeled
                ):
                    fake_boss.pump_main_loop(0.05)
                assert any(
                    a == addr and "herdr.seen" in lbls for a, lbls in srv.labeled
                ), f"expected herdr.seen label write for {addr}, got {srv.labeled!r}"

            def _pull_hub_snapshot(
                open_sessions: list[str],
                win_by_hc_id: dict[str, dict[str, Any]],
            ) -> dict[str, Any]:
                pushed_snaps.clear()
                pushed_counts.clear()
                client.sync_kitty_windows(
                    open_sessions,
                    win_by_hc_id,
                    {},
                    hub_visible=False,
                    has_bars=False,
                    force_push=True,
                )
                dl = time.monotonic() + 3.0
                while time.monotonic() < dl and not pushed_snaps:
                    fake_boss.pump_main_loop(0.05)
                assert pushed_snaps, "timed out waiting for 1-hop hub_snapshot push"
                sj, _sh, _vw, _tw = pushed_snaps[-1]
                cnt = pushed_counts[-1] if pushed_counts else (0, 0, 0, 0)
                return {"snapshot_json": sj, "counts": list(cnt)}

            # 1. Zero-poll wakeup delivers attention event & ui_dirty automatically!
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not attentions:
                fake_boss.pump_main_loop(0.05)
            assert len(attentions) == 1, f"expected 1 attention event, got {attentions!r}"
            ev0 = attentions[0]
            assert ev0["addr"] == "t1"
            assert ev0["state"] == "blocked"
            assert ev0["kind"] == "permission"
            assert ev0["app"] == "claude"
            assert ev0["session"] == "dev"
            assert ev0["title"] == "Approve tool"
            assert ev0["msg"] == "Run cargo test?"
            assert ev0["unseen_count"] == 1
            assert True in dirty
            assert fake_boss.wake_frames >= 1, "expected KittyPeerMon wakeup frame"
            assert not fake_boss.timers, f"expected 0 idle timers, got {fake_boss.timers}"

            # 2. In-RAM EventLines event_state + remote CWD (ZERO terminal.get RPCs!)
            st_local = client.event_state("t1")
            assert st_local["session"] == "dev"
            assert not st_local["lost_or_restarted"]
            assert st_local["cwd"] == "/tmp/work"

            st_remote = client.event_state("vps/t3")
            assert st_remote["cwd"] == "/srv/remote/app"
            assert srv.terminal_get_calls == 0, "expected 0 terminal.get RPCs"

            # 3. MirrorSync CAS save with conflict retry + coalescing + doc verification
            snap = {
                "active_tab_index": 0,
                "tabs": [
                    {
                        "title": "main",
                        "layout": "splits",
                        "enabled_layouts": ["splits", "stack"],
                        "layout_state": None,
                        "active_hc_id": "t1",
                        "windows": [{"hc_id": "t1", "kitty_window_id": 5}],
                    }
                ],
            }
            assert client.save_snapshot(SessionKey(None, "dev"), snap, touch=True) is True
            assert client.save_snapshot(SessionKey(None, "dev"), snap, touch=False) is False
            assert srv.doc_val["dev"]["tabs"][0]["title"] == "main"
            assert client.plan_open_session(None, "dev")["tabs"][0]["title"] == "main"

            scratch = SessionKey(None, "scratch")
            client.save_snapshot_notify(scratch, snap)
            client.drop_snapshot(scratch)
            assert "scratch" not in srv.doc_val and "dev" in srv.doc_val

            # 4. 1-hop Hub snapshot push -> 0 terminal.list RPCs + live_for parent fix + pre-encoded snapshot_json!
            snap_res = _pull_hub_snapshot(
                ["dev"],
                {
                    "t1": {
                        "window_id": 5,
                        "tab_title": "code",
                        "window_title": "nvim",
                        "session": "dev",
                    }
                },
            )
            assert srv.terminal_list_calls == 0, (
                f"expected 0 terminal.list RPCs with EventLines, got {srv.terminal_list_calls}"
            )
            assert snap_res["counts"] == [0, 1, 0, 0], (
                f"expected [0, 1, 0, 0], got {snap_res['counts']!r}"
            )
            assert isinstance(snap_res["snapshot_json"], str)
            parsed_snap = json.loads(snap_res["snapshot_json"])
            assert parsed_snap["session_tabs"]["detached"][0]["panes"] == ["t2"]
            assert parsed_snap["session_tabs"]["detached"][0]["active_hc_id"] == "t2"
            # Verify local core_id parent normalization (t4 -> t1 -> session "dev")
            dev_panes = {p["hc_id"] for p in parsed_snap["session_panes"]["dev"]}
            assert "t4" in dev_panes, f"t4 missing normalized local parent: {dev_panes}"
            # Verify remote host parent normalization (vps/t3 -> vps/t1 -> session "vps:api")
            api_panes = {p["hc_id"] for p in parsed_snap["session_panes"]["vps:api"]}
            assert "vps/t3" in api_panes, f"vps/t3 missing normalized host parent: {api_panes}"
            # Verify status_since_ms & unseen on blocked t1
            osc_t1 = next(e for e in parsed_snap["entries"] if e["hc_id"] == "t1")
            assert osc_t1["status_since_ms"] == 1700001000000
            assert osc_t1["unseen"] is True

            activity_dcs = encode_hub_snapshot_dcs(
                snap_res["snapshot_json"],
                shown=True,
                view="activity",
                current_session="dev",
            )
            sessions_dcs = encode_hub_snapshot_dcs(
                snap_res["snapshot_json"],
                shown=True,
                view="sessions",
                current_session="dev",
            )
            _verify_hub_consumes_snapshot_dcs(activity_dcs, sessions_dcs)

            # 5. Attention events (blocked/error/done + (state, status_since_ms) dedupe),
            #    next_attention priority (blocked > error > done, newest first, exclude_addr),
            #    and mark_seen clearing unseen & updating next_attention / unseen_count.
            # Ensure machine.list has loaded so remote parent host normalization is active.
            assert client.lookup_machine("vps") is not None

            # Duplicate (state="blocked", status_ms=1700001000000) on t1 must be deduped.
            srv.push_status_event(
                "t1",
                {
                    "state": "blocked",
                    "kind": "permission",
                    "app": "claude",
                    "title": "Approve tool",
                    "msg": "Still waiting",
                },
                status_ms=1700001000000,
            )
            # Error on vps/t3 (resolved via host parent vps-host.lan/t1 -> session "vps:api").
            srv.push_status_event(
                "vps/t3",
                {
                    "state": "error",
                    "kind": "crash",
                    "app": "codex",
                    "title": "Build failed",
                    "msg": "exit 1",
                },
                status_ms=1700002000000,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and len(attentions) < 2:
                fake_boss.pump_main_loop(0.05)
            assert len(attentions) == 2, (
                f"duplicate (state, status_since_ms) should be deduped: {attentions!r}"
            )
            ev1 = attentions[1]
            assert ev1["addr"] == "vps/t3"
            assert ev1["state"] == "error"
            assert ev1["kind"] == "crash"
            assert ev1["app"] == "codex"
            assert ev1["session"] == "vps:api"
            assert ev1["title"] == "Build failed"
            assert ev1["msg"] == "exit 1"
            assert ev1["unseen_count"] == 2

            # Emit done on t2 (older), done on t4 (newer, local parent -> dev),
            # and blocked on vps/t1 (newer blocked than t1).
            srv.push_status_event(
                "t2",
                {
                    "state": "done",
                    "app": "task",
                    "title": "lint",
                    "msg": "ok",
                },
                status_ms=1700003000000,
            )
            srv.push_status_event(
                "t4",
                {
                    "state": "done",
                    "app": "task",
                    "title": "cargo test",
                    "msg": "passed",
                },
                status_ms=1700004000000,
            )
            srv.push_status_event(
                "vps/t1",
                {
                    "state": "blocked",
                    "kind": "input",
                    "app": "claude",
                    "title": "Question",
                    "msg": "Proceed?",
                },
                status_ms=1700005000000,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and len(attentions) < 5:
                fake_boss.pump_main_loop(0.05)
            assert len(attentions) == 5, f"expected 5 attention events, got {attentions!r}"
            assert attentions[2]["addr"] == "t2" and attentions[2]["state"] == "done"
            assert attentions[2]["session"] == "detached" and attentions[2]["unseen_count"] == 3
            assert attentions[3]["addr"] == "t4" and attentions[3]["state"] == "done"
            assert attentions[3]["session"] == "dev" and attentions[3]["unseen_count"] == 4
            assert attentions[4]["addr"] == "vps/t1" and attentions[4]["state"] == "blocked"
            assert attentions[4]["kind"] == "input" and attentions[4]["session"] == "vps:api"
            assert attentions[4]["unseen_count"] == 5

            # next_attention: blocked > error > done, newest status_since_ms first, exclude_addr supported.
            assert client.next_attention() == {
                "addr": "vps/t1",
                "session": "vps:api",
                "state": "blocked",
                "unseen_count": 5,
            }
            assert client.next_attention(exclude_addr="vps/t1") == {
                "addr": "t1",
                "session": "dev",
                "state": "blocked",
                "unseen_count": 5,
            }

            # mark_seen clears unseen, writes labels["herdr.seen"], and updates next_attention / unseen_count.
            client.mark_seen("vps/t1")
            _wait_seen_label("vps/t1")
            assert client.next_attention() == {
                "addr": "t1",
                "session": "dev",
                "state": "blocked",
                "unseen_count": 4,
            }

            client.mark_seen("t1")
            _wait_seen_label("t1")
            # error (1700002000000) beats done (1700004000000) even though done is newer.
            assert client.next_attention() == {
                "addr": "vps/t3",
                "session": "vps:api",
                "state": "error",
                "unseen_count": 3,
            }

            snap_res2 = _pull_hub_snapshot(
                ["dev"],
                {"t1": {"window_id": 5, "tab_title": "code", "window_title": "nvim", "session": "dev"}},
            )
            osc_t1_after = next(
                e for e in json.loads(snap_res2["snapshot_json"])["entries"] if e["hc_id"] == "t1"
            )
            assert osc_t1_after["unseen"] is False

            client.mark_seen("vps/t3")
            _wait_seen_label("vps/t3")
            # Newer done (t4 @ 1700004000000) beats older done (t2 @ 1700003000000).
            assert client.next_attention() == {
                "addr": "t4",
                "session": "dev",
                "state": "done",
                "unseen_count": 2,
            }

            client.mark_seen("t4")
            _wait_seen_label("t4")
            assert client.next_attention() == {
                "addr": "t2",
                "session": "detached",
                "state": "done",
                "unseen_count": 1,
            }
            # Excluding the only unseen pane falls back to still-active attention panes (`vps/t1`).
            assert client.next_attention(exclude_addr="t2") == {
                "addr": "vps/t1",
                "session": "vps:api",
                "state": "blocked",
                "unseen_count": 1,
            }

            client.mark_seen("t2")
            _wait_seen_label("t2")
            # All attention panes are seen (`unseen_count: 0`), yet ctrl+; still jumps to active ones.
            assert client.next_attention() == {
                "addr": "vps/t1",
                "session": "vps:api",
                "state": "blocked",
                "unseen_count": 0,
            }
            assert client.next_attention(exclude_addr="vps/t1") == {
                "addr": "t1",
                "session": "dev",
                "state": "blocked",
                "unseen_count": 0,
            }

            # Remote mark_seen must stay anchored to the remote terminal's clock domain
            # (`1700005000000`, not local wall clock) so a subsequent working -> blocked
            # rerun on a lagging remote host re-fires Attention and restores the Hub unseen dot.
            vps_seen = next(
                lbls["herdr.seen"]
                for a, lbls in srv.labeled
                if a == "vps/t1" and "herdr.seen" in lbls
            )
            assert vps_seen == "1700005000000", (
                f"expected remote herdr.seen anchored to remote status_ms, got {vps_seen!r}"
            )
            srv.push_status_event(
                "vps/t1",
                {"state": "working", "app": "opencode", "title": "Fix bug"},
                status_ms=1700006000000,
            )
            srv.push_status_event(
                "vps/t1",
                {
                    "state": "blocked",
                    "kind": "permission",
                    "app": "opencode",
                    "title": "Fix bug",
                    "msg": "Run cargo test?",
                },
                status_ms=1700007000000,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and len(attentions) < 6:
                fake_boss.pump_main_loop(0.05)
            assert len(attentions) == 6, (
                f"expected remote rerun to fire Attention, got {attentions!r}"
            )
            assert attentions[5]["addr"] == "vps/t1"
            assert attentions[5]["state"] == "blocked"
            assert attentions[5]["app"] == "opencode"
            assert attentions[5]["unseen_count"] == 1

            snap_res3 = _pull_hub_snapshot(
                ["dev"],
                {"t1": {"window_id": 5, "tab_title": "code", "window_title": "nvim", "session": "dev"}},
            )
            osc_vps_after = next(
                e for e in json.loads(snap_res3["snapshot_json"])["entries"] if e["hc_id"] == "vps/t1"
            )
            assert osc_vps_after["state"] == "blocked"
            assert osc_vps_after["unseen"] is True

            # 6. Remote file & screenshot upload (`put_files`) + dir refusal + unlink_after
            ok_file = td / "my shot's.png"
            ok_file.write_bytes(b"\x89PNGfake-image-data")
            sub_dir = td / "folder"
            sub_dir.mkdir()
            put_res: dict[str, Any] = {}
            put_err: list[Exception] = []
            client.put_files_async(
                "vps/t3",
                [str(ok_file), str(sub_dir)],
                unlink_after=False,
                on_reply=lambda r: put_res.update(r),
                on_error=put_err.append,
            )
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not put_res and not put_err:
                fake_boss.pump_main_loop(0.05)
            assert not put_err, f"put_files failed: {put_err}"
            assert put_res["paths"] == ["/tmp/hc-files/my shot's.png"]
            assert quote_paste_paths(put_res["paths"]) == "'/tmp/hc-files/my shot'\\''s.png' "
            assert len(put_res["refused"]) == 1 and put_res["refused"][0]["name"] == "folder"
            assert ok_file.exists()
            assert srv.puts == [("vps/t3", "my shot's.png", b"\x89PNGfake-image-data")]

            tmp_img = td / "clip.png"
            tmp_img.write_bytes(b"\x89PNGclip")
            put_res2: dict[str, Any] = {}
            client.put_files_async(
                "vps/t3",
                [str(tmp_img)],
                unlink_after=True,
                on_reply=lambda r: put_res2.update(r),
            )
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not put_res2:
                fake_boss.pump_main_loop(0.05)
            assert put_res2["paths"] == ["/tmp/hc-files/clip.png"]
            assert not tmp_img.exists(), "expected unlink_after=True to remove temp file"

            # Verify local URI parsing & control-char rejection helper
            assert parse_uri_list_paths(b"file:///tmp/a%20b.png\r\n") == ["/tmp/a b.png"]
            assert quote_paste_paths(["/tmp/a b.png"]) == "'/tmp/a b.png' "
            assert quote_paste_paths(["/tmp/bad\nname"]) is None

            # 7. Non-blocking remote `kitty-herdr launch-pane`
            _test_launch_pane(sock, td)
            assert srv.runs and srv.runs[0]["on"] == "vps"
            assert srv.runs[0]["argv"] == []
            assert srv.runs[0]["keep"] is True
            assert srv.runs[0]["cwd"] == "/srv/remote/app"

            # 8. Async store rename + terminal_kill (finished -> rm) + store delete
            renamed_box: list[SessionKey] = []
            client.rename_session_async(
                SessionKey(None, "dev"), "work", on_reply=renamed_box.append
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not renamed_box:
                fake_boss.pump_main_loop(0.05)
            assert renamed_box == [SessionKey(None, "work")]
            assert ("t1", {"kitty_session": "work"}) in srv.labeled

            killed_fin: list[bool] = []
            client.terminal_kill_async(
                "t_fin", on_reply=lambda _r: killed_fin.append(True)
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not killed_fin:
                fake_boss.pump_main_loop(0.05)
            assert killed_fin and "t_fin" in srv.killed and "t_fin" in srv.removed

            deleted_detached: list[bool] = []
            client.delete_session_async(
                SessionKey(None, "detached"),
                on_reply=lambda _r: deleted_detached.append(True),
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not deleted_detached:
                fake_boss.pump_main_loop(0.05)
            assert deleted_detached and "t2" in srv.killed and "t2" in srv.removed
            assert "detached" not in srv.doc_val

            # 8b. Fast async create_session + eager EventLines + parallel terminal_kill_many
            list_calls_before = srv.terminal_list_calls
            created_res: dict[str, Any] = {}
            client.create_session_async(
                "",
                "alpha",
                open_sessions=["work"],
                on_reply=lambda r: created_res.update(r),
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not created_res:
                fake_boss.pump_main_loop(0.05)
            created_addr = created_res.get("address", "")
            assert created_addr, f"create_session_async returned no address: {created_res}"
            assert srv.runs[-1]["on"] is None

            # No open_sessions hint: the local terminal listing must catch the duplicate.
            run_count = len(srv.runs)
            try:
                transport.request_sync("create_session", {"machine": "", "name": "alpha"})
            except ValueError as exc:
                assert "already exists" in str(exc)
            else:
                raise AssertionError("Empty machine bypassed the local session check")
            assert len(srv.runs) == run_count

            tab = transport.request_sync(
                "spawn_detached_tab", {"machine": "", "name": "alpha"}
            )
            assert srv.runs[-1]["on"] is None
            assert srv.terminal_list_calls == list_calls_before, (
                "create_session_async should check EventLines in RAM with 0 terminal.list RPCs"
            )
            snap_after_create = _pull_hub_snapshot([], {})
            parsed_create = json.loads(snap_after_create["snapshot_json"])
            assert "alpha" in parsed_create["session_panes"], (
                f"expected eager EventLines to include alpha immediately: {parsed_create['session_panes'].keys()}"
            )

            assert [t["panes"] for t in parsed_create["session_tabs"]["alpha"]] == [
                [created_addr], [tab["address"]]
            ]
            kill_done: list[bool] = []
            client.terminal_kill_many_async(
                [created_addr, tab["address"], "t4"],
                on_reply=lambda _r: kill_done.append(True),
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not kill_done:
                fake_boss.pump_main_loop(0.05)
            assert kill_done and created_addr in srv.killed and "t4" in srv.killed
            snap_after_kill = _pull_hub_snapshot([], {})
            parsed_kill = json.loads(snap_after_kill["snapshot_json"])
            assert "alpha" not in parsed_kill["session_panes"], (
                "expected eager EventLines removal to prune alpha immediately"
            )

            # 8c. E2E: 1-hop snapshot push, RAM lookups & Rust planning, claim_startup
            pushed_snaps.clear()
            pushed_counts.clear()
            client.sync_kitty_windows(
                ["work"],
                {
                    "t1": {
                        "window_id": 5,
                        "tab_title": "code",
                        "window_title": "nvim",
                        "session": "work",
                    }
                },
                {},
                hub_visible=True,
                has_bars=True,
                force_push=True,
                shown=True,
                view="sessions",
                target_wid=77,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not pushed_snaps:
                fake_boss.pump_main_loop(0.05)
            assert pushed_snaps, "expected 1-hop hub_snapshot push from sync_kitty_windows"
            sj, sh, vw, tw = pushed_snaps[-1]
            cnt = pushed_counts[-1] if pushed_counts else ()
            assert len(cnt) == 4 and sh is True and vw == "sessions" and tw == 77
            assert "work" in json.loads(sj)["session_panes"]

            # RAM lookups & planning (0 terminal.list RPCs)
            list_before_plan = srv.terminal_list_calls
            mach = client.lookup_machine("vps")
            assert mach is not None and mach.get("host") == "vps-host.lan"
            t1_info = client.terminal_info("t1", session="work")
            assert t1_info is not None and t1_info.get("cwd") == "/tmp/work"
            assert t1_info.get("default_title") == "nvim"
            assert client.is_stream_loss(None, "t1") is False
            picked = client.pick_new_session_key(None, open_sessions=["work"])
            assert picked.get("name") and picked["name"] != "work"
            repl = client.plan_host_replacement("work", open_sessions=["work"])
            assert repl == "vps:api", f"expected 'vps:api', got {repl!r}"
            plan = client.plan_open_session(None, "work")
            assert plan.get("tabs") and plan["tabs"][0]["panes"][0]["hc_id"] == "t1"
            _test_kitty_session_plan(plan)
            startup = client.claim_startup()
            assert startup is not None and startup.get("kind") in (
                "single",
                "multi_direct",
                "multi",
            ), f"unexpected claim_startup result: {startup!r}"
            assert srv.terminal_list_calls == list_before_plan, (
                "planning ops should run from EventLines RAM with 0 terminal.list RPCs"
            )

            # Daemon-owned terminal_run title resolution & plan_recovery resync planning
            spawned = client.terminal_run(
                machine=None,
                name="work",
                session="work",
                argv=["/bin/sh", "-c", "cargo   check"],
                cwd="/tmp/work",
                size=(100, 30),
                keep=False,
                rm=True,
            )
            assert spawned.get("address"), f"missing spawned address: {spawned!r}"
            assert spawned.get("default_title") == "cargo check", (
                f"expected Rust argv title 'cargo check', got {spawned!r}"
            )
            assert spawned.get("initial_title") == "shell"
            assert srv.runs[-1]["size"] == {"cols": 100, "rows": 30}
            assert srv.runs[-1]["keep"] is False

            shells: list[Any] = []
            client.terminal_run_async(
                machine="vps", name="api", argv=None,
                on_reply=shells.append, on_error=shells.append,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not shells:
                fake_boss.pump_main_loop(0.05)
            assert len(shells) == 1 and isinstance(shells[0], dict), shells
            assert srv.runs[-1]["keep"] is True and srv.runs[-1]["rm"] is True
            assert srv.runs[-1]["argv"] == [] and srv.runs[-1]["size"] is None
            assert srv.runs[-1]["labels"] == {"kitty_session": "api"}

            # The mock does not emit a labels event. Acknowledged writes must still
            # be visible in the daemon's event cache.
            addr = shells[0]["address"]
            labeled: list[Any] = []
            client.set_terminal_session_async(
                addr, "  other  ", on_reply=labeled.append, on_error=labeled.append
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not labeled:
                fake_boss.pump_main_loop(0.05)
            assert labeled == [{}], labeled
            assert (addr, {"kitty_session": "other"}) in srv.labeled
            assert client.event_state(addr)["session"] == "other"

            for invalid in ("", "  ", "vps:other", "a\nb", "a\rb"):
                try:
                    transport.request_sync(
                        "set_terminal_session", {"terminal": addr, "name": invalid}
                    )
                except ValueError as exc:
                    assert "Invalid session name" in str(exc)
                else:
                    raise AssertionError(f"Accepted invalid session name: {invalid!r}")
            assert [labels for target, labels in srv.labeled if target == addr] == [
                {"kitty_session": "other"}
            ]
            assert client.event_state(addr)["session"] == "other"

            rec_box: list[Any] = []
            client.plan_recovery_async(
                {"work": ["t1"], "offline:dead": ["offline/t9"]},
                ["vps:api", "offline:dead"],
                on_reply=rec_box.append,
                on_error=rec_box.append,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not rec_box:
                fake_boss.pump_main_loop(0.05)
            assert len(rec_box) == 1 and isinstance(rec_box[0], dict), (
                f"plan_recovery_async failed: {rec_box!r}"
            )
            assert rec_box[0]["reattach"] == [
                {
                    "session": "work",
                    "addr": "t1",
                    "default_title": "nvim",
                    "initial_title": "nvim",
                }
            ], f"unexpected reattach plan: {rec_box[0]!r}"
            assert rec_box[0]["reopen_sessions"] == ["vps:api"], (
                f"unexpected reopen_sessions: {rec_box[0]!r}"
            )
            assert srv.terminal_list_calls == list_before_plan, (
                "plan_recovery_async should run from EventTracker RAM with 0 terminal.list RPCs"
            )

            # 8d. Live `foreground` open/close events push updated pane_meta even when Hub is hidden!
            pushed_meta.clear()
            client.sync_kitty_windows(
                ["work"],
                {
                    "t1": {
                        "window_id": 5,
                        "tab_title": "code",
                        "window_title": "nvim",
                        "session": "work",
                    }
                },
                {},
                hub_visible=False,
                has_bars=True,
                force_push=True,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not pushed_meta:
                fake_boss.pump_main_loop(0.05)
            assert pushed_meta, "expected initial bar snapshot with hub_visible=False, has_bars=True"
            assert pushed_meta[-1].get("t1", ("", "", ""))[1] == "Approve tool", (
                f"expected osc_title for t1 in pane_meta, got {pushed_meta[-1]!r}"
            )

            pushed_meta.clear()
            srv.push_foreground_event(addr, ["gitui"], cwd="/srv/remote/repo")
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not any(
                meta.get(addr, ("", "", ""))[0] == "gitui" for meta in pushed_meta
            ):
                fake_boss.pump_main_loop(0.05)
            assert any(
                meta.get(addr) == ("gitui", "", "/srv/remote/repo")
                for meta in pushed_meta
            ), f"expected live foreground open push while Hub hidden, got {pushed_meta!r}"

            pushed_meta.clear()
            srv.push_foreground_event(addr, None)
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not any(
                meta.get(addr, ("", "", ""))[0] == "fish" for meta in pushed_meta
            ):
                fake_boss.pump_main_loop(0.05)
            assert any(
                meta.get(addr, ("", "", ""))[0] == "fish" for meta in pushed_meta
            ), f"expected live foreground close revert push while Hub hidden, got {pushed_meta!r}"

            assert not fake_boss.timers, f"expected 0 idle timers at end, got {fake_boss.timers}"

            # 9. First-launch sync-before-start & inject_peer fallback regressions
            _test_first_launch_boot_sequences(sock)
            # 10. Hybrid SSH streaming (large >8 MiB file + collision + folder tar + progress)
            #     vs clipboard staging vs non-SSH (`via`) CWD file.write & refusals.
            _test_ssh_and_cwd_transfers(str(BIN))
        finally:
            transport.close()
            fake_boss.close()
            srv.close()
    print(
        "Python Boss (KittyPeerMon 0-poll) -> daemon (1-hop push/plan/startup/attention/next_attention/mark_seen) "
        "-> launch-pane -> transfer (SSH/tar/CWD/staging) -> hub E2E: OK"
    )


def _test_ssh_and_cwd_transfers(bin_path: str) -> None:
    with tempfile.TemporaryDirectory(prefix="herdr-transfer-e2e-") as tmp:
        td = Path(tmp)
        sock = td / "hc.sock"
        remote_cwd = td / "remote_cwd"
        remote_cwd.mkdir()
        via_cwd = td / "via_cwd"
        via_cwd.mkdir()

        # Fake `ssh` executable that strips flags/dest and runs the remote command locally.
        fake_ssh = td / "fake-ssh"
        fake_ssh.write_text(
            "#!/bin/sh\n"
            "while [ \"$#\" -gt 0 ]; do\n"
            "  case \"$1\" in\n"
            "    --) shift; shift; break ;;\n"
            "    -o|-p) shift 2 ;;\n"
            "    *) shift ;;\n"
            "  esac\n"
            "done\n"
            "exec /bin/sh -c \"$1\"\n",
            encoding="utf-8",
        )
        fake_ssh.chmod(0o755)

        class _TransferServer(MockHerdrCore):
            def __init__(self, sock_path: Path) -> None:
                super().__init__(sock_path)
                self.file_writes: list[tuple[str, str, bytes]] = []

            def _handle_rpc(self, conn: socket.socket, req: dict[str, Any]) -> None:
                rid = req["id"]
                method = req["method"]
                params = req.get("params") or {}
                if method == "machine.list":
                    self._send(
                        conn,
                        0,
                        0,
                        json.dumps(
                            {
                                "jsonrpc": "2.0",
                                "id": rid,
                                "result": {
                                    "machines": [
                                        {
                                            "name": "sshbox",
                                            "id": "sshbox-id",
                                            "target": "alice@box.lan:2222",
                                            "host": "box.lan",
                                            "via": False,
                                            "network": False,
                                            "state": "connected",
                                        },
                                        {
                                            "name": "viabox",
                                            "id": "viabox-id",
                                            "target": "fly ssh console",
                                            "host": "fly.internal",
                                            "via": True,
                                            "network": False,
                                            "state": "connected",
                                        },
                                    ]
                                },
                            }
                        ).encode(),
                    )
                    return
                if method == "file.read":
                    target_path = Path(params.get("cwd") or "/") / params["path"]
                    if not target_path.exists():
                        self._send(
                            conn,
                            0,
                            0,
                            json.dumps(
                                {
                                    "jsonrpc": "2.0",
                                    "id": rid,
                                    "error": {
                                        "code": -32000,
                                        "message": "no file",
                                        "data": {"kind": "not_found"},
                                    },
                                }
                            ).encode(),
                        )
                    else:
                        self._send(
                            conn,
                            0,
                            0,
                            json.dumps(
                                {
                                    "jsonrpc": "2.0",
                                    "id": rid,
                                    "result": {"text": "", "first": 1, "last": 0, "lines": 0},
                                }
                            ).encode(),
                        )
                    return
                if method == "file.write":
                    raw = base64.b64decode(params["data"])
                    dst = Path(params.get("cwd") or "/") / params["path"]
                    dst.write_bytes(raw)
                    self.file_writes.append((params.get("on", ""), str(dst), raw))
                    self._send(
                        conn,
                        0,
                        0,
                        json.dumps(
                            {
                                "jsonrpc": "2.0",
                                "id": rid,
                                "result": {"path": str(dst), "bytes": len(raw)},
                            }
                        ).encode(),
                    )
                    return
                if method == "machine.exec":
                    argv = params.get("argv") or []
                    proc = subprocess.run(argv, capture_output=True, check=False)
                    max_out = 8 * 1024 * 1024
                    truncated = len(proc.stdout) > max_out
                    stdout = proc.stdout[:max_out]
                    self._send(
                        conn,
                        0,
                        0,
                        json.dumps(
                            {
                                "jsonrpc": "2.0",
                                "id": rid,
                                "result": {
                                    "code": proc.returncode,
                                    "signal": None,
                                    "stdout": base64.b64encode(stdout).decode("ascii"),
                                    "stderr": base64.b64encode(proc.stderr).decode("ascii"),
                                    "truncated": truncated,
                                    "timed_out": False,
                                    "ms": 5,
                                },
                            }
                        ).encode(),
                    )
                    return
                super()._handle_rpc(conn, req)

        srv = _TransferServer(sock)
        fake_boss = FakeKittyPeerBoss()
        prev_ssh = os.environ.get("KITTY_HERDR_SSH_BIN")
        os.environ["KITTY_HERDR_SSH_BIN"] = str(fake_ssh)
        transport = DaemonTransport(
            boss=fake_boss, socket_path=sock, daemon_bin=bin_path
        )
        client = HerdrClient(transport)
        progress_events: list[dict[str, Any]] = []
        sub = HcEventSubscriber(
            client, on_transfer_progress=progress_events.append
        )
        transport.subscribe(sub.handle_message)
        transport.start(
            fake_boss,
            add_timer=fake_boss.add_timer,
            remove_timer=fake_boss.remove_timer,
        )
        try:
            assert client.lookup_machine("sshbox") is not None

            def _run_put(
                addr: str,
                paths: list[str],
                *,
                cwd: str | None = None,
                unlink_after: bool = False,
                stage_only: bool = False,
            ) -> dict[str, Any]:
                out: dict[str, Any] = {}
                errs: list[Exception] = []
                client.put_files_async(
                    addr,
                    paths,
                    cwd=cwd,
                    unlink_after=unlink_after,
                    stage_only=stage_only,
                    on_reply=out.update,
                    on_error=errs.append,
                )
                dl = time.monotonic() + 10.0
                while time.monotonic() < dl and not out and not errs:
                    fake_boss.pump_main_loop(0.05)
                assert not errs, f"put_files failed: {errs!r}"
                return out

            def _run_stat(machine: str, path: str) -> dict[str, Any]:
                out: dict[str, Any] = {}
                errs: list[Exception] = []
                client.stat_remote_async(
                    machine, path, on_reply=out.update, on_error=errs.append
                )
                dl = time.monotonic() + 10.0
                while time.monotonic() < dl and not out and not errs:
                    fake_boss.pump_main_loop(0.05)
                assert not errs, f"stat_remote failed: {errs!r}"
                return out

            def _run_get(
                machine: str,
                path: str,
                *,
                dest: str = "",
                open_temp: bool = False,
                expect_err: bool = False,
            ) -> tuple[dict[str, Any], list[Exception]]:
                out: dict[str, Any] = {}
                errs: list[Exception] = []
                client.get_file_async(
                    machine,
                    path,
                    dest=dest,
                    open_temp=open_temp,
                    on_reply=out.update,
                    on_error=errs.append,
                )
                dl = time.monotonic() + 10.0
                while time.monotonic() < dl and not out and not errs:
                    fake_boss.pump_main_loop(0.05)
                if not expect_err:
                    assert not errs, f"get_file failed: {errs!r}"
                return out, errs

            # 1. Large (> 8 MiB) real file over SSH -> lands in CWD, emits progress, collision-safe.
            big_file = td / "big.bin"
            big_payload = (b"0123456789abcdef" * 64) * (9 * 1024)  # 9 MiB
            big_file.write_bytes(big_payload)
            progress_events.clear()
            res1 = _run_put("sshbox/t1", [str(big_file)], cwd=str(remote_cwd))
            assert res1["paths"] == [str(remote_cwd / "big.bin")], f"unexpected: {res1!r}"
            assert not res1["refused"]
            assert (remote_cwd / "big.bin").read_bytes() == big_payload
            assert any(
                e["route"] == "ssh" and e["bytes_total"] == len(big_payload)
                for e in progress_events
            ), f"expected SSH progress events: {progress_events!r}"

            # Second drop of same filename gets `-2` suffix without clobbering.
            res2 = _run_put("sshbox/t1", [str(big_file)], cwd=str(remote_cwd))
            assert res2["paths"] == [str(remote_cwd / "big-2.bin")], f"unexpected: {res2!r}"

            # 2. Directory drop over SSH streams tar into CWD.
            folder = td / "my folder"
            (folder / "sub").mkdir(parents=True)
            (folder / "sub" / "hello.txt").write_bytes(b"hello folder")
            res_dir = _run_put("sshbox/t1", [str(folder)], cwd=str(remote_cwd))
            assert res_dir["paths"] == [str(remote_cwd / "my folder")], f"unexpected: {res_dir!r}"
            assert (remote_cwd / "my folder" / "sub" / "hello.txt").read_bytes() == b"hello folder"

            # 3. Clipboard image (`stage_only=True, unlink_after=True`) uses hc staging, not CWD.
            clip = td / "clip.png"
            clip.write_bytes(b"\x89PNGclip")
            res_clip = _run_put(
                "sshbox/t1",
                [str(clip)],
                cwd=None,
                unlink_after=True,
                stage_only=True,
            )
            assert res_clip["paths"] == ["/tmp/hc-files/clip.png"]
            assert not clip.exists()
            assert not (remote_cwd / "clip.png").exists()

            # 4. Non-SSH (`via`) machine: small real file -> file.write into CWD (collision-safe),
            #    while >8 MiB file & folders are cleanly refused.
            small = td / "note.txt"
            small.write_bytes(b"via note")
            (via_cwd / "note.txt").write_bytes(b"existing")
            res_via = _run_put(
                "viabox/t2",
                [str(small), str(big_file), str(folder)],
                cwd=str(via_cwd),
            )
            assert res_via["paths"] == [str(via_cwd / "note-2.txt")], f"unexpected: {res_via!r}"
            assert (via_cwd / "note.txt").read_bytes() == b"existing"
            assert (via_cwd / "note-2.txt").read_bytes() == b"via note"
            refused_names = {r["name"]: r["reason"] for r in res_via["refused"]}
            assert "big.bin" in refused_names and "SSH" in refused_names["big.bin"]
            assert "my folder" in refused_names and "SSH" in refused_names["my folder"]

            # 5. Click-to-download: stat_remote + get_file (SSH 9 MiB file, open_temp, SSH folder tar,
            #    collision-safe local `-2`, and non-SSH `via` binary exec + refusals).
            dl_dir = td / "downloads"
            dl_dir.mkdir()

            st_big = _run_stat("sshbox", str(remote_cwd / "big.bin"))
            assert st_big["kind"] == "file" and st_big["size"] == len(big_payload)
            assert st_big["route"] == "ssh" and st_big["can_download"] is True

            st_dir = _run_stat("sshbox", str(remote_cwd / "my folder"))
            assert st_dir["kind"] == "dir" and st_dir["can_download"] is True

            st_miss = _run_stat("sshbox", str(remote_cwd / "does-not-exist"))
            assert st_miss["kind"] == "missing" and st_miss["can_download"] is False

            progress_events.clear()
            dl_big, _ = _run_get("sshbox", str(remote_cwd / "big.bin"), dest=str(dl_dir))
            assert dl_big["path"] == str(dl_dir / "big.bin")
            assert dl_big["bytes"] == len(big_payload)
            assert (dl_dir / "big.bin").read_bytes() == big_payload
            assert any(
                e["phase"] == "downloading"
                and e["route"] == "ssh"
                and e["bytes_total"] == len(big_payload)
                for e in progress_events
            ), f"expected SSH download progress events: {progress_events!r}"

            # Collision-safe second download gets `-2`.
            dl_big2, _ = _run_get("sshbox", str(remote_cwd / "big.bin"), dest=str(dl_dir))
            assert dl_big2["path"] == str(dl_dir / "big-2.bin")

            # Open action downloads to private kitty-herdr-open-* temp dir.
            dl_open, _ = _run_get("sshbox", str(remote_cwd / "big.bin"), open_temp=True)
            open_path = Path(dl_open["path"])
            open_tdir = Path(dl_open["temp_dir"])
            assert open_tdir.name.startswith("kitty-herdr-open-")
            assert open_path.read_bytes() == big_payload
            for p in (open_path, open_tdir):
                if p.is_file():
                    p.unlink()
                elif p.is_dir():
                    p.rmdir()

            # Folder download streams tar over SSH and preserves nested files (+ collision `-2`).
            dl_folder, _ = _run_get(
                "sshbox", str(remote_cwd / "my folder"), dest=str(dl_dir / "saved folder")
            )
            assert dl_folder["kind"] == "dir"
            assert dl_folder["path"] == str(dl_dir / "saved folder")
            assert (dl_dir / "saved folder" / "sub" / "hello.txt").read_bytes() == b"hello folder"

            dl_folder2, _ = _run_get(
                "sshbox", str(remote_cwd / "my folder"), dest=str(dl_dir / "saved folder")
            )
            assert dl_folder2["path"] == str(dl_dir / "saved folder-2")

            # Non-SSH (`via`) machine: binary <= 8 MiB downloads via machine.exec;
            # > 8 MiB files & folders are cleanly refused in stat_remote and get_file.
            bin_sample = td / "icon.png"
            bin_bytes = b"\x89PNG\r\n\x1a\n\x00\xff\x01binary"
            bin_sample.write_bytes(bin_bytes)
            st_via_ok = _run_stat("viabox", str(bin_sample))
            assert st_via_ok["kind"] == "file" and st_via_ok["route"] == "hc" and st_via_ok["can_download"] is True

            dl_via_ok, _ = _run_get("viabox", str(bin_sample), dest=str(dl_dir))
            assert dl_via_ok["route"] == "hc"
            assert Path(dl_via_ok["path"]).read_bytes() == bin_bytes

            st_via_big = _run_stat("viabox", str(remote_cwd / "big.bin"))
            assert st_via_big["can_download"] is False and "8 MiB" in st_via_big["refusal"]

            st_via_dir = _run_stat("viabox", str(remote_cwd / "my folder"))
            assert st_via_dir["can_download"] is False and "SSH" in st_via_dir["refusal"]

            _, errs_via_dir = _run_get(
                "viabox", str(remote_cwd / "my folder"), dest=str(dl_dir), expect_err=True
            )
            assert errs_via_dir and "SSH" in str(errs_via_dir[0])
        finally:
            if prev_ssh is None:
                os.environ.pop("KITTY_HERDR_SSH_BIN", None)
            else:
                os.environ["KITTY_HERDR_SSH_BIN"] = prev_ssh
            transport.close()
            fake_boss.close()
            srv.close()


if __name__ == "__main__":
    main()
