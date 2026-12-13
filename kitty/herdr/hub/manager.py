from __future__ import annotations

import importlib
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from ..common import (
    HOME,
    HUB_HEIGHT_PCT,
    HUB_VIEW_INBOX,
    HUB_WIDTH_PCT,
    RECOVERABLE_ERRORS,
    USER_VAR_HC_BAR,
    USER_VAR_HC_HUB,
    USER_VAR_HC_PEEK,
    USER_VAR_HC_TOAST,
    find_ui_binary,
    kitty_fdt,
    log_kitty_error,
    make_pane_cmd,
    normalize_hub_view,
)
from ..rpc import find_hc_binary

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

_GLASS_FLOAT_CHROME = (
    "opacity=0.95 border-style=none border-radius=8pt "
    "shadow=24px shadow-color=#000000@0.6 shadow-offset=0,8 modal=no"
)
_FLOAT_SPEC = f"size={HUB_WIDTH_PCT}%x{HUB_HEIGHT_PCT}% anchor=center {_GLASS_FLOAT_CHROME}"
_PEEK_FLOAT_SPEC = (
    f"size={HUB_WIDTH_PCT}%x{HUB_HEIGHT_PCT}% anchor=center "
    "opacity=0.95 border-style=solid border-width=1pt border-radius=8pt "
    "border-color=#585b70 border-active-color=#94e2d5 "
    "shadow=24px shadow-color=#000000@0.6 shadow-offset=0,8 modal=no"
)
_BAR_DOCK_SPEC = "edge=top size=2 focusable=no"
_TOAST_FLOAT_SPEC = (
    f"size=46x3 anchor=bottom-right offset=-1,-1 focusable=no {_GLASS_FLOAT_CHROME}"
)


def _zero_border() -> int:
    return 0


def _disable_dock_border(win: Any, tm: Any) -> None:
    """Disable Kitty's os-window-dock bottom border on the Top Bar so the active
    attached tab merges seamlessly into the terminal pane below (browser-tab look)
    while keeping internal split borders between terminal panes intact."""
    if win is None or getattr(win, "effective_border", None) is _zero_border:
        return
    with suppress(*RECOVERABLE_ERRORS, AttributeError, TypeError):
        win.effective_border = _zero_border
        tab = getattr(tm, "active_tab", None)
        relayout = getattr(tab, "relayout", None) if tab is not None else None
        if callable(relayout):
            relayout()


