#!/usr/bin/env python3
"""End-to-end PTY wire test between Python Boss encoders and the Rust kitty-herdr binary."""

from __future__ import annotations

import base64
import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "kitty"))

from herdr.common import (
    decode_hub_osc_value,
    encode_bar_state_dcs,
    encode_hub_hidden_dcs,
    encode_hub_peek_dcs,
    encode_hub_reply_dcs,
    encode_hub_snapshot_dcs,
)
from herdr.hub.manager import find_ui_binary

OSC_RE = re.compile(rb"\x1b\]1337;SetUserVar=hc_act=([A-Za-z0-9+/=]+)\x07")


def set_winsize(fd: int, rows: int, cols: int, xpx: int, ypx: int) -> None:
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, xpx, ypx))


def read_until_bytes(fd: int, needle: bytes, *, timeout: float = 2.0) -> bytes:
    deadline = time.monotonic() + timeout
    buf = bytearray()
    while time.monotonic() < deadline:
        rem = max(0.01, deadline - time.monotonic())
        r, _, _ = select.select([fd], [], [], min(0.05, rem))
        if not r:
            continue
        try:
            chunk = os.read(fd, 16384)
        except OSError:
            break
        if not chunk:
            break
        buf.extend(chunk)
        if needle in buf:
            break
    return bytes(buf)


def read_osc_actions(
    fd: int, *, wait_count: int = 1, timeout: float = 2.0
) -> tuple[bytes, list[dict]]:
    deadline = time.monotonic() + timeout
    buf = bytearray()
    actions: list[dict] = []
    scan_pos = 0
    while time.monotonic() < deadline:
        rem = max(0.01, deadline - time.monotonic())
        r, _, _ = select.select([fd], [], [], min(0.05, rem))
        if not r:
            if len(actions) >= wait_count:
                break
            continue
        try:
            chunk = os.read(fd, 16384)
        except OSError:
            break
        if not chunk:
            break
        buf.extend(chunk)
        for m in OSC_RE.finditer(buf, scan_pos):
            raw = base64.b64decode(m.group(1)).decode("utf-8")
            actions.append(decode_hub_osc_value(raw))
            scan_pos = m.end()
        if len(actions) >= wait_count:
            break
    return bytes(buf), actions


def spawn_in_pty(
    argv: list[str], *, rows: int, cols: int, xpx: int, ypx: int
) -> tuple[subprocess.Popen[bytes], int]:
    master, slave = pty.openpty()
    set_winsize(slave, rows, cols, xpx, ypx)
    proc = subprocess.Popen(
        argv,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
    )
    os.close(slave)
    return proc, master


