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

REPO_ROOT = Path(__file__).resolve().parent.parent
BIN = REPO_ROOT / "target" / "release" / "kitty-herdr"
sys.path.insert(0, str(REPO_ROOT / "kitty"))

from herdr.common import SessionKey, encode_hub_snapshot_dcs
from herdr.drop import (
    parse_uri_list_paths,
    validate_and_quote_local_paths,
)
from herdr.rpc import HcEventSubscriber, HerdrClient
from herdr.store import WorkspaceStore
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
        self.peek_resizes: list[tuple[int, int]] = []
        self.peek_facts: list[dict[str, Any]] = []
        self.peek_inputs: list[bytes] = []
        self.peek_closed = False
        self._stop = threading.Event()
        self._srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._srv.bind(str(sock_path))
        self._srv.listen(8)
        self._srv.settimeout(0.2)
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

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
                    if ch == 42:
                        if kind == 0:
                            self.peek_inputs.append(payload)
                        elif kind == 2:
                            self.peek_closed = True
                        elif kind == 3 and len(payload) >= 4:
                            self.peek_resizes.append(struct.unpack("<HH", payload[:4]))
                        elif kind == 5:
                            self.peek_facts.append(json.loads(payload.decode("utf-8")))
                        continue
                    if ch != 0 or kind != 0:
                        continue
                    req = json.loads(payload.decode("utf-8"))
                    self._handle_rpc(conn, req)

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
            _send_frame(conn, 0, 0, json.dumps(reply).encode("utf-8"))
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
                            "rm": False,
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
                            "rm": False,
                            "parent": "vps-host.lan/t1",
                            "cwd": "/srv/init",
                            "argv": ["claude"],
                            "labels": {},
                        },
                    ],
                },
            }
            _send_frame(conn, 0, 0, json.dumps(reply).encode("utf-8"))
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
                                "app": "claude",
                                "title": "Approve tool",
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
            for ev in events:
                _send_frame(conn, 7, 0, (json.dumps(ev) + "\n").encode("utf-8"))
            return

        if method == "terminal.list":
            self.terminal_list_calls += 1
            _send_frame(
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
            _send_frame(
                conn,
                0,
                0,
                json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode(),
            )
            return

        if method == "doc.get":
            _send_frame(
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
                _send_frame(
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
            _send_frame(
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
            _send_frame(
                conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
            )
            return

        if method == "terminal.run":
            self.runs.append(params)
            on = params.get("on")
            idx = 100 + len(self.runs)
            addr = f"{on}/t{idx}" if on else f"t{idx}"
            _send_frame(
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
            _send_frame(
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
                _send_frame(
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
                _send_frame(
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
            _send_frame(
                conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
            )
            return

        if method == "terminal.attach":
            target = params.get("terminal", "")
            if target == "t_done":
                _send_frame(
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
                return
            _send_frame(
                conn,
                0,
                0,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": rid,
                        "result": {"channel": 42, "cols": 111, "rows": 33},
                    }
                ).encode(),
            )
            _send_frame(conn, 42, 7, struct.pack("<HH", 111, 33))
            _send_frame(conn, 42, 0, b"\x1b[36mHELLO_PEEK\x1b[0m\r\n")
            return

        if method == "terminal.read":
            _send_frame(
                conn,
                0,
                0,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": rid,
                        "result": {"text": "TASK_DONE_LINE1\nTASK_DONE_LINE2\n"},
                    }
                ).encode(),
            )
            return

        _send_frame(
            conn, 0, 0, json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode()
        )


def _verify_hub_consumes_snapshot_dcs(dcs_bytes: bytes) -> None:
    master_fd, slave_fd = pty.openpty()
    fcntl.ioctl(
        slave_fd,
        termios.TIOCSWINSZ,
        struct.pack("HHHH", 40, 120, 960, 800),
    )
    proc = subprocess.Popen(
        [str(BIN), "hub", "--view", "inbox"],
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

        out.clear()
        os.write(master_fd, dcs_bytes)
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            r, _, _ = select.select([master_fd], [], [], 0.05)
            if r:
                out.extend(os.read(master_fd, 65536))
            if b"Approve tool" in out and b"vps" in out:
                break
        os.write(master_fd, b"q")
        assert b"Approve tool" in out, f"Hub failed to render daemon snapshot: {out!r}"
        assert b"vps" in out, f"Hub failed to render machine rail: {out!r}"
    finally:
        proc.terminate()
        proc.wait(timeout=2)
        os.close(master_fd)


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
        terms = cl_a.terminals_by_addr()
        assert isinstance(terms, dict)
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

        snap_a: dict[str, Any] = {}
        cl_a.build_hub_snapshot_async(
            [], {}, {}, on_reply=lambda r: snap_a.update(r)
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and (not snap_a or not events_a):
            boss_a.pump_main_loop(0.05)
            boss_a.pump_due_timers()
        assert snap_a.get("snapshot_json"), "first-launch hub snapshot stalled (boss in __init__)"
        assert events_a, "expected pre-subscribe daemon events to be preserved and delivered"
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
        terms = cl_b.terminals_by_addr()
        assert isinstance(terms, dict)
        pre_pid = tr_b._proc.pid if tr_b._proc is not None else None
        assert pre_pid is not None
        assert tr_b._wake_peer_id is None

        tr_b.start(
            boss_b,
            add_timer=boss_b.add_timer,
            remove_timer=boss_b.remove_timer,
        )
        assert tr_b._proc is not None and tr_b._proc.pid != pre_pid
        assert tr_b._wake_peer_id is not None

        snap_b: dict[str, Any] = {}
        cl_b.build_hub_snapshot_async(
            [], {}, {}, on_reply=lambda r: snap_b.update(r)
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and not snap_b:
            boss_b.pump_main_loop(0.05)
            boss_b.pump_due_timers()
        assert snap_b.get("snapshot_json"), "upgraded daemon hub snapshot stalled"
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
        tr_c.start(
            boss_c,
            add_timer=boss_c.add_timer,
            remove_timer=boss_c.remove_timer,
            fallback_poll_interval=0.02,
        )
        assert tr_c._wake_peer_id is None
        snap_c: dict[str, Any] = {}
        cl_c.build_hub_snapshot_async(
            [], {}, {}, on_reply=lambda r: snap_c.update(r)
        )
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and not snap_c:
            boss_c.pump_due_timers()
            time.sleep(0.01)
        assert snap_c.get("snapshot_json"), "fallback poll did not deliver hub snapshot"
    finally:
        tr_c.close()
        boss_c.close()


def main() -> None:
    assert BIN.is_file(), f"Build release binary first: {BIN}"
    with tempfile.TemporaryDirectory(prefix="kitty-herdr-daemon-e2e.") as td_str:
        td = Path(td_str)
        sock = td / "hc.sock"
        srv = MockHerdrCore(sock)
        fake_boss = FakeKittyPeerBoss()
        bells: list[str] = []
        dirty: list[bool] = []
        pushed_snaps: list[tuple[str, tuple[int, int, int, int], bool, str | None, int | None]] = []
        peek_events: list[dict[str, Any]] = []
        transport = DaemonTransport(socket_path=sock, daemon_bin=str(BIN))
        client = HerdrClient(transport)
        store = WorkspaceStore(client)
        sub = HcEventSubscriber(
            client,
            on_bell=bells.append,
            on_ui_dirty=dirty.append,
            on_hub_snapshot=lambda sj, cnt, sh, vw, tw: pushed_snaps.append(
                (sj, cnt, sh, vw, tw)
            ),
            on_peek=peek_events.append,
        )
        transport.subscribe(sub.handle_message)
        # Start with KittyPeerMon wakeup (ZERO polling!).
        transport.start(
            fake_boss,
            add_timer=fake_boss.add_timer,
            remove_timer=fake_boss.remove_timer,
        )
        try:
            # 1. Zero-poll wakeup delivers urgent bell & ui_dirty automatically!
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not bells:
                fake_boss.pump_main_loop(0.05)
            assert bells == ["t1"], f"expected ['t1'], got {bells}"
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

            # 3. MirrorSync CAS save with conflict retry + coalescing + get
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
            assert store.save_snapshot(SessionKey(None, "dev"), snap, touch=True) is True
            assert store.save_snapshot(SessionKey(None, "dev"), snap, touch=False) is False
            got = store.get_snapshot(SessionKey(None, "dev"))
            assert got is not None and got["tabs"][0]["title"] == "main"

            # 4. Async Hub snapshot build -> 0 terminal.list RPCs + live_for parent fix + pre-encoded snapshot_json!
            snap_res: dict[str, Any] = {}
            snap_err: list[Exception] = []
            client.build_hub_snapshot_async(
                ["dev"],
                {
                    "t1": {
                        "window_id": 5,
                        "tab_title": "code",
                        "window_title": "nvim",
                        "session": "dev",
                    }
                },
                {},
                on_reply=lambda r: snap_res.update(r),
                on_error=snap_err.append,
            )
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not snap_res and not snap_err:
                fake_boss.pump_main_loop(0.05)
            assert not snap_err, f"build_hub_snapshot failed: {snap_err}"
            assert srv.terminal_list_calls == 0, (
                f"expected 0 terminal.list RPCs with EventLines, got {srv.terminal_list_calls}"
            )
            assert snap_res["counts"] == [0, 1, 2, 0], (
                f"expected [0, 1, 2, 0], got {snap_res['counts']!r}"
            )
            assert isinstance(snap_res["snapshot_json"], str)
            parsed_snap = json.loads(snap_res["snapshot_json"])
            assert parsed_snap["session_tabs"]["detached"][0]["title"] == "editor"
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

            dcs = encode_hub_snapshot_dcs(
                snap_res["snapshot_json"], shown=True, view="inbox", current_session="dev"
            )
            _verify_hub_consumes_snapshot_dcs(dcs)

            # 5. mark_seen clears unseen and writes labels["herdr.seen"]
            client.mark_seen("t1")
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not any(
                addr == "t1" and "herdr.seen" in lbls for addr, lbls in srv.labeled
            ):
                fake_boss.pump_main_loop(0.05)
            assert any(addr == "t1" and "herdr.seen" in lbls for addr, lbls in srv.labeled)

            snap_res2: dict[str, Any] = {}
            client.build_hub_snapshot_async(
                ["dev"],
                {"t1": {"window_id": 5, "tab_title": "code", "window_title": "nvim", "session": "dev"}},
                {},
                on_reply=lambda r: snap_res2.update(r),
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not snap_res2:
                fake_boss.pump_main_loop(0.05)
            osc_t1_after = next(
                e for e in json.loads(snap_res2["snapshot_json"])["entries"] if e["hc_id"] == "t1"
            )
            assert osc_t1_after["unseen"] is False

            # 6. 2A Remote file & screenshot upload (`put_files`) + dir refusal + unlink_after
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
            assert put_res["quoted"] == "'/tmp/hc-files/my shot'\\''s.png' "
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
            assert validate_and_quote_local_paths(["/tmp/a b.png"]) == "'/tmp/a b.png' "
            assert validate_and_quote_local_paths(["/tmp/bad\nname"]) is None

            # 7. Non-blocking remote `kitty-herdr launch-pane`
            _test_launch_pane(sock, td)
            assert srv.runs and srv.runs[0]["on"] == "vps"
            assert srv.runs[0]["argv"] == []
            assert srv.runs[0]["keep"] is True
            assert srv.runs[0]["cwd"] == "/srv/remote/app"

            # 8. Store rename + terminal_kill (finished -> rm) + store delete
            renamed = store.rename(SessionKey(None, "dev"), "work")
            assert renamed == SessionKey(None, "work")
            assert ("t1", {"kitty_session": "work"}) in srv.labeled
            client.terminal_kill("t_fin")
            assert "t_fin" in srv.killed and "t_fin" in srv.removed
            store.delete(SessionKey(None, "detached"))
            assert "t2" in srv.killed and "t2" in srv.removed
            assert "detached" not in srv.doc_val

            # 8b. Fast async create_session + eager EventLines + parallel terminal_kill_many
            list_calls_before = srv.terminal_list_calls
            created_res: dict[str, Any] = {}
            client.create_session_async(
                None,
                "alpha",
                open_sessions=["work"],
                on_reply=lambda r: created_res.update(r),
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not created_res:
                fake_boss.pump_main_loop(0.05)
            created_addr = created_res.get("address", "")
            assert created_addr, f"create_session_async returned no address: {created_res}"
            assert srv.terminal_list_calls == list_calls_before, (
                "create_session_async should check EventLines in RAM with 0 terminal.list RPCs"
            )
            snap_after_create: dict[str, Any] = {}
            client.build_hub_snapshot_async(
                [], {}, {}, on_reply=lambda r: snap_after_create.update(r)
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not snap_after_create:
                fake_boss.pump_main_loop(0.05)
            parsed_create = json.loads(snap_after_create["snapshot_json"])
            assert "alpha" in parsed_create["session_panes"], (
                f"expected eager EventLines to include alpha immediately: {parsed_create['session_panes'].keys()}"
            )

            kill_done: list[bool] = []
            client.terminal_kill_many_async(
                [created_addr, "t4"], on_reply=lambda _r: kill_done.append(True)
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not kill_done:
                fake_boss.pump_main_loop(0.05)
            assert kill_done and created_addr in srv.killed and "t4" in srv.killed
            snap_after_kill: dict[str, Any] = {}
            client.build_hub_snapshot_async(
                [], {}, {}, on_reply=lambda r: snap_after_kill.update(r)
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not snap_after_kill:
                fake_boss.pump_main_loop(0.05)
            parsed_kill = json.loads(snap_after_kill["snapshot_json"])
            assert "alpha" not in parsed_kill["session_panes"], (
                "expected eager EventLines removal to prune alpha immediately"
            )

            # 8c. S1-S5 E2E: 1-hop snapshot push, RAM lookups & Rust planning, claim_startup, zero-resize Peek
            pushed_snaps.clear()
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
                view="tree",
                target_wid=77,
            )
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not pushed_snaps:
                fake_boss.pump_main_loop(0.05)
            assert pushed_snaps, "expected 1-hop hub_snapshot push from sync_kitty_windows"
            sj, cnt, sh, vw, tw = pushed_snaps[-1]
            assert len(cnt) == 4 and sh is True and vw == "tree" and tw == 77
            assert "work" in json.loads(sj)["session_panes"]

            # S3 RAM lookups & planning (0 terminal.list RPCs)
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
            startup = client.claim_startup()
            assert startup is not None and startup.get("kind") in (
                "single",
                "multi_direct",
                "multi",
            ), f"unexpected claim_startup result: {startup!r}"
            assert srv.terminal_list_calls == list_before_plan, (
                "S3/S4 planning ops should run from EventLines RAM with 0 terminal.list RPCs"
            )

            # S5 Zero-resize multiplexed Peek stream + input + stop + finished-task read fallback
            peek_events.clear()
            client.peek_start("t1")
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not any(
                e.get("op") == "data" for e in peek_events
            ):
                fake_boss.pump_main_loop(0.05)
            reset_ev = next(e for e in peek_events if e.get("op") == "reset")
            assert (reset_ev["cols"], reset_ev["rows"]) == (111, 33)
            assert reset_ev["interactive"] is True
            data_bytes = b"".join(
                base64.b64decode(e["data_b64"])
                for e in peek_events
                if e.get("op") == "data"
            )
            assert b"HELLO_PEEK" in data_bytes, f"missing peek output: {data_bytes!r}"
            assert srv.peek_resizes == [], (
                f"zero-resize Peek must NEVER send KIND_RESIZE, got {srv.peek_resizes}"
            )
            assert any(
                f.get("size") == {"cols": 111, "rows": 33} for f in srv.peek_facts
            ), f"expected KIND_FACTS size ack, got {srv.peek_facts}"

            client.peek_input(base64.b64encode(b"echo hi\r").decode("ascii"))
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and b"echo hi\r" not in b"".join(srv.peek_inputs):
                time.sleep(0.02)
            assert b"echo hi\r" in b"".join(srv.peek_inputs)

            client.peek_stop()
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not srv.peek_closed:
                time.sleep(0.02)
            assert srv.peek_closed, "expected peek_stop to send KIND_CLOSE on peek channel"

            # Finished task falls back to terminal.read with CRLF normalization
            peek_events.clear()
            client.peek_start("t_done")
            deadline = time.monotonic() + 2.0
            while time.monotonic() < deadline and not any(
                e.get("op") == "closed" for e in peek_events
            ):
                fake_boss.pump_main_loop(0.05)
            done_reset = next(e for e in peek_events if e.get("op") == "reset")
            assert done_reset["interactive"] is False
            done_data = b"".join(
                base64.b64decode(e["data_b64"])
                for e in peek_events
                if e.get("op") == "data"
            )
            assert done_data == b"TASK_DONE_LINE1\r\nTASK_DONE_LINE2\r\n", (
                f"unexpected finished-task fallback data: {done_data!r}"
            )
            done_closed = next(e for e in peek_events if e.get("op") == "closed")
            assert done_closed["finished"] is True
            assert not fake_boss.timers, f"expected 0 idle timers at end, got {fake_boss.timers}"

            # 9. First-launch sync-before-start & inject_peer fallback regressions
            _test_first_launch_boot_sequences(sock)
        finally:
            transport.close()
            fake_boss.close()
            srv.close()
    print(
        "Python Boss (KittyPeerMon 0-poll) -> daemon (S1-S5: 1-hop push/plan/startup/0-resize Peek) "
        "-> launch-pane -> hub E2E: OK"
    )


if __name__ == "__main__":
    main()