class HubWindowManager:
    """Manages native Kitty float-os-window Hub, Toast, top dock bars, and Peek overlays."""

    def __init__(
        self,
        boss: Any,
        *,
        on_hidden: Callable[[Any], None] | None = None,
    ) -> None:
        self.boss = boss
        self._on_hidden = on_hidden
        self._os_window_views: dict[int, str] = {}
        self._launching_bar_os_wids: set[int] = set()
        self._launching_toast_os_wids: set[int] = set()

    def _iter_tm_floats(self, tm: Any) -> Iterator[Any]:
        if tm is None:
            return
        for grp in list(tm.os_window_floats):
            yield from grp

    def _iter_tm_docks(self, tm: Any) -> Iterator[Any]:
        if tm is None:
            return
        for grp in list(getattr(tm, "os_window_docks", ())):
            yield from grp

    def is_hub_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_HUB))

    def is_bar_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_BAR))

    def is_peek_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_PEEK))

    def is_toast_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_TOAST))

    def is_float_window(self, window: Any) -> bool:
        return (
            self.is_hub_window(window)
            or self.is_bar_window(window)
            or self.is_peek_window(window)
            or self.is_toast_window(window)
        )

    def find_float_in_tm(self, tm: Any) -> Any:
        return next(
            (w for w in self._iter_tm_floats(tm) if self.is_hub_window(w)),
            None,
        )

    def find_bar_in_tm(self, tm: Any) -> Any:
        return next(
            (w for w in self._iter_tm_docks(tm) if self.is_bar_window(w)),
            None,
        )

    def find_toast_in_tm(self, tm: Any) -> Any:
        return next(
            (w for w in self._iter_tm_floats(tm) if self.is_toast_window(w)),
            None,
        )

    def note_bar_ready(self, os_wid: int) -> None:
        self._launching_bar_os_wids.discard(os_wid)

    def note_bar_closed(self, os_wid: int) -> None:
        self._launching_bar_os_wids.discard(os_wid)

    def is_toast_launching(self, os_wid: int) -> bool:
        return os_wid in self._launching_toast_os_wids

    def note_toast_ready(self, os_wid: int) -> None:
        self._launching_toast_os_wids.discard(os_wid)

    def note_toast_closed(self, os_wid: int) -> None:
        self._launching_toast_os_wids.discard(os_wid)

    def _ensure_chrome_window(
        self,
        tm: Any,
        *,
        finder: Callable[[Any], Any],
        launching_set: set[int],
        launch_args: list[str],
        subcmd: str,
    ) -> Any:
        if tm is None:
            return None
        if (existing := finder(tm)) is not None:
            return existing
        os_wid = int(tm.os_window_id)
        if os_wid in launching_set:
            return None
        target_tab = tm.active_tab or (tm.tabs[0] if tm.tabs else None)
        if target_tab is None:
            return None
        launching_set.add(os_wid)
        try:
            launch_mod = importlib.import_module("kitty.launch")
            ui_bin = find_ui_binary()
            opts, _ = launch_mod.parse_launch_args(launch_args)
            win = launch_mod.launch(
                self.boss,
                opts,
                [ui_bin, subcmd],
                target_tab=target_tab,
                force_target_tab=True,
                use_launch_wrapper=False,
            )
        except (*RECOVERABLE_ERRORS, AttributeError, ImportError, SystemExit) as exc:
            log_kitty_error(f"herdr {subcmd} launch failed: {exc}")
            launching_set.discard(os_wid)
            return None
        if win is None:
            launching_set.discard(os_wid)
        return win

    def disable_bar_border(self, win: Any, tm: Any) -> None:
        _disable_dock_border(win, tm)

    def ensure_bar_in_tm(self, tm: Any) -> Any:
        win = self._ensure_chrome_window(
            tm,
            finder=self.find_bar_in_tm,
            launching_set=self._launching_bar_os_wids,
            launch_args=[
                "--type=os-window-dock",
                f"--dock-spec={_BAR_DOCK_SPEC}",
                "--keep-focus",
                "--spacing=padding-h=0",
                "--spacing=padding-v=0",
                "--spacing=margin=0",
                f"--var={USER_VAR_HC_BAR}=1",
                f"--cwd={HOME}",
            ],
            subcmd="bar",
        )
        self.disable_bar_border(win, tm)
        return win

    def ensure_toast_in_tm(self, tm: Any) -> Any:
        return self._ensure_chrome_window(
            tm,
            finder=self.find_toast_in_tm,
            launching_set=self._launching_toast_os_wids,
            launch_args=[
                "--type=float-os-window",
                f"--float-spec={_TOAST_FLOAT_SPEC}",
                "--keep-focus",
                "--spacing=padding=0",
                "--spacing=margin=0",
                f"--var={USER_VAR_HC_TOAST}=1",
                f"--cwd={HOME}",
            ],
            subcmd="toast",
        )

    def show_toast_in_tm(self, tm: Any) -> Any:
        if tm is None:
            return None
        os_wid = int(tm.os_window_id)
        self.hide_all_toasts(except_os_wid=os_wid)
        toast_win = self.find_toast_in_tm(tm)
        if toast_win is None:
            return self.ensure_toast_in_tm(tm)
        prev_active = getattr(tm, "active_window", None)
        tab, grp = self._synced_float_tab(toast_win)
        if (
            tab is not None
            and grp is not None
            and grp.floating is not None
            and bool(grp.floating.hidden)
        ):
            tab.set_float_hidden(toast_win, False)
            if (
                prev_active is not None
                and prev_active is not toast_win
                and getattr(tm, "active_window", None) is toast_win
            ):
                self.boss.set_active_window(
                    prev_active.id, switch_os_window_if_needed=False
                )
        return toast_win

    def hide_toast_in_os_window(self, os_wid: int) -> bool:
        tm = self.boss.os_window_map.get(os_wid)
        toast_win = self.find_toast_in_tm(tm)
        if toast_win is None:
            return False
        tab, grp = self._synced_float_tab(toast_win)
        if tab is None or not self._group_is_visible(grp):
            return False
        return bool(tab.set_float_hidden(toast_win, True))

    def hide_all_toasts(self, *, except_os_wid: int | None = None) -> bool:
        hid = False
        for tm in list(self.boss.all_tab_managers):
            os_wid = int(tm.os_window_id)
            if except_os_wid is not None and os_wid == except_os_wid:
                continue
            if self.hide_toast_in_os_window(os_wid):
                hid = True
        return hid

    def _set_hub_float_spec(self, hub_win: Any, spec_str: str) -> None:
        tab, grp = self._synced_float_tab(hub_win)
        if tab is None or grp is None or grp.floating is None:
            return
        types_mod = importlib.import_module("kitty.types")
        spec = types_mod.parse_float_spec(spec_str)._replace(
            hidden=bool(grp.floating.hidden)
        )
        tab.set_float_spec(hub_win, spec)

    def restore_hub_float_spec(self, os_wid: int) -> None:
        tm = self.boss.os_window_map.get(os_wid)
        if (hub_win := self.find_float_in_tm(tm)) is not None:
            self._set_hub_float_spec(hub_win, _FLOAT_SPEC)

    def open_peek_in_tm(self, tm: Any, hc_id: str) -> Any:
        if tm is None or not hc_id:
            return None
        self.close_all_peeks()
        hub_win = self.find_float_in_tm(tm)
        if hub_win is None or not self.is_float_visible(hub_win):
            return None
        tab, _grp = self._synced_float_tab(hub_win)
        if tab is None:
            return None
        os_wid = int(tm.os_window_id)
        launch_mod = importlib.import_module("kitty.launch")
        self._set_hub_float_spec(hub_win, _PEEK_FLOAT_SPEC)
        opts, _ = launch_mod.parse_launch_args(
            [
                "--type=overlay",
                f"--var={USER_VAR_HC_PEEK}=1",
                f"--cwd={HOME}",
            ]
        )
        win = launch_mod.launch(
            self.boss,
            opts,
            make_pane_cmd(find_hc_binary(), hc_id),
            target_tab=tab,
            force_target_tab=True,
            use_launch_wrapper=False,
            overlay_target=hub_win,
        )
        if win is not None:
            self.boss.focus_os_window(os_wid)
            return win
        self._set_hub_float_spec(hub_win, _FLOAT_SPEC)
        return None

    def close_peek_in_os_window(self, os_wid: int) -> bool:
        tm = self.boss.os_window_map.get(os_wid)
        closed = False
        for win in list(self._iter_tm_floats(tm)):
            if self.is_peek_window(win):
                self.boss.mark_window_for_close(win)
                closed = True
        if closed:
            self.restore_hub_float_spec(os_wid)
        return closed

    def close_all_peeks(self) -> bool:
        closed = False
        for tm in list(self.boss.all_tab_managers):
            if self.close_peek_in_os_window(int(tm.os_window_id)):
                closed = True
        return closed

    def _float_group_readonly(self, win: Any) -> Any:
        if win is None:
            return None
        tm = self.boss.os_window_map.get(win.os_window_id)
        if tm is not None:
            for grp in list(tm.os_window_floats):
                if any(w is win for w in grp):
                    return grp
        tab = win.tabref()
        return tab.windows.float_for_window_id(int(win.id)) if tab is not None else None

    def _synced_float_tab(self, win: Any) -> tuple[Any, Any]:
        if win is None:
            return None, None
        tm = self.boss.os_window_map.get(win.os_window_id)
        if tm is not None:
            tm.sync_os_window_docks()
        tab = win.tabref()
        if tab is None:
            return None, None
        return tab, tab.windows.float_for_window_id(int(win.id))

    @staticmethod
    def _group_is_visible(grp: Any) -> bool:
        return (
            grp is not None
            and grp.floating is not None
            and not bool(grp.floating.hidden)
        )

    def is_float_visible(self, win: Any) -> bool:
        return self._group_is_visible(self._float_group_readonly(win))

    def is_any_hub_visible(self) -> bool:
        for tm in list(self.boss.all_tab_managers):
            for grp in list(tm.os_window_floats):
                if self._group_is_visible(grp) and any(
                    self.is_hub_window(w) for w in grp
                ):
                    return True
        return False

    def view_for_os_window(self, os_wid: int) -> str:
        return self._os_window_views.get(os_wid, HUB_VIEW_INBOX)

    def set_view_for_os_window(self, os_wid: int, view: str) -> None:
        self._os_window_views[os_wid] = normalize_hub_view(view)

    def is_hub_focused_in_tm(self, tm: Any) -> bool:
        if tm is None:
            return False
        os_wid = int(tm.os_window_id)
        with suppress(ImportError, RuntimeError):
            fdt = kitty_fdt()
            if fdt.os_window_is_invisible(os_wid):
                return False
            if int(fdt.current_focused_os_window_id()) != os_wid:
                return False
        hub_win = self.find_float_in_tm(tm)
        return (
            hub_win is not None
            and self.is_float_visible(hub_win)
            and tm.active_window is hub_win
        )

    def show_in_tm(self, tm: Any, *, view: str = HUB_VIEW_INBOX) -> tuple[Any, bool]:
        os_wid = int(tm.os_window_id)
        target_view = normalize_hub_view(view)
        prev_view = self._os_window_views.get(os_wid)
        self._os_window_views[os_wid] = target_view
        self.close_all_peeks()
        self.hide_all_floats(except_os_wid=os_wid)
        hub_win = self.find_float_in_tm(tm)
        if hub_win is not None:
            tab, grp = self._synced_float_tab(hub_win)
            was_visible = self._group_is_visible(grp)
            if tab is not None and grp is not None and grp.floating is not None:
                tab.set_float_hidden(hub_win, False)
            self.boss.set_active_window(hub_win.id, switch_os_window_if_needed=False)
            self.boss.focus_os_window(os_wid)
            return hub_win, (not was_visible or prev_view != target_view)

        target_tab = tm.active_tab or (tm.tabs[0] if tm.tabs else None)
        if target_tab is None:
            return None, False
        launch_mod = importlib.import_module("kitty.launch")
        ui_bin = find_ui_binary()
        opts, _ = launch_mod.parse_launch_args(
            [
                "--type=float-os-window",
                f"--float-spec={_FLOAT_SPEC}",
                f"--var={USER_VAR_HC_HUB}=1",
                f"--cwd={HOME}",
            ]
        )
        win = launch_mod.launch(
            self.boss,
            opts,
            [ui_bin, "hub", "--view", target_view],
            target_tab=target_tab,
            force_target_tab=True,
            use_launch_wrapper=False,
        )
        if win is not None:
            self.boss.focus_os_window(os_wid)
        return win, True

    def hide_in_os_window(self, os_wid: int) -> bool:
        tm = self.boss.os_window_map.get(os_wid)
        hub_win = self.find_float_in_tm(tm)
        if hub_win is None:
            return False
        tab, grp = self._synced_float_tab(hub_win)
        if tab is None or not self._group_is_visible(grp):
            return False
        hid = bool(tab.set_float_hidden(hub_win, True))
        if hid and self._on_hidden is not None:
            self._on_hidden(hub_win)
        return hid

    def hide_all_floats(self, *, except_os_wid: int | None = None) -> bool:
        hid = False
        for tm in list(self.boss.all_tab_managers):
            os_wid = int(tm.os_window_id)
            if except_os_wid is not None and os_wid == except_os_wid:
                continue
            if self.hide_in_os_window(os_wid):
                hid = True
        return hid

    def focus_session_and_hide_hub(self, target_os_wid: int) -> None:
        self.close_all_peeks()
        self.hide_all_floats()
        self.boss.focus_os_window(target_os_wid, False)
