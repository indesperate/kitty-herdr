from __future__ import annotations

import importlib
import json
import os
import re
import secrets
import shutil
import subprocess
from contextlib import suppress
from typing import TYPE_CHECKING, Any, NamedTuple, NotRequired, TypedDict

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator, Sequence

HOME = os.path.expanduser("~")
HUB_WIDTH_PCT = 80
HUB_HEIGHT_PCT = 65
PEEK_WIDTH_PCT = 82
PEEK_HEIGHT_PCT = 78
HUB_VIEW_INBOX = "inbox"
HUB_VIEW_TREE = "tree"

_DEFAULT_HISTORY_LINES = 2000

USER_VAR_HC_ACTION = "hc_act"
USER_VAR_HC_HUB = "hc_hub"
USER_VAR_HC_PEEK = "hc_peek"
USER_VAR_HC_BAR = "hc_bar"
USER_VAR_HC_ID = "hc_id"
USER_VAR_HC_SESSION = "hc_session"
LABEL_KITTY_SESSION = "kitty_session"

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
        "herdr-hc-task",
        "herdr-hc-peek",
        "kitty-herdr",
    }
)
WRAPPER_TITLES = WRAPPER_BIN_NAMES | {"sh"}
SHELL_BIN_NAMES = frozenset({"sh", "bash", "zsh", "fish", "dash", "ash"})

_ADJECTIVES = (
    "amber",
    "brisk",
    "calm",
    "cedar",
    "clear",
    "coral",
    "crisp",
    "dawn",
    "ember",
    "frost",
    "ivory",
    "lunar",
    "misty",
    "olive",
    "quiet",
    "swift",
)
_NOUNS = (
    "brook",
    "cliff",
    "cloud",
    "crane",
    "finch",
    "fjord",
    "fox",
    "grove",
    "hawk",
    "maple",
    "otter",
    "peak",
    "pine",
    "reef",
    "river",
    "stone",
)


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
    with suppress(ImportError):
        if found := importlib.import_module("kitty.utils").which("kitty-herdr"):
            return str(found)
    if found := shutil.which("kitty-herdr"):
        return str(found)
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


def random_session_name() -> str:
    return f"{secrets.choice(_ADJECTIVES)}-{secrets.choice(_NOUNS)}"


def validate_session_name(raw: str) -> str:
    name = raw.strip()
    if not name or ":" in name or "\n" in name or "\r" in name:
        raise ValueError(
            f"Invalid session name {raw!r}: cannot be empty or contain ':'."
        )
    return name


_MACHINE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9._-]{0,31}$")


def validate_machine_name(raw: str) -> str:
    name = raw.strip()
    if not name or not _MACHINE_NAME_RE.match(name) or name == "local":
        raise ValueError(
            f"Invalid machine name {raw!r}: use 1-32 of a-z, 0-9, '.', '_', '-'."
        )
    return name


def split_session_display(session: str) -> tuple[str | None, str]:
    if ":" in session:
        machine, name = session.split(":", 1)
        return machine or None, name
    return None, session


def parse_session_spec(raw: str) -> SessionKey:
    machine, name_part = split_session_display(raw.strip())
    machine = machine.strip() or None if machine else None
    try:
        name = validate_session_name(name_part)
    except ValueError as exc:
        raise ValueError(
            f"Invalid session name {raw!r}: cannot be empty or contain ':'."
        ) from exc
    return SessionKey(machine, name)


def log_kitty_error(msg: str) -> None:
    with suppress(ImportError):
        importlib.import_module("kitty.utils").log_error(msg)


def kitty_fdt() -> Any:
    return importlib.import_module("kitty.fast_data_types")


def schedule_kitty_timer(
    interval: float, callback: Callable[[int | None], None]
) -> int | None:
    try:
        return int(kitty_fdt().add_timer(callback, interval, False))
    except (ImportError, RuntimeError):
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


def qualify_address(address: str, machine: str | None) -> str:
    if address and machine and "/" not in address:
        return f"{machine}/{address}"
    return address


def term_cwd(term: dict[str, Any]) -> str:
    fg = term.get("foreground")
    fg_cwd = fg.get("cwd") if isinstance(fg, dict) else None
    return str(fg_cwd or term.get("cwd") or "")


def term_label_session(term: dict[str, Any]) -> str:
    labels = term.get("labels")
    if isinstance(labels, dict):
        return str(labels.get(LABEL_KITTY_SESSION) or "")
    return ""


def term_is_task(term: dict[str, Any]) -> bool:
    return not term.get("rm", True)


def term_is_restorable(term: dict[str, Any]) -> bool:
    return term.get("state") == "live" or term_is_task(term)


def term_is_live_with_pid(term: dict[str, Any]) -> bool:
    return term.get("state") == "live" and term.get("pid") is not None


def term_is_lost(term: dict[str, Any]) -> bool:
    return term.get("state") == "live" and (
        term.get("pid") is None or term.get("reason") is not None
    )


