#!/usr/bin/env python3
"""End-to-end test: Python Boss DaemonTransport/HerdrClient/WorkspaceStore -> kitty-herdr daemon -> mock herdr-core."""

from __future__ import annotations

import base64
import gc
import json
import os
import pty
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import weakref
from pathlib import Path
from typing import Any
from urllib.parse import quote

REPO_ROOT = Path(__file__).resolve().parent.parent
BIN = REPO_ROOT / "target" / "release" / "kitty-herdr"
sys.path.insert(0, str(REPO_ROOT / "kitty"))

from herdr.common import SessionKey, encode_hub_snapshot_dcs  # noqa: E402
from herdr.engine import HerdrEngine  # noqa: E402
from herdr.rpc import HcEventSubscriber, HerdrClient  # noqa: E402
from herdr.store import WorkspaceStore  # noqa: E402
from herdr.transport import DaemonTransport  # noqa: E402

FRAME_HDR = struct.Struct("<IBI")


def _send_frame(conn: socket.socket, ch: int, kind: int, payload: bytes) -> None:
    conn.sendall(FRAME_HDR.pack(ch, kind, len(payload)) + payload)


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
        self.labeled: list[tuple[str, dict[str, Any]]] = []
        self.killed: list[str] = []
        self.removed: list[str] = []
        self.puts: list[tuple[str, str, bytes]] = []
        self._stop = threading.Event()
        self._srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._srv.bind(str(sock_path))
        self._srv.listen(4)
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
            with conn:
                self._serve_conn(conn)

    def _serve_conn(self, conn: socket.socket) -> None:
        conn.settimeout(0.2)
        buf = bytearray()
        # 1. Read hello line
        while not self._stop.is_set() and b"\n" not in buf:
            try:
                chunk = conn.recv(4096)
            except TimeoutError:
                continue
            if not chunk:
                return
            buf.extend(chunk)
        nl = buf.index(b"\n")
        hello = json.loads(buf[:nl].decode("utf-8"))
        del buf[: nl + 1]
        assert hello["method"] == "hello"
        conn.sendall(
            b'{"jsonrpc":"2.0","id":0,"result":{"generation":1,"framed":true}}\n'
        )

        # 2. Framed requests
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

    def _handle_rpc(self, conn: socket.socket, req: dict[str, Any]) -> None:
        rid = req["id"]
        method = req["method"]
        params = req.get("params") or {}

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
                            "labels": {"kitty_session": "dev"},
                        }
                    ],
                },
            }
            _send_frame(conn, 0, 0, json.dumps(reply).encode("utf-8"))
            ev = {
                "jsonrpc": "2.0",
                "method": "event",
                "params": {
                    "seq": 11,
                    "type": "status",
                    "terminal": "t1",
                    "data": {"status": {"state": "blocked", "app": "claude"}},
                },
            }
            _send_frame(conn, 7, 0, (json.dumps(ev) + "\n").encode("utf-8"))
            return

        if method == "terminal.list":
            res: dict[str, Any] = {
                "machines": [{"name": "vps", "state": "connected"}],
                "terminals": [
                    {
                        "address": "t1",
                        "state": "live",
                        "pid": 101,
                        "rm": True,
                        "cwd": "/tmp/work",
                        "argv": ["nvim"],
                        "labels": {"kitty_session": "dev"},
                        "status": {
                            "state": "blocked",
                            "app": "claude",
                            "title": "Approve tool",
                        },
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
                ],
            }
            _send_frame(
                conn,
                0,
                0,
                json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}).encode(),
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
            assert params["version"] == self.doc_version
            self.doc_version += 1
            self.doc_val = params["value"] or {}
            _send_frame(
                conn,
                0,
                0,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": rid,
                        "result": {"version": self.doc_version},
                    }
                ).encode(),
            )
            return

        if method == "terminal.label":
            self.labeled.append((params["terminal"], params["labels"]))
            _send_frame(
                conn,
                0,
                0,
                json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode(),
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
                conn,
                0,
                0,
                json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode(),
            )
            return

        if method == "terminal.put":
            raw = base64.b64decode(params["data"])
            name = params["name"]
            self.puts.append((params["terminal"], name, raw))
            if name == "fail.txt":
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
                                "message": "permission denied",
                                "data": {"kind": "io"},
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
                        {
                            "jsonrpc": "2.0",
                            "id": rid,
                            "result": {
                                "path": f"/tmp/herdr-put/{name}",
                                "bytes": len(raw),
                            },
                        }
                    ).encode(),
                )
            return

        _send_frame(
            conn,
            0,
            0,
            json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}).encode(),
        )


