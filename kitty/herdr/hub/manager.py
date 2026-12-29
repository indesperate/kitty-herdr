from __future__ import annotations

import importlib
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from ..common import (
    HOME,
    HUB_VIEW_ACTIVITY,
    HUB_VIEW_SEARCH,
    HUB_VIEW_SESSIONS,
    RECOVERABLE_ERRORS,
    USER_VAR_HC_BAR,
    USER_VAR_HC_HUB,
    USER_VAR_HC_PEEK,
    USER_VAR_HC_REMOTE_FILE,
    USER_VAR_HC_TOAST,
    USER_VAR_HC_TRANSFER,
    find_hc_binary,
    find_ui_binary,
    kitty_fdt,
    log_kitty_error,
    make_pane_cmd,
    normalize_hub_view,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

_HUB_WIDTH_PCT = 80
_HUB_HEIGHT_PCT = 65
_PALETTE_WIDTH = 66
_PALETTE_HEIGHT = 26
_BAR_DOCK_SPEC = "edge=top size=2 focusable=no"
_TRANSFER_FLOAT_WIDTH = 46
_TRANSFER_FLOAT_MIN_WIDTH = 24
_TRANSFER_FLOAT_HEIGHT = 2
_REMOTE_FILE_FLOAT_WIDTH = 52
_REMOTE_FILE_FLOAT_MIN_WIDTH = 28
_REMOTE_FILE_FLOAT_HEIGHT = 3


def effective_bg_opacity(os_wid: int | None = None) -> float:
    """Return Kitty's effective background_opacity (0.0..=1.0) for `os_wid`."""
    with suppress(ImportError, RuntimeError):
        fdt = kitty_fdt()
        if os_wid is not None and int(os_wid) > 0:
            with suppress(AttributeError, RuntimeError, TypeError, ValueError):
                val = fdt.background_opacity_of(int(os_wid))
                if isinstance(val, int | float) and not isinstance(val, bool):
                    return max(0.0, min(1.0, float(val)))
        with suppress(AttributeError, RuntimeError, TypeError, ValueError):
            opts = fdt.get_options()
            val = getattr(opts, "background_opacity", None)
            if isinstance(val, int | float) and not isinstance(val, bool):
                return max(0.0, min(1.0, float(val)))
    return 1.0


def _glass_float_chrome(os_wid: int | None = None) -> str:
    opacity = f"{effective_bg_opacity(os_wid):.4g}"
    return (
        f"opacity={opacity} border-style=none border-radius=8pt "
        "shadow=none modal=no"
    )


def _float_spec(os_wid: int | None = None) -> str:
    return (
        f"size={_HUB_WIDTH_PCT}%x{_HUB_HEIGHT_PCT}% anchor=center "
        f"{_glass_float_chrome(os_wid)}"
    )


def _palette_float_spec(os_wid: int | None = None) -> str:
    return (
        f"size={_PALETTE_WIDTH}x{_PALETTE_HEIGHT} anchor=center "
        f"{_glass_float_chrome(os_wid)}"
    )


def _peek_float_spec(os_wid: int | None = None) -> str:
    opacity = f"{effective_bg_opacity(os_wid):.4g}"
    return (
        f"size={_HUB_WIDTH_PCT}%x{_HUB_HEIGHT_PCT}% anchor=center "
        f"opacity={opacity} border-style=solid border-width=1pt border-radius=8pt "
        "border-color=#585b70 border-active-color=#94e2d5 "
        "shadow=none modal=no"
    )


def _toast_float_spec(os_wid: int | None = None) -> str:
    opacity = f"{effective_bg_opacity(os_wid):.4g}"
    return (
        "size=46x3 anchor=bottom-right offset=-1,-1 focusable=no "
        f"opacity={opacity} border-style=solid border-width=1pt border-radius=10pt "
        "border-color=#45475a shadow=none modal=no"
    )


def _compute_pane_float_spec(
    target_window: Any,
    *,
    anchor_cell: tuple[int, int] | None,
    max_width: int,
    min_width: int,
    max_height: int,
    focusable: bool,
    border_color: str,
    border_active_color: str | None = None,
) -> str:
    screen = getattr(target_window, "screen", None)
    cols = max(1, int(getattr(screen, "columns", 80) or 80))
    rows = max(1, int(getattr(screen, "lines", 24) or 24))
    if anchor_cell is not None:
        raw_x, raw_y = anchor_cell
    else:
        cursor = getattr(screen, "cursor", None)
        raw_x = int(getattr(cursor, "x", 0) or 0)
        raw_y = int(getattr(cursor, "y", 0) or 0)
    cx = max(0, min(cols - 1, int(raw_x)))
    cy = max(0, min(rows - 1, int(raw_y)))

    height = min(max_height, rows)
    width = min(max_width, max(min_width, cols - 2), cols)

    if cy + 1 + height <= rows:
        y = cy + 1
    else:
        y = max(0, cy - height)
    x = max(0, min(cx, cols - width))
    focus_flag = "yes" if focusable else "no"
    os_wid = int(getattr(target_window, "os_window_id", 0) or 0) or None
    opacity = f"{effective_bg_opacity(os_wid):.4g}"
    active_part = (
        f" border-active-color={border_active_color}"
        if border_active_color
        else ""
    )
    return (
        f"size={width}x{height} anchor=top-left offset={x},{y} "
        f"focusable={focus_flag} opacity={opacity} "
        f"border-style=solid border-width=1pt border-radius=10pt "
        f"border-color={border_color}{active_part} shadow=none modal=no"
    )


def compute_transfer_float_spec(
    target_window: Any, *, anchor_cell: tuple[int, int] | None = None
) -> str:
    """Compute a per-pane transfer float-window spec placed under the cursor/click (auto-flipping above near bottom)."""
    return _compute_pane_float_spec(
        target_window,
        anchor_cell=anchor_cell,
        max_width=_TRANSFER_FLOAT_WIDTH,
        min_width=_TRANSFER_FLOAT_MIN_WIDTH,
        max_height=_TRANSFER_FLOAT_HEIGHT,
        focusable=False,
        border_color="#3e4b63",
    )


def compute_remote_file_float_spec(
    target_window: Any, *, anchor_cell: tuple[int, int] | None = None
) -> str:
    """Compute a focusable per-pane remote-file action/prompt float-window spec anchored at click/cursor."""
    return _compute_pane_float_spec(
        target_window,
        anchor_cell=anchor_cell,
        max_width=_REMOTE_FILE_FLOAT_WIDTH,
        min_width=_REMOTE_FILE_FLOAT_MIN_WIDTH,
        max_height=_REMOTE_FILE_FLOAT_HEIGHT,
        focusable=True,
        border_color="#45475a",
        border_active_color="#547b7d",
    )


def _zero_border() -> int:
    return 0


class HubWindowManager:
    """Manages native Kitty float-os-window Hub, Toast, transfer/remote-file floats, top dock bars, and Peek overlays."""

    def __init__(
        self,
        boss: Any,
        *,
        on_hidden: Callable[[Any], None] | None = None,
    ) -> None:
        self.boss = boss
        self._on_hidden = on_hidden
        self._os_window_views: dict[int, str] = {}
        self._launching_depth: int = 0
        self._launching_chrome: set[tuple[str, int]] = set()
        self._closing_peek_wids: set[int] = set()

    @property
    def is_launching_internal(self) -> bool:
        return self._launching_depth > 0

    def sync_window_bg_opacity(
        self, win: Any, *, target_opacity: float | None = None
    ) -> bool:
        if (
            win is None
            or getattr(win, "destroyed", False)
            or self.is_bar_window(win)
            or not self.is_float_window(win)
        ):
            return False
        os_wid = int(getattr(win, "os_window_id", 0) or 0) or None
        target_win = win
        if self.is_peek_window(win):
            tm = self.boss.os_window_map.get(os_wid) if os_wid is not None else None
            target_win = self.find_float_in_tm(tm) if tm is not None else None
            if target_win is None:
                return False
        opacity = (
            target_opacity
            if target_opacity is not None
            else round(effective_bg_opacity(os_wid), 4)
        )
        ro_grp = self._float_group_readonly(target_win)
        ro_floating = getattr(ro_grp, "floating", None) if ro_grp is not None else None
        if ro_floating is not None:
            cur_opacity = getattr(ro_floating, "opacity", None)
            if (
                isinstance(cur_opacity, int | float)
                and not isinstance(cur_opacity, bool)
                and round(float(cur_opacity), 4) == opacity
            ):
                return False
        tab, grp = self._synced_float_tab(target_win)
        if tab is None or grp is None or grp.floating is None:
            return False
        cur_opacity = getattr(grp.floating, "opacity", None)
        if (
            isinstance(cur_opacity, int | float)
            and not isinstance(cur_opacity, bool)
            and round(float(cur_opacity), 4) == opacity
        ):
            return False
        return bool(
            tab.set_float_spec(target_win, grp.floating._replace(opacity=opacity))
        )

    def sync_visible_floats_bg_opacity(self, tm: Any = None) -> None:
        tms = (
            [tm]
            if tm is not None
            else list(getattr(self.boss, "all_tab_managers", ()))
        )
        for cur_tm in tms:
            if cur_tm is None:
                continue
            visible_wins: list[Any] = []
            for grp in list(getattr(cur_tm, "os_window_floats", ())):
                if self._group_is_visible(grp):
                    visible_wins.extend(grp)
            active_tab = getattr(cur_tm, "active_tab", None)
            windows = getattr(active_tab, "windows", None)
            iter_floats = getattr(windows, "iter_all_floats", None)
            if callable(iter_floats):
                for grp in list(iter_floats()):
                    if self._group_is_visible(grp):
                        visible_wins.extend(grp)
            if not visible_wins:
                continue
            os_wid = int(getattr(cur_tm, "os_window_id", 0) or 0) or None
            opacity = round(effective_bg_opacity(os_wid), 4)
            for win in visible_wins:
                self.sync_window_bg_opacity(win, target_opacity=opacity)

    def _iter_tm_floats(self, tm: Any) -> Iterator[Any]:
        if tm is None:
            return
        for grp in list(tm.os_window_floats):
            yield from grp

    def _iter_tm_docks(self, tm: Any) -> Iterator[Any]:
        if tm is None:
            return
        for grp in list(tm.os_window_docks):
            yield from grp

    def is_hub_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_HUB))

    def is_bar_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_BAR))

    def is_peek_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_PEEK))

    def is_toast_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_TOAST))

    def is_transfer_window(self, window: Any) -> bool:
        return window is not None and bool(window.user_vars.get(USER_VAR_HC_TRANSFER))

    def is_remote_file_window(self, window: Any) -> bool:
        return window is not None and bool(
            window.user_vars.get(USER_VAR_HC_REMOTE_FILE)
        )

    def _positive_int_var(self, window: Any, key: str) -> int | None:
        if window is None:
            return None
        raw = window.user_vars.get(key)
        if not raw:
            return None
        try:
            val = int(raw)
        except (TypeError, ValueError):
            return None
        return val if val > 0 else None

    def transfer_req_id(self, window: Any) -> int | None:
        return self._positive_int_var(window, USER_VAR_HC_TRANSFER)

    def remote_file_req_id(self, window: Any) -> int | None:
        return self._positive_int_var(window, USER_VAR_HC_REMOTE_FILE)

    def is_float_window(self, window: Any) -> bool:
        return (
            self.is_hub_window(window)
            or self.is_bar_window(window)
            or self.is_peek_window(window)
            or self.is_toast_window(window)
            or self.is_transfer_window(window)
            or self.is_remote_file_window(window)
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

    def forget_os_window(self, os_wid: int) -> None:
        self._os_window_views.pop(os_wid, None)

    @staticmethod
    def _mark_internal_popup(win: Any) -> Any:
        if win is not None:
            with suppress(AttributeError):
                win.is_kitty_popup = True
        return win

    def _launch_internal(
        self,
        launch_args: list[str],
        cmd: list[str],
        *,
        target_tab: Any,
        label: str,
        overlay_target: Any = None,
    ) -> Any:
        self._launching_depth += 1
        try:
            launch_mod = importlib.import_module("kitty.launch")
            opts, _ = launch_mod.parse_launch_args(launch_args)
            kwargs: dict[str, Any] = {
                "target_tab": target_tab,
                "force_target_tab": True,
                "use_launch_wrapper": False,
            }
            if overlay_target is not None:
                kwargs["overlay_target"] = overlay_target
            win = launch_mod.launch(self.boss, opts, cmd, **kwargs)
            return self._mark_internal_popup(win)
        except (*RECOVERABLE_ERRORS, AttributeError, ImportError, SystemExit) as exc:
            log_kitty_error(f"herdr {label} launch failed: {exc}")
            return None
        finally:
            self._launching_depth -= 1

    def _ensure_chrome_window(
        self,
        tm: Any,
        *,
        finder: Callable[[Any], Any],
        launch_args: list[str],
        subcmd: str,
    ) -> Any:
        if tm is None:
            return None
        if (existing := finder(tm)) is not None:
            return existing
        os_wid = int(tm.os_window_id)
        key = (subcmd, os_wid)
        if key in self._launching_chrome:
            return None
        target_tab = tm.active_tab or (tm.tabs[0] if tm.tabs else None)
        if target_tab is None:
            return None
        self._launching_chrome.add(key)
        try:
            return self._launch_internal(
                launch_args,
                [find_ui_binary(), subcmd],
                target_tab=target_tab,
                label=subcmd,
            )
        finally:
            self._launching_chrome.discard(key)

    @staticmethod
    def disable_bar_border(win: Any, tm: Any) -> None:
        """DockSpec has no border setting. Override only the Bar window so
        Kitty still draws borders between regular split panes."""
        if win is None or win.effective_border is _zero_border:
            return
        win.effective_border = _zero_border
        if (tab := tm.active_tab) is not None:
            tab.relayout()

    def ensure_bar_in_tm(self, tm: Any) -> Any:
        win = self._ensure_chrome_window(
            tm,
            finder=self.find_bar_in_tm,
            launch_args=[
                "--type=os-window-dock",
                f"--dock-spec={_BAR_DOCK_SPEC}",
                "--keep-focus",
                "--color=background=#11111b",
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
        os_wid = int(tm.os_window_id) if tm is not None else None
        return self._ensure_chrome_window(
            tm,
            finder=self.find_toast_in_tm,
            launch_args=[
                "--type=float-os-window",
                f"--float-spec={_toast_float_spec(os_wid)}",
                "--keep-focus",
                "--color=background=#181825",
                "--spacing=padding-top=7",
                "--spacing=padding-bottom=4",
                "--spacing=padding-h=10",
                "--spacing=margin=0",
                f"--var={USER_VAR_HC_TOAST}=1",
                f"--cwd={HOME}",
            ],
            subcmd="toast",
        )

    def set_float_border_color(
        self,
        float_win: Any,
        color: int,
        *,
        active_color: int | None = None,
    ) -> bool:
        if float_win is None:
            return False
        tab, grp = self._synced_float_tab(float_win)
        if tab is None or grp is None or grp.floating is None:
            return False
        updates: dict[str, Any] = {}
        if grp.floating.border_color != color:
            updates["border_color"] = color
        if (
            active_color is not None
            and getattr(grp.floating, "border_active_color", None) != active_color
        ):
            updates["border_active_color"] = active_color
        if not updates:
            return False
        return bool(tab.set_float_spec(float_win, grp.floating._replace(**updates)))

    def set_toast_border_color(self, toast_win: Any, color: int) -> bool:
        return self.set_float_border_color(toast_win, color)

    def _hide_float_window(self, win: Any) -> bool:
        if win is None:
            return False
        tab, grp = self._synced_float_tab(win)
        if tab is None or not self._group_is_visible(grp):
            return False
        return bool(tab.set_float_hidden(win, True))

    def show_toast_in_tm(self, tm: Any) -> Any:
        if tm is None:
            return None
        os_wid = int(tm.os_window_id)
        self.hide_all_toasts(except_os_wid=os_wid)
        toast_win = self.find_toast_in_tm(tm)
        if toast_win is None:
            return self.ensure_toast_in_tm(tm)
        tab, grp = self._synced_float_tab(toast_win)
        if (
            tab is not None
            and grp is not None
            and grp.floating is not None
            and bool(grp.floating.hidden)
        ):
            tab.set_float_hidden(toast_win, False)
        self.sync_window_bg_opacity(toast_win)
        return toast_win

    def hide_toast_in_os_window(self, os_wid: int) -> bool:
        tm = self.boss.os_window_map.get(os_wid)
        return self._hide_float_window(self.find_toast_in_tm(tm))

    def hide_all_toasts(self, *, except_os_wid: int | None = None) -> bool:
        hid = False
        for tm in list(self.boss.all_tab_managers):
            os_wid = int(tm.os_window_id)
            if except_os_wid is not None and os_wid == except_os_wid:
                continue
            if self.hide_toast_in_os_window(os_wid):
                hid = True
        return hid

    def _open_pane_float(
        self,
        target_window: Any,
        *,
        spec: str,
        user_var: str,
        req_id: int,
        subcmd: str,
        keep_focus: bool,
    ) -> Any:
        if target_window is None or getattr(target_window, "destroyed", False):
            return None
        tab = target_window.tabref()
        if tab is None:
            return None
        launch_args = [
            "--type=float-window",
            f"--next-to=id:{int(target_window.id)}",
            f"--float-spec={spec}",
            "--color=background=#181825",
            "--spacing=padding-v=7",
            "--spacing=padding-h=10",
            "--spacing=margin=0",
            f"--var={user_var}={int(req_id)}",
            f"--cwd={HOME}",
        ]
        if keep_focus:
            launch_args.insert(3, "--keep-focus")
        return self._launch_internal(
            launch_args,
            [find_ui_binary(), subcmd],
            target_tab=tab,
            label=f"{subcmd} float",
        )

    def open_transfer_float_for_window(
        self,
        target_window: Any,
        req_id: int,
        *,
        anchor_cell: tuple[int, int] | None = None,
    ) -> Any:
        """Open a non-focusable float-window attached to `target_window` positioned under its cursor/click."""
        return self._open_pane_float(
            target_window,
            spec=compute_transfer_float_spec(target_window, anchor_cell=anchor_cell),
            user_var=USER_VAR_HC_TRANSFER,
            req_id=req_id,
            subcmd="transfer",
            keep_focus=True,
        )

    def open_remote_file_float_for_window(
        self,
        target_window: Any,
        req_id: int,
        *,
        anchor_cell: tuple[int, int] | None = None,
    ) -> Any:
        """Open a focusable per-pane remote-file action/save-path float anchored at click/cursor."""
        return self._open_pane_float(
            target_window,
            spec=compute_remote_file_float_spec(target_window, anchor_cell=anchor_cell),
            user_var=USER_VAR_HC_REMOTE_FILE,
            req_id=req_id,
            subcmd="remote-file",
            keep_focus=False,
        )

    def close_pane_float(self, float_win: Any) -> None:
        if float_win is None or getattr(float_win, "destroyed", False):
            return
        with suppress(*RECOVERABLE_ERRORS, AttributeError):
            self.boss.mark_window_for_close(float_win)

    @staticmethod
    def _float_spec_for_view(view: str, os_wid: int | None = None) -> str:
        norm = normalize_hub_view(view)
        if norm in (HUB_VIEW_SEARCH, HUB_VIEW_ACTIVITY):
            return _palette_float_spec(os_wid)
        return _float_spec(os_wid)

    def _set_hub_float_spec(
        self,
        hub_win: Any,
        spec_str: str,
        *,
        hidden: bool | None = None,
        synced: tuple[Any, Any] | None = None,
    ) -> None:
        tab, grp = synced if synced is not None else self._synced_float_tab(hub_win)
        if tab is None or grp is None or grp.floating is None:
            return
        types_mod = importlib.import_module("kitty.types")
        target_hidden = bool(grp.floating.hidden) if hidden is None else hidden
        spec = types_mod.parse_float_spec(spec_str)._replace(hidden=target_hidden)
        tab.set_float_spec(hub_win, spec)
        if not target_hidden and grp.floating is not None and bool(grp.floating.hidden):
            tab.set_float_hidden(hub_win, False)

    def _has_active_peek_in_tm(self, tm: Any) -> bool:
        return any(
            self.is_peek_window(w)
            and int(w.id) not in self._closing_peek_wids
            and int(w.id) in self.boss.window_id_map
            for w in self._iter_tm_floats(tm)
        )

    def restore_hub_float_spec(self, os_wid: int) -> None:
        tm = self.boss.os_window_map.get(os_wid)
        if self._has_active_peek_in_tm(tm):
            return
        if (hub_win := self.find_float_in_tm(tm)) is not None:
            spec = self._float_spec_for_view(
                self.view_for_os_window(os_wid), os_wid
            )
            self._set_hub_float_spec(hub_win, spec)

    def on_peek_closed(self, peek_win: Any) -> None:
        self._closing_peek_wids.discard(int(peek_win.id))
        self.restore_hub_float_spec(int(peek_win.os_window_id))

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
        self._set_hub_float_spec(hub_win, _peek_float_spec(os_wid))
        win = self._launch_internal(
            [
                "--type=overlay",
                f"--var={USER_VAR_HC_PEEK}=1",
                f"--cwd={HOME}",
            ],
            make_pane_cmd(find_hc_binary(), hc_id),
            target_tab=tab,
            label="peek",
            overlay_target=hub_win,
        )
        if win is not None:
            self.boss.focus_os_window(os_wid)
            return win
        self.restore_hub_float_spec(os_wid)
        return None

    def close_peek_in_os_window(self, os_wid: int) -> bool:
        tm = self.boss.os_window_map.get(os_wid)
        closed = False
        for win in list(self._iter_tm_floats(tm)):
            if self.is_peek_window(win):
                self._closing_peek_wids.add(int(win.id))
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
        return self._os_window_views.get(os_wid, HUB_VIEW_SESSIONS)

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
        active = tm.active_window
        return (
            hub_win is not None
            and self.is_float_visible(hub_win)
            and (active is hub_win or self.is_peek_window(active))
        )

    def show_in_tm(
        self, tm: Any, *, view: str = HUB_VIEW_SESSIONS
    ) -> tuple[Any, bool]:
        os_wid = int(tm.os_window_id)
        target_view = normalize_hub_view(view)
        target_spec = self._float_spec_for_view(target_view, os_wid)
        prev_view = self._os_window_views.get(os_wid)
        self._os_window_views[os_wid] = target_view
        self.close_peek_in_os_window(os_wid)
        self.hide_all_floats(except_os_wid=os_wid)
        hub_win = self.find_float_in_tm(tm)
        if hub_win is not None:
            tab, grp = self._synced_float_tab(hub_win)
            was_visible = self._group_is_visible(grp)
            self._set_hub_float_spec(
                hub_win, target_spec, hidden=False, synced=(tab, grp)
            )
            self.boss.set_active_window(hub_win.id, switch_os_window_if_needed=False)
            self.boss.focus_os_window(os_wid)
            return hub_win, (not was_visible or prev_view != target_view)

        target_tab = tm.active_tab or (tm.tabs[0] if tm.tabs else None)
        if target_tab is None:
            return None, False
        win = self._launch_internal(
            [
                "--type=float-os-window",
                f"--float-spec={target_spec}",
                f"--var={USER_VAR_HC_HUB}=1",
                f"--cwd={HOME}",
            ],
            [find_ui_binary(), "hub", "--view", target_view],
            target_tab=target_tab,
            label="hub",
        )
        if win is not None:
            self.boss.focus_os_window(os_wid)
        return win, True

    def hide_in_os_window(self, os_wid: int) -> bool:
        closed_peek = self.close_peek_in_os_window(os_wid)
        tm = self.boss.os_window_map.get(os_wid)
        hub_win = self.find_float_in_tm(tm)
        hid = self._hide_float_window(hub_win)
        if hid and self._on_hidden is not None:
            self._on_hidden(hub_win)
        return hid or closed_peek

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
        self.hide_all_floats()
        self.boss.focus_os_window(target_os_wid, False)