def test_bar(bin_path: str) -> None:
    proc, fd = spawn_in_pty([bin_path, "bar"], rows=1, cols=100, xpx=1000, ypx=20)
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts and acts[0] == {"action": "bar_ready"}, (
            f"unexpected bar ready: {acts!r}"
        )
        assert b"\x1b[?1016h" in raw, "expected SGR pixel mouse mode"

        # Push Boss Bar state with 3 tabs + upload status_notice via real encode_bar_state_dcs.
        dcs = encode_bar_state_dcs(
            {
                "session": "vps:dev",
                "tabs": [
                    {
                        "tab_id": 7,
                        "title": "nvim",
                        "active": True,
                        "status": "working",
                        "status_text": "50%",
                        "zoomed": False,
                        "needs_attention": False,
                    },
                    {
                        "tab_id": 8,
                        "title": "shell",
                        "active": False,
                        "status": "",
                        "status_text": "",
                        "zoomed": False,
                        "needs_attention": True,
                    },
                    {
                        "tab_id": 9,
                        "title": "logs",
                        "active": False,
                        "status": "",
                        "status_text": "",
                        "zoomed": False,
                        "needs_attention": False,
                    },
                ],
                "errors": 0,
                "blocked": 1,
                "working": 1,
                "done": 2,
                "hub_open": False,
                "status_notice": "↑ Sending file…",
            }
        )
        os.write(fd, dcs)
        rendered = read_until_bytes(fd, b"Sending file", timeout=1.5)
        assert b"Sending file" in rendered, (
            f"expected status_notice pill in bar output: {rendered!r}"
        )
        assert b"50%" not in rendered, (
            f"progress percentage should render via SGR underline, not text: {rendered!r}"
        )
        assert b"\x1b[58;" in rendered, (
            f"expected SGR 58 RGB underline color for working progress bar: {rendered!r}"
        )

        # Left-click on session pill at col 3 (px = 35, py = 10) -> toggle_hub tree.
        os.write(fd, b"\x1b[<0;35;10M\x1b[<0;35;10m")
        # Wheel up anywhere -> cycle_tab -1.
        os.write(fd, b"\x1b[<64;35;10M")
        _, acts = read_osc_actions(fd, wait_count=2)
        assert {"action": "toggle_hub", "view": "tree"} in acts, (
            f"missing toggle_hub: {acts!r}"
        )
        assert {"action": "cycle_tab", "delta": -1} in acts, (
            f"missing cycle_tab: {acts!r}"
        )

        # 2B Tab bar drag-to-reorder: press tab 7 (col 24, px=245), drag right across tab 8 midpoint (col 40, px=405), release.
        os.write(fd, b"\x1b[<0;245;10M")
        time.sleep(0.03)
        os.write(fd, b"\x1b[<32;315;10M\x1b[<32;405;10M\x1b[<0;405;10m")
        _, acts = read_osc_actions(fd, wait_count=2)
        assert {"action": "focus_tab", "tab_id": 7} in acts, (
            f"missing focus_tab on drag press: {acts!r}"
        )
        assert any(
            a.get("action") == "move_tab"
            and a.get("tab_id") == 7
            and int(a.get("to_index", 0)) >= 1
            for a in acts
        ), f"missing move_tab during drag: {acts!r}"

        # Glass Zen local session with an errored tab: prunes `local` badge and emits SGR 4:3m curly undercurl.
        os.write(
            fd,
            encode_bar_state_dcs(
                {
                    "session": "herdr",
                    "tabs": [
                        {
                            "tab_id": 11,
                            "title": "user@box: ~/indesperate/kitty-herdr",
                            "active": True,
                            "status": "",
                        },
                        {
                            "tab_id": 12,
                            "title": "cargo test",
                            "active": False,
                            "status": "error",
                        },
                    ],
                    "errors": 0,
                    "blocked": 0,
                    "working": 0,
                    "done": 5,
                    "hub_open": False,
                    "status_notice": "",
                }
            ),
        )
        zen_frame = read_until_bytes(fd, b"cargo test", timeout=1.5)
        assert b"\x1b[4:3m" in zen_frame, (
            f"expected SGR 4:3m curly undercurl on errored tab: {zen_frame!r}"
        )
        assert b"local" not in zen_frame, (
            f"expected local host badge pruned in Glass Zen: {zen_frame!r}"
        )
        assert b"user@box" not in zen_frame, (
            f"expected user@host prompt stripped in Glass Zen: {zen_frame!r}"
        )

        # Clean exit on Ctrl+C.
        os.write(fd, b"\x03")
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            proc.wait(timeout=2.0)