def listing_terms_by_addr(listing: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    return {
        str(t["address"]): t
        for t in ((listing or {}).get("terminals") or ())
        if isinstance(t, dict) and t.get("address")
    }


def listing_machine_states(listing: dict[str, Any] | None) -> dict[str, str]:
    return {
        str(m["name"]): str(m.get("state") or "")
        for m in ((listing or {}).get("machines") or ())
        if isinstance(m, dict) and m.get("name")
    }


def term_session_name(
    addr: str, terms_by_addr: dict[str, dict[str, Any]]
) -> str | None:
    cur = addr
    visited: set[str] = set()
    while cur and cur not in visited:
        visited.add(cur)
        info = terms_by_addr.get(cur)
        if info is None:
            break
        if name := term_label_session(info):
            return name
        raw_parent = info.get("parent")
        if not raw_parent:
            break
        cur = qualify_address(str(raw_parent), addr_machine(cur))
    return None


def session_restorable_terms(
    key: SessionKey, terms_by_addr: dict[str, dict[str, Any]]
) -> list[tuple[str, dict[str, Any]]]:
    return [
        (addr, info)
        for addr, info in terms_by_addr.items()
        if addr_machine(addr) == key.machine
        and term_is_restorable(info)
        and term_session_name(addr, terms_by_addr) == key.name
    ]


def snapshot_layout_payload(snapshot: SessionSnapshot) -> dict[str, Any]:
    return {
        "active_tab_index": snapshot["active_tab_index"],
        "tabs": snapshot["tabs"],
    }


def make_single_tab_snap(hc_id: str, *, title: str = "") -> TabSnap:
    return {
        "title": title,
        "layout": "splits",
        "enabled_layouts": ["splits", "stack"],
        "layout_state": None,
        "active_hc_id": hc_id,
        "windows": [{"hc_id": hc_id, "kitty_window_id": 0}],
    }


def make_initial_snapshot(
    hc_id: str, *, updated_ms: int | None = None
) -> SessionSnapshot:
    snap: SessionSnapshot = {
        "active_tab_index": 0,
        "tabs": [make_single_tab_snap(hc_id)],
    }
    if updated_ms is not None:
        snap["updated_ms"] = updated_ms
    return snap


def normalize_hub_view(raw: str | None) -> str:
    return HUB_VIEW_TREE if raw == HUB_VIEW_TREE else HUB_VIEW_INBOX


_NON_ASCII_RE = re.compile(r"[^\x00-\x7f]")
_TRAILING_CURRENT_SESSION_RE = re.compile(
    r'(?:,)?"current_session":"(?:[^"\\]|\\.)*"$'
)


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
    if current_session:
        if body.endswith(',"current_session":""'):
            body = body[: -len(',"current_session":""')]
        elif body == '{"current_session":""':
            body = "{"
        else:
            body = _TRAILING_CURRENT_SESSION_RE.sub("", body)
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


def encode_hub_reply_dcs(
    req_id: int, *, error: str | None = None, machine: str | None = None
) -> bytes:
    payload: dict[str, Any] = {"herdr": "reply", "id": req_id}
    if error is not None:
        payload["error"] = error
    if machine:
        payload["machine"] = machine
    return encode_hub_dcs(payload)


def encode_bar_state_dcs(payload: dict[str, Any]) -> bytes:
    return encode_hub_dcs({"herdr": "bar", **payload})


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


def make_pane_cmd(
    hc_bin: str, address: str, *, is_task: bool, remove_on_close: bool = True
) -> list[str]:
    # Peek floats pass remove_on_close=False so dismissing them keeps the task record.
    hist = str(_history_lines())
    if not is_task:
        return [hc_bin, "attach", "--history", hist, address]
    script = (
        '"$1" attach --history "$2" "$3" 2>/dev/null || "$1" read --lines "$2" "$3"; '
        'printf "\\n[%s — press Enter to close]" "$3"; '
        "IFS= read -r _"
    )
    if remove_on_close:
        script += '; "$1" rm "$3" 2>/dev/null || true'
    argv0 = "herdr-hc-task" if remove_on_close else "herdr-hc-peek"
    return ["/bin/sh", "-c", script, argv0, hc_bin, hist, address]


def pane_launch_args(key: SessionKey, hc_id: str, cwd: str | None) -> list[str]:
    args = [
        f"--var={USER_VAR_HC_SESSION}={key.display}",
        f"--var={USER_VAR_HC_ID}={hc_id}",
    ]
    # `hc attach` runs locally; only pass Kitty --cwd for local sessions.
    if not key.machine and cwd and os.path.isdir(cwd):
        args.append(f"--cwd={cwd}")
    return args


def _argv_program_title(argv: Sequence[Any] | None) -> str:
    if not argv:
        return ""
    parts = [str(x).strip() for x in argv if str(x).strip()]
    if not parts:
        return ""
    prog = os.path.basename(parts[0]).lstrip("-")
    if prog in SHELL_BIN_NAMES and len(parts) >= 3 and parts[1] in ("-c", "-lc"):
        cmd_line = " ".join(parts[2].split())
        if cmd_line:
            return cmd_line[:40]
    if prog in WRAPPER_BIN_NAMES:
        return ""
    return prog


def term_window_titles(
    term: dict[str, Any] | None,
    *,
    fallback_argv: Sequence[Any] = (),
    fallback: str = "",
) -> tuple[str, str]:
    info = term if isinstance(term, dict) else {}
    live_title = " ".join(str(info.get("title") or "").split())
    fg = info.get("foreground")
    fg_argv = fg.get("argv") if isinstance(fg, dict) else None
    root_argv = info.get("argv")

    fg_prog = _argv_program_title(fg_argv if isinstance(fg_argv, list) else None)
    root_prog = _argv_program_title(root_argv if isinstance(root_argv, list) else None)
    fb_prog = _argv_program_title(fallback_argv)
    fb_clean = " ".join(fallback.split())

    default_title = root_prog or fb_prog or fg_prog or fb_clean
    initial_title = live_title or fg_prog or default_title
    return default_title, initial_title