def _verify_hub_consumes_snapshot_dcs(dcs_bytes: bytes) -> None:
    master_fd, slave_fd = pty.openpty()
    proc = subprocess.Popen(
        [str(BIN), "hub", "--view", "inbox"],
        stdin=slave_fd,
        stdout=slave_fd,
        stderr=subprocess.DEVNULL,
        close_fds=True,
    )
    os.close(slave_fd)
    try:
        os.write(master_fd, dcs_bytes)
        time.sleep(0.08)
        os.write(master_fd, b"q")
        out = bytearray()
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            r, _, _ = select.select([master_fd], [], [], 0.05)
            if r:
                out.extend(os.read(master_fd, 65536))
            if b"Approve tool" in out:
                break
        assert b"Approve tool" in out, f"Hub failed to render daemon snapshot: {out!r}"
        assert b"vps" in out, f"Hub failed to render machine rail: {out!r}"
    finally:
        proc.terminate()
        proc.wait(timeout=2)
        os.close(master_fd)


def main() -> None:
    assert BIN.is_file(), f"Build release binary first: {BIN}"
    with tempfile.TemporaryDirectory(prefix="kitty-herdr-daemon-e2e.") as td:
        sock = Path(td) / "hc.sock"
        srv = MockHerdrCore(sock)
        bells: list[str] = []
        dirty: list[bool] = []
        transport = DaemonTransport(socket_path=sock, daemon_bin=str(BIN))
        client = HerdrClient(transport)
        store = WorkspaceStore(client)
        sub = HcEventSubscriber(
            client,
            on_bell=bells.append,
            on_ui_dirty=dirty.append,
        )
        transport.subscribe(sub.handle_message)
        transport.start()
        try:
            # 1. Wait for pushed urgent bell event
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not bells:
                transport.poll()
                time.sleep(0.01)
            assert bells == ["t1"], f"expected ['t1'], got {bells}"
            assert True in dirty

            # 2. Event state query
            assert sub.session_for_addr("t1") == "dev"
            assert not sub.is_lost_or_restarted("t1")

            # 3. CAS save with conflict retry + get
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

            # 4. Async Hub snapshot build -> feed directly into real kitty-herdr hub PTY!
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
                transport.poll()
                time.sleep(0.01)
            assert not snap_err, f"build_hub_snapshot failed: {snap_err}"
            assert snap_res["counts"] == [0, 1, 0, 0]
            assert snap_res["snapshot"]["session_tabs"]["detached"][0]["title"] == "editor"
            dcs = encode_hub_snapshot_dcs(snap_res["snapshot"], shown=True, view="inbox")
            _verify_hub_consumes_snapshot_dcs(dcs)

            # 5. Store rename + terminal_kill (finished -> rm) + store delete
            renamed = store.rename(SessionKey(None, "dev"), "work")
            assert renamed == SessionKey(None, "work")
            assert ("t1", {"kitty_session": "work"}) in srv.labeled
            client.terminal_kill("t_fin")
            assert "t_fin" in srv.killed and "t_fin" in srv.removed
            store.delete(SessionKey(None, "detached"))
            assert "t2" in srv.killed and "t2" in srv.removed
            assert "detached" not in srv.doc_val

            # 6. Remote file drop via HerdrEngine + WindowRegistry -> daemon -> MockHerdrCore
            _verify_remote_drop_e2e(Path(td), transport, client, srv)
        finally:
            transport.close()
            srv.close()
    print(
        "Python Boss -> kitty-herdr daemon -> mock herdr-core -> kitty-herdr hub E2E: OK"
    )


class _StubBoss:
    def __init__(self) -> None:
        self.all_tab_managers: list[Any] = []
        self.os_window_map: dict[int, Any] = {}
        self.window_id_map: dict[int, Any] = {}
        self.active_window: Any = None
        self.active_tab_manager: Any = None
        self.active_tab: Any = None
        self.errors: list[tuple[str, str]] = []

    def show_error(self, title: str, message: str) -> None:
        self.errors.append((title, message))


class _StubWindow:
    def __init__(self, wid: int) -> None:
        self.id = wid
        self.os_window_id = 1
        self.user_vars: dict[str, str] = {}
        self.destroyed = False
        self.default_drops: list[dict[str, bytes]] = []
        self.pasted: list[tuple[str, bool, bool]] = []

    def set_user_var(self, key: str, value: str) -> None:
        self.user_vars[key] = value

    def on_drop(self, drop: dict[str, bytes]) -> None:
        self.default_drops.append(dict(drop))

    def paste_with_actions(
        self,
        text: str,
        *,
        from_drop: bool = False,
        is_uri_list: bool = False,
    ) -> None:
        self.pasted.append((text, from_drop, is_uri_list))


