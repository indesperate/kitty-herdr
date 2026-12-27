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

TESTS_DIR = Path(__file__).resolve().parent
REPO = TESTS_DIR.parent
sys.path.insert(0, str(TESTS_DIR))
sys.path.insert(0, str(REPO / "kitty"))

from _bin import find_test_binary
from herdr.common import (
    decode_hub_osc_value,
    encode_bar_state_dcs,
    encode_bg_opacity_dcs,
    encode_hub_hidden_dcs,
    encode_hub_preview_dcs,
    encode_hub_reply_dcs,
    encode_hub_snapshot_dcs,
    encode_remote_file_dcs,
    encode_toast_dcs,
    encode_transfer_dcs,
)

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
    argv: list[str],
    *,
    rows: int,
    cols: int,
    xpx: int,
    ypx: int,
    extra_env: dict[str, str] | None = None,
) -> tuple[subprocess.Popen[bytes], int]:
    master, slave = pty.openpty()
    set_winsize(slave, rows, cols, xpx, ypx)
    env = None
    if extra_env:
        env = {**os.environ, **extra_env}
    proc = subprocess.Popen(
        argv,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
        env=env,
    )
    os.close(slave)
    return proc, master


def test_bar(bin_path: str) -> None:
    proc, fd = spawn_in_pty([bin_path, "bar"], rows=2, cols=100, xpx=1000, ypx=40)
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts and acts[0] == {"action": "bar_ready"}, (
            f"unexpected bar ready: {acts!r}"
        )
        assert b"\x1b[?1016h" in raw, "expected SGR pixel mouse mode"

        # Push Boss Bar state with 3 tabs via real encode_bar_state_dcs.
        dcs = encode_bar_state_dcs(
            {
                "session": "vps:dev",
                "tabs": [
                    {
                        "tab_id": 7,
                        "title": "nvim",
                        "active": True,
                        "status": "working",
                        "progress": 50,
                        "needs_attention": False,
                        "layout": "splits",
                        "group_ids": [1, 2, 3],
                        "splits": {
                            "h": True,
                            "one": 1,
                            "two": {"h": False, "one": 2, "two": 3},
                        },
                    },
                    {
                        "tab_id": 8,
                        "title": "shell",
                        "active": False,
                        "status": "",
                        "needs_attention": True,
                        "layout": "splits",
                        "group_ids": [4],
                    },
                    {
                        "tab_id": 9,
                        "title": "logs",
                        "active": False,
                        "status": "",
                        "needs_attention": False,
                        "layout": "splits",
                        "group_ids": [5],
                    },
                ],
                "errors": 0,
                "blocked": 1,
                "working": 1,
                "done": 2,
                "hub_open": False,
            }
        )
        os.write(fd, dcs)
        rendered = read_until_bytes(fd, b"logs", timeout=1.5)
        assert b"logs" in rendered, (
            f"expected 3rd tab label in bar output: {rendered!r}"
        )
        assert b"\x1b]66;" not in rendered, (
            f"unexpected OSC 66 in pure fmt=vg 2-row attached tab bar: {rendered!r}"
        )
        assert "\U0010009d".encode("utf-8") in rendered, (
            f"expected attached tab top-left cap VG_TAB_TL: {rendered!r}"
        )
        assert "\U001000a0".encode("utf-8") in rendered, (
            f"expected focused tab CYAN top-left cap VG_TAB_TL_CYAN: {rendered!r}"
        )
        assert "\U001000a1".encode("utf-8") in rendered, (
            f"expected focused tab CYAN top bar VG_TAB_TOP_CYAN: {rendered!r}"
        )
        assert "\U001000a3".encode("utf-8") in (raw + rendered), (
            f"expected bottom hairline divider VG_TAB_RULE: {rendered!r}"
        )

        # Left-click session pill -> toggle_hub sessions; right-click -> search; alerts pill -> activity.
        os.write(fd, b"\x1b[<0;35;30M\x1b[<0;35;30m")
        os.write(fd, b"\x1b[<2;35;30M\x1b[<2;35;30m")
        os.write(fd, b"\x1b[<0;955;30M\x1b[<0;955;30m")
        # Wheel up on Row 0 cap (py = 10) -> cycle_tab -1.
        os.write(fd, b"\x1b[<64;35;10M")
        _, acts = read_osc_actions(fd, wait_count=4)
        assert {"action": "toggle_hub", "view": "sessions"} in acts, (
            f"missing toggle_hub sessions from row-1 left-click: {acts!r}"
        )
        assert {"action": "toggle_hub", "view": "search"} in acts, (
            f"missing toggle_hub search from row-1 right-click: {acts!r}"
        )
        assert {"action": "toggle_hub", "view": "activity"} in acts, (
            f"missing toggle_hub activity from alerts click: {acts!r}"
        )
        assert {"action": "cycle_tab", "delta": -1} in acts, (
            f"missing cycle_tab: {acts!r}"
        )

        # Tab bar drag-to-reorder on Row 1 (py = 30): press tab 7 (col 26, px=265), drag right across tab 8 midpoint
        # into Kitty's negative top padding (py = -3), release there, and leave into negative top padding (py = -4).
        os.write(fd, b"\x1b[<0;265;30M")
        time.sleep(0.03)
        os.write(fd, b"\x1b[<32;385;30M\x1b[<32;525;-3M\x1b[<0;525;-3m\x1b[<288;35;-4M")
        _, acts = read_osc_actions(fd, wait_count=2)
        assert {"action": "focus_tab", "tab_id": 7} in acts, (
            f"missing focus_tab on row-1 drag press: {acts!r}"
        )
        assert any(
            a.get("action") == "move_tab"
            and a.get("tab_id") == 7
            and int(a.get("to_index", 0)) >= 1
            for a in acts
        ), f"missing move_tab during row-1 drag: {acts!r}"

        # Push 2-tab state so full 2-cell 50% donut, 3l split map, and brand icons fit cleanly.
        os.write(
            fd,
            encode_bar_state_dcs(
                {
                    "session": "vps:dev",
                    "tabs": [
                        {
                            "tab_id": 7,
                            "title": "nvim",
                            "active": True,
                            "status": "working",
                            "progress": 50,
                            "needs_attention": False,
                            "layout": "splits",
                            "group_ids": [1, 2, 3],
                            "splits": {
                                "h": True,
                                "one": 1,
                                "two": {"h": False, "one": 2, "two": 3},
                            },
                        },
                        {
                            "tab_id": 8,
                            "title": "shell",
                            "app": "fish",
                            "active": False,
                            "status": "",
                            "needs_attention": False,
                            "layout": "splits",
                            "group_ids": [4],
                        },
                    ],
                    "errors": 0,
                    "blocked": 0,
                    "working": 1,
                    "done": 0,
                    "hub_open": False,
                }
            ),
        )
        vg_split_3l = "\U0010004A".encode()
        vg_donut_50 = "\U00100030".encode()
        vg_prog_nvim = "\U00100078".encode()
        vg_prog_fish = "\U0010007A".encode()
        full_bar = read_until_bytes(fd, vg_prog_fish, timeout=1.5)
        bar_frames = rendered + full_bar
        assert vg_split_3l in bar_frames, (
            f"expected 3l split-layout map in bar output: {full_bar!r}"
        )
        assert vg_donut_50 in bar_frames, (
            f"expected 50% radial progress donut in bar output: {full_bar!r}"
        )
        assert vg_prog_nvim in bar_frames, (
            f"expected Neovim full-color icon in bar output: {full_bar!r}"
        )
        assert vg_prog_fish in full_bar, (
            f"expected Fish full-color icon in bar output: {full_bar!r}"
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
        [bin_path, "hub", "--view", "sessions"], rows=24, cols=100, xpx=1000, ypx=480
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
                            "app": "claude",
                            "title": "claude",
                            "session": "dev",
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
                            "panes": ["t1"],
                            "active_hc_id": "t1",
                            "splits": "t1",
                        }
                    ]
                },
                "machines": [["vps", "connected"]],
                "error": "",
            },
            separators=(",", ":"),
        )
        def wait_for_action(prior: bytes, expected: dict) -> None:
            seen = [
                decode_hub_osc_value(base64.b64decode(m).decode("utf-8"))
                for m in OSC_RE.findall(prior)
            ]
            deadline = time.monotonic() + 1.5
            while expected not in seen and time.monotonic() < deadline:
                _, more = read_osc_actions(
                    fd, wait_count=1, timeout=max(0.05, deadline - time.monotonic())
                )
                seen.extend(more)
            assert expected in seen, f"expected {expected!r} in {seen!r}"

        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="sessions", current_session="dev"
            ),
        )
        rendered = read_until_bytes(fd, b"vps", timeout=1.5)
        assert b"vps" in rendered, f"expected top host bar to render: {rendered!r}"
        wait_for_action(rendered, {"action": "inspect", "window_id": 10})
        os.write(
            fd,
            encode_hub_preview_dcs(10, ["\x1b[32mLIVE_PEEK_OK\x1b[0m"]),
        )
        preview_rendered = read_until_bytes(fd, b"LIVE_PEEK_OK", timeout=1.5)
        assert b"LIVE_PEEK_OK" in preview_rendered, (
            f"expected live ANSI preview to render: {preview_rendered!r}"
        )

        # Press 'a', type 'new-sx', press raw Backspace (0x7f), press Enter -> emits `create` for 'new-s'.
        os.write(fd, b"anew-sx\x7f\x1b[13u")
        _, acts = read_osc_actions(fd, wait_count=1)
        non_inspect = [
            a for a in acts if a != {"action": "inspect", "window_id": None}
        ]
        assert (
            len(non_inspect) == 1
            and non_inspect[0]["action"] == "create"
            and non_inspect[0]["session"] == "new-s"
        ), f"bad create: {acts!r}"
        req_id = non_inspect[0]["id"]

        # Reply from Boss, then send Hidden + fresh shown snapshot on compact Activity view (`Alt+.`).
        os.write(fd, encode_hub_reply_dcs(req_id))
        os.write(fd, encode_hub_hidden_dcs())
        time.sleep(0.04)
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="activity", current_session="dev"
            ),
        )
        rendered = read_until_bytes(fd, b"Approve?", timeout=1.5)
        assert b"Approve?" in rendered and b"activity" in rendered, (
            f"expected compact activity entry to render: {rendered!r}"
        )

        # Overlay Peek: pressing Ctrl+O on Activity row emits `peek` while keeping float open underneath.
        os.write(fd, b"\x0f")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [
            {"action": "peek", "hc_id": "t1"},
        ], f"expected native peek action from Activity: {acts!r}"

        # Pressing Escape on empty Activity filter emits `back` cleanly (no inspect target in compact mode).
        os.write(fd, b"\x1b[27u")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [
            {"action": "back"},
        ], f"expected back on Escape from Activity: {acts!r}"

        # Re-show directly in compact Session Switcher (`view="search"`), type `claude`, press Enter -> focuses window 10.
        time.sleep(0.03)
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="search", current_session="dev"
            ),
        )
        rendered_search = read_until_bytes(fd, b"alt+h", timeout=1.5)
        assert (
            b"sessions" in rendered_search
            and b"new random session" in rendered_search
            and b"alt+n" in rendered_search
            and b"alt+h" in rendered_search
        ), f"expected compact session switcher chrome: {rendered_search!r}"
        os.write(fd, b"claude\x1b[13u")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [
            {"action": "focus", "window_id": 10},
        ], f"expected focus window 10 from Session Switcher: {acts!r}"

        # Re-show in compact Session Switcher, type `gpu-run`, press Tab -> `vps`, Shift+Tab -> `local`, Tab -> `vps`, Enter -> `vps:gpu-run`.
        time.sleep(0.03)
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                snap_json, shown=True, view="search", current_session="dev"
            ),
        )
        _ = read_until_bytes(fd, b"new random session", timeout=1.5)
        os.write(fd, b"gpu-run\x1b[9u\x1b[9;2u\x1b[9u\x1b[13u")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert (
            len(acts) == 1
            and acts[0]["action"] == "create"
            and acts[0]["session"] == "vps:gpu-run"
            and acts[0].get("open") is True
        ), f"expected create+open for vps:gpu-run after Tab/Shift+Tab/Tab: {acts!r}"

        # Clean exit on SIGTERM.
        proc.send_signal(signal.SIGTERM)
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2.0)