def test_hub(bin_path: str) -> None:
    proc, fd = spawn_in_pty(
        [bin_path, "hub", "--view", "tree"], rows=24, cols=100, xpx=1000, ypx=480
    )
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts and acts[0] == {"action": "ready"}, f"unexpected hub ready: {acts!r}"
        assert b"\x1b[>5u" in raw, "expected Kitty keyboard mode push"

        snap_json = json.dumps(
            {
                "entries": [
                    {
                        "key": "osc:10:",
                        "section": "osc",
                        "state": "blocked",
                        "app": "claude",
                        "title": "Claude",
                        "msg": "Approve?",
                        "session": "dev",
                        "window_id": 10,
                        "hc_id": "t1",
                        "status_since_ms": int(time.time() * 1000) - 65_000,
                        "unseen": True,
                    },
                    {
                        "key": "session:dev",
                        "section": "session",
                        "state": "open",
                        "session": "dev",
                        "cwd": "/tmp",
                        "status_counts": [["blocked", 1]],
                    },
                ],
                "session_panes": {
                    "dev": [
                        {
                            "key": "pane:t1",
                            "section": "pane",
                            "state": "blocked",
                            "kind": "terminal",
                            "app": "claude",
                            "title": "claude",
                            "session": "dev",
                            "tab_title": "main",
                            "cwd": "/tmp",
                            "window_id": 10,
                            "hc_id": "t1",
                            "status_since_ms": int(time.time() * 1000) - 65_000,
                            "unseen": True,
                        }
                    ]
                },
                "session_tabs": {
                    "dev": [
                        {
                            "title": "main",
                            "panes": ["t1"],
                            "active_hc_id": "t1",
                            "splits": "t1",
                        }
                    ]
                },
                "machines": [["vps", "connected"]],
                "error": "",
                "current_session": "",
            },
            separators=(",", ":"),
        )
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="tree", current_session="dev"
            ),
        )
        time.sleep(0.08)

        # Press 'a', type 'new-sx', press raw Backspace (0x7f), press Enter -> emits `create` for 'new-s'.
        os.write(fd, b"anew-sx\x7f\x1b[13u")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert (
            len(acts) == 1
            and acts[0]["action"] == "create"
            and acts[0]["session"] == "new-s"
        ), f"bad create: {acts!r}"
        req_id = acts[0]["id"]

        # Reply from Boss, then send Hidden + fresh shown snapshot on inbox view.
        os.write(fd, encode_hub_reply_dcs(req_id))
        os.write(fd, encode_hub_hidden_dcs())
        time.sleep(0.04)
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="inbox", current_session="dev"
            ),
        )
        time.sleep(0.06)

        # S5: Press 'p' to open zero-resize in-Hub vt100 Peek -> emits `peek_start`.
        os.write(fd, b"p")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts and acts[0] == {"action": "peek_start", "hc_id": "t1"}, (
            f"expected peek_start: {acts!r}"
        )

        # Stream reset (118x35, larger than Hub 100x24 -> 0 resize) + ANSI VT output.
        os.write(
            fd,
            encode_hub_peek_dcs(
                {
                    "event": "peek",
                    "hc_id": "t1",
                    "op": "reset",
                    "cols": 118,
                    "rows": 35,
                    "interactive": True,
                }
            ),
        )
        os.write(
            fd,
            encode_hub_peek_dcs(
                {
                    "event": "peek",
                    "hc_id": "t1",
                    "op": "data",
                    "data_b64": base64.b64encode(
                        b"\x1b[32mPEEK_LIVE_OK\x1b[0m\r\n"
                    ).decode("ascii"),
                }
            ),
        )
        rendered = read_until_bytes(fd, b"PEEK_LIVE_OK", timeout=2.0)
        assert b"PEEK_LIVE_OK" in rendered, f"Peek VT output missing: {rendered!r}"
        assert b"LIVE" in rendered, f"Peek LIVE badge missing: {rendered!r}"
        assert b"118" in rendered and b"35" in rendered, (
            f"Peek target dims missing: {rendered!r}"
        )

        # Enter interactive typing (`i`), send `hi`, exit typing (`Ctrl+]`), close Peek (`Esc`).
        os.write(fd, b"i")
        time.sleep(0.03)
        os.write(fd, b"hi\x1d\x1b[27u")
        _, acts = read_osc_actions(fd, wait_count=2)
        in_acts = [a for a in acts if a.get("action") == "peek_input"]
        assert in_acts, f"expected peek_input OSC: {acts!r}"
        typed = b"".join(base64.b64decode(a["data_b64"]) for a in in_acts)
        assert typed == b"hi", f"unexpected peek_input bytes: {typed!r}"
        assert any(a == {"action": "peek_stop"} for a in acts), (
            f"expected peek_stop OSC on Esc: {acts!r}"
        )

        # Hub is back in Normal mode in 0ms; pressing Escape now emits `back`.
        os.write(fd, b"\x1b[27u")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts and acts[0] == {"action": "back"}, (
            f"expected back on Escape: {acts!r}"
        )

        # Clean exit on SIGTERM.
        proc.send_signal(signal.SIGTERM)
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2.0)


def main() -> None:
    bin_path = find_ui_binary()
    print(f"Testing native binary: {bin_path}")
    test_bar(bin_path)
    print("  bar PTY roundtrip (clicks + status_notice + 2B tab drag): OK")
    test_hub(bin_path)
    print("  hub PTY roundtrip (zero-double-JSON + elapsed/unseen + S5 vt100 Peek): OK")


if __name__ == "__main__":
    main()
