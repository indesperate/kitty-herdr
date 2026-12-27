from __future__ import annotations

import importlib
import json
import os
import re
import shutil
import subprocess
from contextlib import suppress
from typing import TYPE_CHECKING, Any, NamedTuple, NotRequired, TypedDict

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

HOME = os.path.expanduser("~")
HUB_VIEW_ACTIVITY = "activity"
HUB_VIEW_SESSIONS = "sessions"
HUB_VIEW_SEARCH = "search"

_DEFAULT_HISTORY_LINES = 2000

USER_VAR_HC_ACTION = "hc_act"
USER_VAR_HC_HUB = "hc_hub"
USER_VAR_HC_BAR = "hc_bar"
USER_VAR_HC_PEEK = "hc_peek"
USER_VAR_HC_TOAST = "hc_toast"
USER_VAR_HC_TRANSFER = "hc_transfer"
USER_VAR_HC_REMOTE_FILE = "hc_remote_file"
USER_VAR_HC_ID = "hc_id"
USER_VAR_HC_SESSION = "hc_session"

RECOVERABLE_ERRORS = (
    OSError,
    RuntimeError,
    ValueError,
    KeyError,
    subprocess.SubprocessError,
)

WRAPPER_BIN_NAMES = frozenset(
    {
        "hc",
        "herdr-core",
        "herdr-hc-wrap",
        "kitty-herdr",
    }
)
WRAPPER_TITLES = WRAPPER_BIN_NAMES | {"sh"}


class SessionKey(NamedTuple):
    machine: str | None
    name: str

    @property
    def display(self) -> str:
        return f"{self.machine}:{self.name}" if self.machine else self.name


class WindowSnap(TypedDict):
    hc_id: str
    kitty_window_id: int


class TabSnap(TypedDict):
    title: str
    layout: str
    enabled_layouts: list[str]
    layout_state: dict[str, Any] | None
    active_hc_id: str | None
    windows: list[WindowSnap]


class SessionSnapshot(TypedDict):
    active_tab_index: int
    tabs: list[TabSnap]
    updated_ms: NotRequired[int]


def _which_executable(name: str) -> str | None:
    with suppress(ImportError):
        if found := importlib.import_module("kitty.utils").which(name):
            return str(found)
    if found := shutil.which(name):
        return str(found)
    return None


def _recorded_bin_candidate() -> str | None:
    herdr_root = os.path.dirname(os.path.realpath(__file__))
    path_file = os.path.join(herdr_root, "_bin_path")
    with suppress(OSError):
        with open(path_file, encoding="utf-8") as fh:
            raw = fh.read().strip()
        if raw:
            return os.path.expanduser(raw)
    return None


def _mise_shim_candidate() -> str:
    data_dir = (os.environ.get("MISE_DATA_DIR") or "").strip()
    if data_dir:
        base = os.path.expanduser(data_dir)
    else:
        xdg_data = (os.environ.get("XDG_DATA_HOME") or "").strip()
        root = (
            os.path.expanduser(xdg_data)
            if xdg_data
            else os.path.expanduser("~/.local/share")
        )
        base = os.path.join(root, "mise")
    return os.path.join(base, "shims", "kitty-herdr")


def find_ui_binary() -> str:
    if override := (os.environ.get("KITTY_HERDR_BIN") or "").strip():
        expanded = os.path.expanduser(override)
        if os.path.isfile(expanded) and os.access(expanded, os.X_OK):
            return expanded
    if (
        (recorded := _recorded_bin_candidate())
        and os.path.isfile(recorded)
        and os.access(recorded, os.X_OK)
    ):
        return recorded
    if found := _which_executable("kitty-herdr"):
        return found
    repo_root = os.path.dirname(
        os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
    )
    for cand in (
        _mise_shim_candidate(),
        os.path.expanduser("~/.local/bin/kitty-herdr"),
        os.path.expanduser("~/.cargo/bin/kitty-herdr"),
        os.path.join(repo_root, "target", "release", "kitty-herdr"),
        os.path.join(repo_root, "target", "debug", "kitty-herdr"),
    ):
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    raise FileNotFoundError(
        "Could not find `kitty-herdr` via KITTY_HERDR_BIN, herdr/_bin_path, PATH, mise shims, ~/.local/bin, ~/.cargo/bin, or target/"
    )


def find_hc_binary() -> str:
    for name in ("hc", "herdr-core"):
        if found := _which_executable(name):
            return found
        local = os.path.expanduser(f"~/.local/bin/{name}")
        if os.path.isfile(local) and os.access(local, os.X_OK):
            return local
    raise FileNotFoundError(
        "Could not find `hc` or `herdr-core` in PATH or ~/.local/bin"
    )


def parse_session_spec(raw: str) -> SessionKey:
    """Parse Kitty user variables, including untrusted window tags."""
    prefix, sep, name = raw.strip().partition(":")
    if not sep:
        name, prefix = prefix, ""
    name = name.strip()
    if not name or ":" in name or "\n" in name or "\r" in name:
        raise ValueError(
            f"Invalid session name {raw!r}: cannot be empty or contain ':'."
        )
    return SessionKey(prefix.strip() or None, name)


def log_kitty_error(msg: str) -> None:
    with suppress(ImportError):
        importlib.import_module("kitty.utils").log_error(msg)


def kitty_fdt() -> Any:
    return importlib.import_module("kitty.fast_data_types")