def test_toast(bin_path: str) -> None:
    proc, fd = spawn_in_pty(
        [bin_path, "toast"], rows=3, cols=46, xpx=460, ypx=60
    )
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "toast_ready"}], (
            f"unexpected toast ready: {acts!r}"
        )
        assert b"\x1b[?1016h" in raw, "expected SGR pixel mouse mode"

        # Drain the initial frame before pushing the toast payload.
        vg_slim_l_empty = "\U001000ab".encode()
        vg_slim_l_full = "\U001000b3".encode()
        vg_slim_r_empty = "\U001000b4".encode()
        vg_slim_mid_full = "\U00100058".encode()
        initial = raw
        if vg_slim_r_empty not in initial:
            initial += read_until_bytes(fd, vg_slim_r_empty, timeout=1.0)
        assert b"\x1b]11;#181825\x1b\\" in initial, (
            f"toast OSC 11 TILE_BG missing: {initial!r}"
        )
        assert b"\xc3\x97" in initial, f"toast close × missing: {initial!r}"
        assert vg_slim_l_empty in initial and vg_slim_r_empty in initial, (
            f"toast slim capsule track missing: {initial!r}"
        )

        # Send Boss toast DCS via real encode_toast_dcs and verify Option B 3-row render.
        os.write(
            fd,
            encode_toast_dcs(
                {
                    "addr": "vps/t7",
                    "state": "blocked",
                    "kind": "permission",
                    "app": "claude",
                    "session": "vps:dev",
                    "title": "Need approval",
                    "msg": "Run cargo test?",
                    "extra_count": 2,
                    "duration_ms": 10000,
                }
            ),
        )
        rendered = read_until_bytes(fd, b"Run cargo test?", timeout=1.5)
        if vg_slim_l_full not in rendered:
            rendered += read_until_bytes(fd, vg_slim_l_full, timeout=1.0)
        assert b"\x1b]11;#" in rendered, f"toast OSC 11 state tint missing: {rendered!r}"
        assert vg_slim_l_full in rendered and vg_slim_mid_full in rendered, (
            f"toast Option B slim inset capsule bar missing: {rendered!r}"
        )
        assert "\U00100074".encode() in rendered, (
            f"toast Claude full-color icon missing: {rendered!r}"
        )
        assert b"claude" in rendered, f"toast app missing: {rendered!r}"
        plain_rendered = re.sub(rb"\x1b\[[0-9;:]*m", b"", rendered)
        assert b"vps:dev" in plain_rendered, f"toast session missing: {rendered!r}"
        assert b"+2" in rendered, f"toast extra_count badge missing: {rendered!r}"
        assert b"permission" in rendered and b"Run cargo test?" in rendered, (
            f"toast body missing: {rendered!r}"
        )

        # Hover enables pointer hand and emits toast_hover pause OSC.
        os.write(fd, b"\x1b[<35;100;30M")
        hover_out, hover_acts = read_osc_actions(fd, wait_count=1)
        assert b"\x1b]22;>pointer\x1b\\" in hover_out, (
            f"expected pointer hand OSC on hover: {hover_out!r}"
        )
        assert hover_acts == [{"action": "toast_hover", "hovered": True}], (
            f"expected toast_hover pause action: {hover_acts!r}"
        )

        # Left-click card body jumps; left-click top-right × (col 45 -> xpx 455, row 0 -> ypx 10) dismisses; right-click dismisses.
        os.write(fd, b"\x1b[<0;100;30M\x1b[<0;100;30m")
        os.write(fd, b"\x1b[<0;455;10M\x1b[<0;455;10m")
        os.write(fd, b"\x1b[<2;100;30M\x1b[<2;100;30m")
        _, acts = read_osc_actions(fd, wait_count=3)
        assert acts == [
            {"action": "jump_attention", "addr": "vps/t7"},
            {"action": "dismiss_toast"},
            {"action": "dismiss_toast"},
        ], f"unexpected toast click actions: {acts!r}"

        # Hidden clears hover and pops pointer hand cleanly without exiting.
        os.write(fd, encode_hub_hidden_dcs())
        hidden_out = read_until_bytes(fd, b"\x1b]22;<\x1b\\", timeout=1.0)
        assert b"\x1b]22;<\x1b\\" in hidden_out, (
            f"expected pointer pop OSC on hidden: {hidden_out!r}"
        )
        assert proc.poll() is None, "toast should remain alive after hidden DCS"

        # Clean exit on Ctrl+C.
        os.write(fd, b"\x03")
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            proc.wait(timeout=2.0)


