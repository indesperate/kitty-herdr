from __future__ import annotations

import importlib
from typing import Any

from .common import (
    SessionKey,
    find_hc_binary,
    kitty_fdt,
    make_pane_cmd,
    pane_launch_args,
)


def materialize_session_plan(
    plan: dict[str, Any],
) -> tuple[Any, dict[str, tuple[str, str]]]:
    """Apply a normalized daemon SessionPlan to Kitty, retaining titles for binding."""
    if not isinstance(plan, dict) or not plan.get("tabs"):
        raise ValueError("Daemon returned an empty session plan")
    key = SessionKey(plan["machine"], plan["name"])
    hc_bin = find_hc_binary()
    opts = kitty_fdt().get_options()
    session = importlib.import_module("kitty.session").Session()
    pane_titles: dict[str, tuple[str, str]] = {}

    for tab in plan["tabs"]:
        session.add_tab(opts, tab["title"])
        session.set_layout(tab["layout"])
        session.set_enabled_layouts(",".join(tab["enabled_layouts"]))
        if tab["layout_state"] is not None:
            session.tabs[-1].layout_state = tab["layout_state"]

        for pane in tab["panes"]:
            hc_id = pane["hc_id"]
            session.add_window(
                [
                    "--type=window",
                    *pane_launch_args(key, hc_id, pane["cwd"]),
                    *make_pane_cmd(hc_bin, hc_id),
                ]
            )
            if old_wid := pane["serialized_id"]:
                session.tabs[-1].windows[-1].serialized_id = old_wid
            pane_titles[hc_id] = (
                pane["default_title"] or key.display,
                pane["initial_title"] or key.display,
            )
        session.tabs[-1].active_window_idx = tab["active_window_idx"]

    session.focus_tab(str(plan["active_tab_index"]))
    session.focus_os_window = True
    session.num_of_windows_in_definition = plan["pane_count"]
    return session, pane_titles