def _verify_remote_drop_e2e(
    td: Path,
    transport: DaemonTransport,
    client: HerdrClient,
    srv: MockHerdrCore,
) -> None:
    boss = _StubBoss()
    engine = HerdrEngine(boss, transport=transport, client=client)

    hello_file = td / "hello world.txt"
    bin_file = td / "bin.dat"
    fail_file = td / "fail.txt"
    sub_dir = td / "subdir"
    hello_file.write_bytes(b"hello remote")
    bin_file.write_bytes(b"\x00\x01\xff")
    fail_file.write_bytes(b"boom")
    sub_dir.mkdir()

    # Local pane: falls through untouched to Window.on_drop
    local_win = _StubWindow(101)
    engine.windows.bind(local_win, SessionKey(None, "dev"), "t1")
    local_payload = {
        "text/uri-list": f"file://{quote(str(hello_file))}\r\n".encode(),
    }
    local_win.on_drop(local_payload)
    assert len(local_win.default_drops) == 1
    assert "text/uri-list" in local_payload
    assert not srv.puts

    # Remote pane: non-file drops fall through untouched
    remote_win = _StubWindow(102)
    engine.windows.bind(remote_win, SessionKey("vps", "dev"), "vps/t9")
    # Re-binding must be idempotent (no double-wrap)
    first_wrapper = remote_win.on_drop
    engine.windows.bind(remote_win, SessionKey("vps", "dev"), "vps/t9")
    engine.windows.ensure_bound(remote_win)
    assert remote_win.on_drop is first_wrapper

    plain_drop = {"text/plain": b"hello"}
    remote_win.on_drop(plain_drop)
    assert remote_win.default_drops[-1] == {"text/plain": b"hello"}

    web_drop = {"text/uri-list": b"https://example.com\r\n"}
    remote_win.on_drop(web_drop)
    assert remote_win.default_drops[-1] == {"text/uri-list": b"https://example.com\r\n"}
    assert "text/uri-list" in web_drop
    assert not srv.puts

    # Remote pane: mixed drop uploads local files via Rust daemon, preserves order, reports errors
    uri_lines = [
        "# comment line",
        "https://example.com",
        f"file://{quote(str(hello_file))}",
        f"file://localhost{quote(str(bin_file))}",
        "file://other-host/remote/x.txt",
        f"file://{quote(str(sub_dir))}",
        f"file://{quote(str(fail_file))}",
    ]
    mixed_drop = {"text/uri-list": ("\r\n".join(uri_lines) + "\r\n").encode("utf-8")}
    prev_default = len(remote_win.default_drops)
    remote_win.on_drop(mixed_drop)
    assert len(remote_win.default_drops) == prev_default
    assert "text/uri-list" not in mixed_drop

    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline and not remote_win.pasted:
        transport.poll()
        time.sleep(0.01)

    assert remote_win.pasted == [
        (
            "https://example.com\n"
            "/tmp/herdr-put/hello world.txt\n"
            "/tmp/herdr-put/bin.dat\n"
            "/remote/x.txt",
            True,
            True,
        )
    ], f"unexpected pasted payload: {remote_win.pasted!r}"
    assert srv.puts == [
        ("vps/t9", "hello world.txt", b"hello remote"),
        ("vps/t9", "bin.dat", b"\x00\x01\xff"),
        ("vps/t9", "fail.txt", b"boom"),
    ]
    assert len(boss.errors) == 1
    err_title, err_msg = boss.errors[0]
    assert err_title == "herdr-core (drop)"
    assert "directories" in err_msg and "permission denied" in err_msg, err_msg

    # Destroyed window before reply: must not call paste_with_actions
    closing_win = _StubWindow(103)
    engine.windows.bind(closing_win, SessionKey("vps", "dev"), "vps/t9")
    puts_before = len(srv.puts)
    closing_win.on_drop(
        {"text/uri-list": f"file://{quote(str(hello_file))}\r\n".encode()}
    )
    closing_win.destroyed = True
    deadline = time.monotonic() + 3.0
    while time.monotonic() < deadline and len(srv.puts) == puts_before:
        transport.poll()
        time.sleep(0.01)
    # Give daemon reply a moment to arrive and be dispatched
    for _ in range(10):
        transport.poll()
        time.sleep(0.01)
    assert not closing_win.pasted

    # Window wrapper must not prevent garbage collection of closed windows
    win_ref = weakref.ref(closing_win)
    del closing_win
    gc.collect()
    assert win_ref() is None


if __name__ == "__main__":
    main()