def test_transfer(bin_path: str) -> None:
    proc, fd = spawn_in_pty(
        [bin_path, "transfer"], rows=4, cols=48, xpx=480, ypx=80
    )
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "transfer_ready"}], (
            f"unexpected transfer ready: {acts!r}"
        )
        assert b"\x1b[?1016h" in raw, "expected SGR pixel mouse mode"

        vg_cap_tl = "\U00100000".encode()
        vg_cap_br = "\U00100003".encode()
        vg_rail_top = "\U00100059".encode()
        vg_slim_l_full = "\U001000ac".encode()
        initial = raw
        if vg_cap_br not in initial:
            initial += read_until_bytes(fd, vg_cap_br, timeout=1.0)
        assert vg_cap_tl in initial and vg_rail_top in initial, (
            f"transfer Style A glass-rim card missing: {initial!r}"
        )
        assert b"\xc3\x97" in initial, f"transfer cancel × missing: {initial!r}"

        # Push uploading state via real encode_transfer_dcs and verify label + SSH + 50% + speed.
        os.write(
            fd,
            encode_transfer_dcs(
                {
                    "req_id": 42,
                    "phase": "uploading",
                    "label": "bundle.zip",
                    "route": "ssh",
                    "dest": "/srv/work",
                    "bytes_sent": 120 * 1024 * 1024,
                    "bytes_total": 240 * 1024 * 1024,
                    "speed_bps": 48 * 1024 * 1024,
                    "files_done": 0,
                    "files_total": 1,
                    "message": "",
                }
            ),
        )
        rendered = read_until_bytes(fd, b"48.0M/s", timeout=1.5)
        assert b"bundle.zip" in rendered, f"transfer label missing: {rendered!r}"
        assert b"SSH" in rendered, f"transfer route tag missing: {rendered!r}"
        assert b"50%" in rendered, f"transfer pct missing: {rendered!r}"

        # Click × on Row 1 (col 46 -> xpx 465, row 1 -> ypx 30) emits cancel_transfer.
        os.write(fd, b"\x1b[<0;465;30M\x1b[<0;465;30m")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "cancel_transfer", "req_id": 42}], (
            f"unexpected transfer cancel action: {acts!r}"
        )

        # Push done state -> static green 100% bar (no countdown animation) and left-click dismisses.
        os.write(
            fd,
            encode_transfer_dcs(
                {
                    "req_id": 42,
                    "phase": "done",
                    "label": "bundle.zip",
                    "route": "ssh",
                    "dest": "/srv/work",
                    "bytes_sent": 240 * 1024 * 1024,
                    "bytes_total": 240 * 1024 * 1024,
                    "speed_bps": 0,
                    "files_done": 1,
                    "files_total": 1,
                    "message": "/srv/work/bundle.zip",
                }
            ),
        )
        done_out = read_until_bytes(fd, b"240M", timeout=1.5)
        assert b"100%" in done_out, f"done 100% label missing: {done_out!r}"
        assert vg_slim_l_full not in done_out, (
            f"unexpected toast slim countdown bar on done transfer: {done_out!r}"
        )

        os.write(fd, b"\x1b[<0;120;50M\x1b[<0;120;50m")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "dismiss_transfer", "req_id": 42}], (
            f"unexpected transfer dismiss action: {acts!r}"
        )

        # Clean exit on Ctrl+C.
        os.write(fd, b"\x03")
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            proc.wait(timeout=2.0)


