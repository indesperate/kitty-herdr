from __future__ import annotations

import importlib
from typing import TYPE_CHECKING, Any

from .common import (
    SessionKey,
    kitty_fdt,
    make_pane_cmd,
    pane_launch_args,
)
from .rpc import find_hc_binary

if TYPE_CHECKING:
    from .rpc import HerdrClient


def materialize_session_plan(
    plan: dict[str, Any],
    *,
    pane_titles: dict[str, tuple[str, str]] | None = None,
) -> Any:
    """Convert a daemon-computed SessionPlan JSON into a Kitty Session object."""
    hc_bin = find_hc_binary()
    opts = kitty_fdt().get_options()
    session = importlib.import_module("kitty.session").Session()

    raw_machine = plan.get("machine")
    machine = str(raw_machine) if raw_machine else None
    key = SessionKey(machine, str(plan.get("name") or ""))

    emitted_panes = 0
    for tab_plan in plan.get("tabs") or ():
        panes = tab_plan.get("panes") or ()
        if not panes:
            continue
        layout = str(tab_plan.get("layout") or "splits")
        enabled_layouts = [str(x) for x in (tab_plan.get("enabled_layouts") or ())]
        if not enabled_layouts:
            enabled_layouts = ["splits", "stack"]
        if layout not in enabled_layouts:
            enabled_layouts.append(layout)

        session.add_tab(opts, str(tab_plan.get("title") or ""))
        session.set_layout(layout)
        session.set_enabled_layouts(",".join(enabled_layouts))
        if (layout_state := tab_plan.get("layout_state")) is not None:
            session.tabs[-1].layout_state = layout_state

        for pane in panes:
            hc_id = str(pane["hc_id"])
            cwd = str(pane.get("cwd") or "")
            is_task = bool(pane.get("is_task"))
            session.add_window(
                [
                    "--type=window",
                    *pane_launch_args(key, hc_id, cwd),
                    *make_pane_cmd(hc_bin, hc_id, is_task=is_task),
                ]
            )
            if old_wid := int(pane.get("serialized_id") or 0):
                session.tabs[-1].windows[-1].serialized_id = old_wid
            emitted_panes += 1
            if pane_titles is not None:
                pane_titles[hc_id] = (
                    str(pane.get("default_title") or key.display),
                    str(pane.get("initial_title") or key.display),
                )

        active_idx = int(tab_plan.get("active_window_idx") or 0)
        if 0 <= active_idx < len(session.tabs[-1].windows):
            session.tabs[-1].active_window_idx = active_idx

    if session.tabs:
        active_tab_idx = int(plan.get("active_tab_index") or 0)
        if active_tab_idx < 0 or active_tab_idx >= len(session.tabs):
            active_tab_idx = 0
        session.focus_tab(str(active_tab_idx))
        session.focus_os_window = True
    session.num_of_windows_in_definition = emitted_panes
    return session


def build_or_create_session(
    client: HerdrClient,
    key: SessionKey,
    *,
    pane_titles: dict[str, tuple[str, str]] | None = None,
) -> Any:
    plan = client.plan_open_session(key.machine, key.name)
    return materialize_session_plan(plan, pane_titles=pane_titles)