def schedule_kitty_timer(
    interval: float,
    callback: Callable[[int | None], None],
    *,
    repeats: bool = False,
) -> int | None:
    try:
        return int(kitty_fdt().add_timer(callback, interval, repeats))
    except (ImportError, RuntimeError):
        if not repeats:
            callback(None)
        return None


def cancel_kitty_timer(timer_id: int | None) -> None:
    if timer_id is not None:
        with suppress(ImportError, RuntimeError):
            kitty_fdt().remove_timer(timer_id)


def iter_tm_windows(tm: Any) -> Iterator[Any]:
    for tab in tm.tabs:
        yield from tab


def encode_hub_dcs(msg: dict[str, Any]) -> bytes:
    body = (
        "@kitty-cmd" + json.dumps(msg, separators=(",", ":"), ensure_ascii=True)
    ).encode("ascii")
    return b"\x1bP" + body + b"\x1b\\"


def decode_hub_osc_value(raw: str) -> dict[str, Any]:
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise TypeError("Hub OSC payload must be a JSON object.")
    return data


def addr_machine(address: str) -> str | None:
    if "/" in address:
        return address.partition("/")[0] or None
    return None


def normalize_hub_view(raw: str | None) -> str:
    if raw == HUB_VIEW_SEARCH:
        return HUB_VIEW_SEARCH
    if raw == HUB_VIEW_ACTIVITY:
        return HUB_VIEW_ACTIVITY
    return HUB_VIEW_SESSIONS


_NON_ASCII_RE = re.compile(r"[^\x00-\x7f]")


def _escape_non_ascii_match(match: re.Match[str]) -> str:
    cp = ord(match.group(0))
    if cp <= 0xFFFF:
        return f"\\u{cp:04x}"
    cp -= 0x10000
    return f"\\u{0xD800 + (cp >> 10):04x}\\u{0xDC00 + (cp & 0x3FF):04x}"


def encode_hub_snapshot_dcs(
    snapshot_json: str,
    *,
    shown: bool = False,
    view: str | None = None,
    current_session: str = "",
) -> bytes:
    raw = snapshot_json.strip()
    if not (raw.startswith("{") and raw.endswith("}")):
        raise ValueError("Hub snapshot JSON must be a JSON object string.")
    body = raw[:-1]
    if not body.isascii():
        body = _NON_ASCII_RE.sub(_escape_non_ascii_match, body)

    parts = [
        '"herdr":"snapshot"',
        '"shown":true' if shown else '"shown":false',
    ]
    if view is not None:
        parts.append(
            f'"view":{json.dumps(normalize_hub_view(view), ensure_ascii=True)}'
        )
    if current_session:
        parts.append(
            f'"current_session":{json.dumps(current_session, ensure_ascii=True)}'
        )
    sep = "" if body == "{" else ","
    frame = f"@kitty-cmd{body}{sep}{','.join(parts)}}}".encode("ascii")
    return b"\x1bP" + frame + b"\x1b\\"


def encode_hub_hidden_dcs() -> bytes:
    return encode_hub_dcs({"herdr": "hidden"})


def encode_hub_reply_dcs(req_id: int, *, error: str | None = None) -> bytes:
    payload: dict[str, Any] = {"herdr": "reply", "id": req_id}
    if error is not None:
        payload["error"] = error
    return encode_hub_dcs(payload)


def encode_hub_preview_dcs(window_id: int, lines: list[str]) -> bytes:
    return encode_hub_dcs(
        {"herdr": "preview", "window_id": int(window_id), "lines": lines}
    )


def encode_bar_state_dcs(payload: dict[str, Any]) -> bytes:
    return encode_hub_dcs({"herdr": "bar", **payload})


def encode_toast_dcs(payload: dict[str, Any]) -> bytes:
    return encode_hub_dcs({"herdr": "toast", **payload})


def encode_transfer_dcs(payload: dict[str, Any]) -> bytes:
    return encode_hub_dcs({"herdr": "transfer", **payload})


def encode_remote_file_dcs(payload: dict[str, Any]) -> bytes:
    return encode_hub_dcs({"herdr": "remote_file", **payload})


def encode_bg_opacity_dcs(opacity: float) -> bytes:
    clamped = max(0.0, min(1.0, float(opacity)))
    return encode_hub_dcs({"herdr": "bg_opacity", "opacity": round(clamped, 4)})


def _history_lines() -> int:
    with suppress(ImportError, RuntimeError):
        opts = kitty_fdt().get_options()
        lines = int(opts.scrollback_lines)
        if lines >= 0:
            return lines
    return _DEFAULT_HISTORY_LINES


def make_attach_exec_prefix(hc_bin: str, address: str) -> list[str]:
    # Drops Kitty's trailing shell argv and replaces /bin/sh with `hc attach`.
    return [
        "/bin/sh",
        "-c",
        'exec "$1" attach --history "$2" "$3"',
        "herdr-hc-wrap",
        hc_bin,
        str(_history_lines()),
        address,
    ]


def make_pane_cmd(hc_bin: str, address: str) -> list[str]:
    return [hc_bin, "attach", "--history", str(_history_lines()), address]


def pane_launch_args(key: SessionKey, hc_id: str, cwd: str | None) -> list[str]:
    args = [
        f"--var={USER_VAR_HC_SESSION}={key.display}",
        f"--var={USER_VAR_HC_ID}={hc_id}",
    ]
    # `hc attach` runs locally; only pass Kitty --cwd for local sessions.
    if not key.machine and cwd and os.path.isdir(cwd):
        args.append(f"--cwd={cwd}")
    return args