def test_remote_file(bin_path: str) -> None:
    proc, fd = spawn_in_pty(
        [bin_path, "remote-file"], rows=5, cols=54, xpx=540, ypx=100
    )
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "remote_file_ready"}], (
            f"unexpected remote_file ready: {acts!r}"
        )
        assert b"\x1b[?1016h" in raw, "expected SGR pixel mouse mode"

        vg_cap_tl = "\U00100000".encode()
        vg_cap_br = "\U00100003".encode()
        vg_rail_top = "\U00100059".encode()
        initial = raw
        if vg_cap_br not in initial:
            initial += read_until_bytes(fd, vg_cap_br, timeout=1.0)
        assert vg_cap_tl in initial and vg_rail_top in initial, (
            f"remote_file Style A glass-rim card missing: {initial!r}"
        )

        # Push probed file payload -> Open + Save render; pressing `o` emits remote_file_open.
        os.write(
            fd,
            encode_remote_file_dcs(
                {
                    "req_id": 21,
                    "machine": "vps",
                    "remote_path": "/srv/work/budget.pdf",
                    "name": "budget.pdf",
                    "kind": "file",
                    "size": 4 * 1024 * 1024,
                    "route": "ssh",
                    "can_download": True,
                    "default_save_dir": "/tmp",
                    "error": "",
                }
            ),
        )
        rendered = read_until_bytes(fd, b"save", timeout=1.5)
        assert b"open" in rendered, f"file open button missing: {rendered!r}"
        assert b"SSH" in rendered, f"route tag missing: {rendered!r}"

        os.write(fd, b"o")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "remote_file_open", "req_id": 21}], (
            f"unexpected remote_file_open action: {acts!r}"
        )

        # Push probed folder payload -> save only; pressing `s` enters path prompt, Enter emits save.
        os.write(
            fd,
            encode_remote_file_dcs(
                {
                    "req_id": 22,
                    "machine": "vps",
                    "remote_path": "/srv/work/builds",
                    "name": "builds",
                    "kind": "dir",
                    "size": 0,
                    "route": "ssh",
                    "can_download": True,
                    "default_save_dir": "/tmp",
                    "error": "",
                }
            ),
        )
        dir_out = read_until_bytes(fd, b"folder", timeout=1.5)
        assert b"open" not in dir_out, f"folder must not show open: {dir_out!r}"

        os.write(fd, b"s")
        prompt_out = read_until_bytes(fd, b"tab complete", timeout=1.5)
        assert b"/tmp/builds" in prompt_out, f"default save path missing: {prompt_out!r}"

        os.write(fd, b"\r")
        _, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [
            {"action": "remote_file_save", "req_id": 22, "dest": "/tmp/builds"}
        ], f"unexpected remote_file_save action: {acts!r}"

        # Clean exit on Ctrl+C (also emits cancel).
        os.write(fd, b"\x03")
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            proc.wait(timeout=2.0)


def test_float_opacity_sync(bin_path: str) -> None:
    proc, fd = spawn_in_pty(
        [bin_path, "hub", "--view", "sessions"],
        rows=24,
        cols=100,
        xpx=1000,
        ypx=480,
        extra_env={"KITTY_HERDR_BG_OPACITY": "0.8000"},
    )
    try:
        raw, acts = read_osc_actions(fd, wait_count=1)
        assert acts == [{"action": "ready"}], f"unexpected hub ready: {acts!r}"
        assert b"fg@0.8000" in raw and b"#11111bcc" in raw, (
            "expected opacity-calibrated fmt=vg atlas on 0.8000 float launch"
        )

        snap = {
            "entries": [
                {
                    "key": "session:dev",
                    "section": "session",
                    "state": "open",
                    "title": "dev",
                    "session": "dev",
                    "window_id": 1,
                    "hc_id": "t1",
                }
            ],
            "session_panes": {
                "dev": [
                    {
                        "key": "pane:t1",
                        "section": "pane",
                        "state": "open",
                        "title": "zsh",
                        "session": "dev",
                        "cwd": "/tmp",
                        "window_id": 1,
                        "hc_id": "t1",
                    }
                ]
            },
            "session_tabs": {"dev": [{"panes": ["t1"], "active_hc_id": "t1"}]},
            "machines": [["", "connected"]],
            "error": "",
        }
        os.write(
            fd,
            encode_hub_snapshot_dcs(
                json.dumps(snap), shown=True, view="sessions", current_session="dev"
            ),
        )
        rendered = read_until_bytes(
            fd, b"transparent_background_color1=#11111b@0.8000", timeout=2.0
        )
        assert b"\x1b]21;transparent_background_color1=#11111b@0.8000" in rendered, (
            f"expected OSC 21 transparent_background_color1 at 0.8000: {rendered!r}"
        )
        vg_icap_tl = "\U001000c1".encode()
        if vg_icap_tl not in rendered:
            rendered += read_until_bytes(fd, vg_icap_tl, timeout=1.0)
        assert vg_icap_tl in rendered, (
            "expected inner-frame card caps rewritten to VG_ICAP_TL at 0.8000"
        )

        # Switch Kitty background_opacity dynamically to 1.0 (non-transparent):
        # Hub clears OSC 21 transparent_background_color slots and re-renders opaque VG_CAP_TL.
        os.write(fd, encode_bg_opacity_dcs(1.0))
        opaque_out = read_until_bytes(
            fd, b"\x1b]21;transparent_background_color1;", timeout=2.0
        )
        assert b"\x1b_25a1;c;reply=0\x1b\\" in opaque_out, (
            "expected glyph atlas clear + opaque re-registration on BgOpacity(1.0)"
        )
        assert b"transparent_background_color1=#" not in opaque_out, (
            f"expected OSC 21 slots cleared on BgOpacity(1.0): {opaque_out!r}"
        )
        assert "\U00100000".encode() in opaque_out, (
            "expected opaque VG_CAP_TL after switching to BgOpacity(1.0)"
        )

        os.write(fd, b"q")
        _, acts = read_osc_actions(fd, wait_count=2)
        assert {"action": "back"} in acts, f"unexpected back action: {acts!r}"
        proc.send_signal(signal.SIGTERM)
        assert proc.wait(timeout=2.0) == 0
    finally:
        os.close(fd)
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2.0)


def main() -> None:
    bin_path = str(find_test_binary(REPO))
    print(f"Testing native binary: {bin_path}")
    test_bar(bin_path)
    print("  bar PTY roundtrip (clicks + tab drag): OK")
    test_hub(bin_path)
    print("  hub PTY roundtrip (snapshot + live ANSI preview + top host bar + native Peek): OK")
    test_toast(bin_path)
    print("  toast PTY roundtrip (toast_ready + render + hover + jump/dismiss + hidden): OK")
    test_transfer(bin_path)
    print("  transfer PTY roundtrip (transfer_ready + progress + cancel + done + dismiss): OK")
    test_remote_file(bin_path)
    print("  remote-file PTY roundtrip (ready + file Open + folder Save prompt): OK")
    test_float_opacity_sync(bin_path)
    print("  float opacity sync PTY roundtrip (0.80 OSC 21 + VG_ICAP -> live 1.0 opaque): OK")


if __name__ == "__main__":
    main()
