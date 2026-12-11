from __future__ import annotations

import secrets
from contextlib import suppress
from typing import TYPE_CHECKING, Any

from .common import (
    LABEL_KITTY_SESSION,
    RECOVERABLE_ERRORS,
    USER_VAR_HC_ID,
    USER_VAR_HC_SESSION,
    SessionKey,
    addr_machine,
    iter_tm_windows,
    make_attach_exec_prefix,
    parse_session_spec,
    random_session_name,
    validate_machine_name,
    validate_session_name,
)
from .layout import (
    build_or_create_session,
    materialize_session_plan,
)
from .rpc import find_hc_binary

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

    from .hub import HubHostController, HubWindowManager
    from .recovery import RecoveryManager
    from .rpc import HerdrClient
    from .store import WorkspaceStore
    from .windows import WindowRegistry


class SessionManager:
    """Coordinates session, pane, task, machine, and startup-restore operations."""

    def __init__(
        self,
        windows: WindowRegistry,
        client: HerdrClient,
        store: WorkspaceStore,
        hub: HubWindowManager,
        hub_host: HubHostController,
        recovery: RecoveryManager,
        *,
        on_bar_dirty: Callable[[Any], None] | None = None,
        on_detached_cache_invalidate: Callable[[str | None], None] | None = None,
    ) -> None:
        self._windows = windows
        self._client = client
        self._store = store
        self._hub = hub
        self._hub_host = hub_host
        self._recovery = recovery
        self._on_bar_dirty = on_bar_dirty
        self._on_detached_cache_invalidate = on_detached_cache_invalidate
        self._startup_session_claimed = False
        self._pending_startup_restore: (
            tuple[str, int, SessionKey, str, dict[str, Any]] | None
        ) = None

    def _notify_bar(self, tm: Any) -> None:
        if self._on_bar_dirty is not None:
            self._on_bar_dirty(tm)

    def _invalidate_detached(self, machine: str | None) -> None:
        if self._on_detached_cache_invalidate is not None:
            self._on_detached_cache_invalidate(machine)

    # --- Startup restore ---

    def claim_startup_attach(self, window_id: int) -> list[str] | None:
        if self._startup_session_claimed or self._windows.boss.os_window_map:
            return None
        self._startup_session_claimed = True
        try:
            claim = self._client.claim_startup()
        except RECOVERABLE_ERRORS:
            return None
        if not claim:
            return None

        raw_machine = claim.get("machine")
        key = SessionKey(
            str(raw_machine) if raw_machine else None, str(claim.get("name") or "")
        )
        kind = str(claim.get("kind") or "")
        if kind == "single":
            pane = claim.get("pane")
            if not isinstance(pane, dict) or not pane.get("hc_id"):
                return None
            addr = str(pane["hc_id"])
            self._windows.register_pending_tag(
                window_id,
                key,
                addr,
                is_os_window=True,
                default_title=str(pane.get("default_title") or key.display),
                initial_title=str(pane.get("initial_title") or key.display),
            )
            return make_attach_exec_prefix(find_hc_binary(), addr)
        if kind == "multi_direct":
            pane = claim.get("first_pane")
            rest_plan = claim.get("rest_plan")
            if (
                not isinstance(pane, dict)
                or not pane.get("hc_id")
                or not isinstance(rest_plan, dict)
            ):
                return None
            addr = str(pane["hc_id"])
            self._windows.register_pending_tag(
                window_id,
                key,
                addr,
                is_os_window=True,
                default_title=str(pane.get("default_title") or key.display),
                initial_title=str(pane.get("initial_title") or key.display),
            )
            self._pending_startup_restore = (
                "direct",
                window_id,
                key,
                str(claim.get("first_tab_title") or ""),
                rest_plan,
            )
            return make_attach_exec_prefix(find_hc_binary(), addr)
        if kind == "multi":
            plan = claim.get("plan")
            if not isinstance(plan, dict):
                return None
            self._pending_startup_restore = ("placeholder", window_id, key, "", plan)
            return ["/bin/sh", "-c", 'sleep 5; exec "$@"', "herdr-boot"]
        return None

    def restore_pending_startup(self) -> None:
        if self._pending_startup_restore is None:
            return
        mode, first_wid, key, first_tab_title, plan = self._pending_startup_restore
        self._pending_startup_restore = None
        try:
            self._restore_startup_session(mode, first_wid, key, first_tab_title, plan)
        except RECOVERABLE_ERRORS as exc:
            self._windows.boss.show_error(
                f"herdr-core (restore {key.display})", str(exc)
            )

    def _restore_startup_session(
        self,
        mode: str,
        first_wid: int,
        key: SessionKey,
        first_tab_title: str,
        plan: dict[str, Any],
    ) -> None:
        boss = self._windows.boss
        first_win = boss.window_id_map.get(first_wid)
        tm = self._windows.window_tm(first_win) if first_win is not None else None
        if first_win is None or tm is None:
            self.open_session(key, hide_hub=False)
            return
        pane_titles: dict[str, tuple[str, str]] = {}
        session = materialize_session_plan(plan, pane_titles=pane_titles)
        if mode == "direct":
            first_tab = first_win.tabref() if hasattr(first_win, "tabref") else None
            if first_tab is not None and first_tab_title:
                with suppress(AttributeError, RuntimeError):
                    first_tab.set_title(first_tab_title)
            tm.add_tabs_from_session(session)
            self._windows.apply_session_titles(tm, key, pane_titles)
            if first_tab is not None and first_tab in tm.tabs:
                tm.set_active_tab(first_tab)
            self._windows.note_last_session_os_window(int(tm.os_window_id))
            self._notify_bar(tm)
            return
        tm.add_tabs_from_session(session)
        self._windows.apply_session_titles(tm, key, pane_titles)
        self._windows.note_last_session_os_window(int(tm.os_window_id))
        boss.mark_window_for_close(first_win)

    # --- Session & pane operations ---

    def pick_new_session_key(self, machine: str | None) -> SessionKey:
        open_sessions = sorted(k.display for k in self._windows.open_session_keys())
        with suppress(*RECOVERABLE_ERRORS):
            res = self._client.pick_new_session_key(
                machine, open_sessions=open_sessions
            )
            if name := str(res.get("name") or "").strip():
                return SessionKey(machine, name)
        used = {
            k.name for k in self._windows.open_session_keys() if k.machine == machine
        }
        for _ in range(32):
            cand = random_session_name()
            if cand not in used:
                return SessionKey(machine, cand)
        return SessionKey(machine, f"{random_session_name()}-{secrets.token_hex(2)}")

    def create_session_async(
        self,
        key: SessionKey,
        *,
        on_done: Callable[[str], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        open_keys = self._windows.open_session_keys()
        if key in open_keys:
            raise ValueError(f"Session {key.display!r} already exists.")
        self._client.create_session_async(
            key.machine,
            key.name,
            open_sessions=sorted(k.display for k in open_keys),
            on_reply=lambda res: on_done(str((res or {}).get("address") or "")),
            on_error=on_error,
        )

    def _finish_open_session(
        self, key: SessionKey, plan: dict[str, Any], *, hide_hub: bool
    ) -> int:
        existing_tm = self._windows.find_open_session_tm(key)
        if existing_tm is not None:
            os_wid = int(existing_tm.os_window_id)
            self._windows.note_last_session_os_window(os_wid)
            if hide_hub:
                self._hub.focus_session_and_hide_hub(os_wid)
            return os_wid

        pane_titles: dict[str, tuple[str, str]] = {}
        session = materialize_session_plan(plan, pane_titles=pane_titles)
        boss = self._windows.boss
        os_window_id = int(boss.add_os_window(session))
        if (tm := boss.os_window_map.get(os_window_id)) is not None:
            self._windows.apply_session_titles(tm, key, pane_titles)
            self._hub.ensure_bar_in_tm(tm)
            self._notify_bar(tm)
        self._windows.note_last_session_os_window(os_window_id)
        if hide_hub:
            self._hub.focus_session_and_hide_hub(os_window_id)
        return os_window_id

    def open_session(self, key: SessionKey, *, hide_hub: bool = True) -> int:
        existing_tm = self._windows.find_open_session_tm(key)
        if existing_tm is not None:
            os_wid = int(existing_tm.os_window_id)
            self._windows.note_last_session_os_window(os_wid)
            if hide_hub:
                self._hub.focus_session_and_hide_hub(os_wid)
            return os_wid

        pane_titles: dict[str, tuple[str, str]] = {}
        session = build_or_create_session(
            self._client,
            key,
            pane_titles=pane_titles,
        )
        boss = self._windows.boss
        os_window_id = int(boss.add_os_window(session))
        if (tm := boss.os_window_map.get(os_window_id)) is not None:
            self._windows.apply_session_titles(tm, key, pane_titles)
            self._hub.ensure_bar_in_tm(tm)
            self._notify_bar(tm)
        self._windows.note_last_session_os_window(os_window_id)
        if hide_hub:
            self._hub.focus_session_and_hide_hub(os_window_id)
        return os_window_id

    def open_session_async(
        self,
        key: SessionKey,
        *,
        hide_hub: bool = True,
        on_done: Callable[[int], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        existing_tm = self._windows.find_open_session_tm(key)
        if existing_tm is not None:
            os_wid = int(existing_tm.os_window_id)
            self._windows.note_last_session_os_window(os_wid)
            if hide_hub:
                self._hub.focus_session_and_hide_hub(os_wid)
            on_done(os_wid)
            return

        def _on_plan(raw: Any) -> None:
            plan = raw if isinstance(raw, dict) else {}
            try:
                os_wid = self._finish_open_session(key, plan, hide_hub=hide_hub)
            except Exception as exc:  # noqa: BLE001 — propagate to async caller
                on_error(exc)
                return
            on_done(os_wid)

        self._client.plan_open_session_async(
            key.machine,
            key.name,
            on_reply=_on_plan,
            on_error=on_error,
        )

    def focus_window(self, window_id: int) -> None:
        self._hub.hide_all_floats()
        boss = self._windows.boss
        os_wid = boss.set_active_window(window_id, switch_os_window_if_needed=False)
        if os_wid is not None:
            self._windows.note_last_session_os_window(int(os_wid))
            boss.focus_os_window(int(os_wid))

    def _pick_session_for_machine(self, machine: str | None) -> SessionKey:
        for _, key in self._windows.iter_session_tms():
            if key.machine == machine:
                return key
        return self.pick_new_session_key(machine)

    def _ensure_open_session_tm(self, key: SessionKey) -> Any:
        tm = self._windows.find_open_session_tm(key)
        if tm is None:
            self.open_session(key, hide_hub=False)
            tm = self._windows.find_open_session_tm(key)
        return tm

    def _finish_attach_in_tm(
        self,
        tm: Any,
        key: SessionKey,
        hc_id: str,
        *,
        is_task: bool,
        cwd: str | None,
        title: str | None,
        term: dict[str, Any] | None = None,
    ) -> None:
        for w in iter_tm_windows(tm):
            if self._windows.hc_id(w) == hc_id:
                self.focus_window(int(w.id))
                return
        new_win = self._recovery.reattach_pane_in_tm(
            tm, key, hc_id, is_task=is_task, cwd=cwd, title=title, term=term
        )
        if new_win is not None:
            self.focus_window(int(new_win.id))
        else:
            os_wid = int(tm.os_window_id)
            self._windows.note_last_session_os_window(os_wid)
            self._hub.focus_session_and_hide_hub(os_wid)

    def attach_hc_async(
        self,
        hc_id: str,
        *,
        session: str = "",
        is_task: bool = False,
        cwd: str | None = None,
        title: str | None = None,
        on_done: Callable[[], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        if session:
            key = parse_session_spec(session)
        else:
            key = self._pick_session_for_machine(addr_machine(hc_id))
            with suppress(*RECOVERABLE_ERRORS):
                self._client.terminal_label_async(
                    hc_id,
                    {LABEL_KITTY_SESSION: key.name},
                    on_error=lambda _exc: None,
                )

        def _after_open(os_wid: int) -> None:
            tm = self._windows.boss.os_window_map.get(
                os_wid
            ) or self._windows.find_open_session_tm(key)
            if tm is None:
                on_done()
                return
            for w in iter_tm_windows(tm):
                if self._windows.hc_id(w) == hc_id:
                    self.focus_window(int(w.id))
                    on_done()
                    return
            if title:
                try:
                    self._finish_attach_in_tm(
                        tm, key, hc_id, is_task=is_task, cwd=cwd, title=title
                    )
                except Exception as exc:  # noqa: BLE001
                    on_error(exc)
                    return
                on_done()
                return

            tm_os_wid = int(tm.os_window_id)

            def _on_info(raw: Any) -> None:
                cur_tm = self._windows.boss.os_window_map.get(tm_os_wid)
                if cur_tm is None or self._windows.is_detaching(cur_tm):
                    on_done()
                    return
                term = (
                    raw["terminal"]
                    if isinstance(raw, dict) and isinstance(raw.get("terminal"), dict)
                    else None
                )
                try:
                    self._finish_attach_in_tm(
                        cur_tm,
                        key,
                        hc_id,
                        is_task=is_task,
                        cwd=cwd,
                        title=title,
                        term=term,
                    )
                except Exception as exc:  # noqa: BLE001
                    on_error(exc)
                    return
                on_done()

            self._client.terminal_info_async(
                hc_id,
                session=key.display,
                on_reply=_on_info,
                on_error=lambda _exc: _on_info(None),
            )

        self.open_session_async(
            key, hide_hub=False, on_done=_after_open, on_error=on_error
        )

    def _finish_spawn_window(
        self,
        key: SessionKey,
        tm: Any,
        created: dict[str, Any],
        *,
        is_task: bool,
        eff_cwd: str | None,
        location: str,
        src_win: Any,
        line: str | None,
        hub_window_id: int | None,
    ) -> Any:
        created_addr = str(created["address"])
        hub_win, hub_tm = self._hub_host.resolve_visible_hub(hub_window_id)
        prev_tab = hub_tm.active_tab if (hub_tm is not None and hub_tm is tm) else None
        boss = self._windows.boss
        with self._hub_host.keep_open():
            try:
                new_win = self._windows.launch_hc_window(
                    key,
                    created_addr,
                    is_task=is_task,
                    cwd=eff_cwd,
                    location=location,
                    src_win=src_win,
                    title=line[:40] if line else None,
                    term=created,
                    keep_focus=True,
                )
            except Exception:
                with suppress(*RECOVERABLE_ERRORS):
                    self._client.terminal_kill_async(
                        created_addr, on_error=lambda _exc: None
                    )
                raise
            if new_win is not None:
                if tm is not hub_tm:
                    boss.set_active_window(new_win.id, switch_os_window_if_needed=False)
                self._recovery.schedule_autosave(tm, key_hint=key, reset=True)
            if hub_win is not None and hub_tm is not None:
                if (
                    prev_tab is not None
                    and prev_tab in hub_tm.tabs
                    and hub_tm.active_tab is not prev_tab
                ):
                    hub_tm.set_active_tab(prev_tab)
                    hub_tm.sync_os_window_docks()
                boss.set_active_window(hub_win.id, switch_os_window_if_needed=False)
                self._hub_host.pin(int(hub_tm.os_window_id), int(hub_win.id))
        return new_win

    def spawn_in_session_async(
        self,
        key: SessionKey,
        *,
        line: str | None = None,
        location: str = "tab",
        window_id: int | None = None,
        cwd: str | None = None,
        hub_window_id: int | None = None,
        on_done: Callable[[Any], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        if location not in ("tab", "split", "vsplit", "hsplit"):
            raise ValueError(f"Unsupported pane location: {location!r}")
        tm = self._windows.find_open_session_tm(key)
        if tm is None:
            if location == "tab":
                self._client.spawn_detached_tab_async(
                    key.machine,
                    key.name,
                    line=line,
                    cwd=cwd,
                    on_reply=lambda res: on_done(str((res or {}).get("address") or "")),
                    on_error=on_error,
                )
                return
            tm = self._ensure_open_session_tm(key)
            if tm is None:
                on_done(None)
                return

        tm_os_wid = int(tm.os_window_id)
        src_win = self._windows.anchor_window_in_tm(tm, window_id)
        src_wid = int(src_win.id) if src_win is not None else None
        eff_cwd = (
            self._windows.resolve_cwd(
                src_win, target_machine=key.machine, fallback_cwd=cwd
            )
            or cwd
        )
        is_task = line is not None

        def _on_created(raw: Any) -> None:
            created = raw if isinstance(raw, dict) else {}
            cur_tm = self._windows.boss.os_window_map.get(tm_os_wid)
            if cur_tm is None or self._windows.is_detaching(cur_tm):
                addr = str(created.get("address") or "")
                if addr:
                    with suppress(*RECOVERABLE_ERRORS):
                        self._client.terminal_kill_async(
                            addr, on_error=lambda _exc: None
                        )
                on_done(None)
                return
            cur_src = self._windows.anchor_window_in_tm(cur_tm, src_wid)
            try:
                new_win = self._finish_spawn_window(
                    key,
                    cur_tm,
                    created,
                    is_task=is_task,
                    eff_cwd=eff_cwd,
                    location=location,
                    src_win=cur_src,
                    line=line,
                    hub_window_id=hub_window_id,
                )
            except Exception as exc:  # noqa: BLE001 — propagate to async caller
                on_error(exc)
                return
            on_done(new_win)

        self._client.terminal_run_async(
            on=key.machine,
            line=line,
            cwd=eff_cwd,
            labels={LABEL_KITTY_SESSION: key.name},
            size=self._windows.screen_size(src_win),
            keep=not is_task,
            rm=not is_task,
            on_reply=_on_created,
            on_error=on_error,
        )

    def run_task_in_session_async(
        self,
        line: str,
        *,
        key: SessionKey | None = None,
        machine: str | None = None,
        cwd: str | None = None,
        hub_window_id: int | None = None,
        on_done: Callable[[Any], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        cmd_line = line.strip()
        if not cmd_line:
            raise ValueError("Command cannot be empty.")
        self.spawn_in_session_async(
            key or self._pick_session_for_machine(machine),
            line=cmd_line,
            cwd=cwd,
            hub_window_id=hub_window_id,
            on_done=on_done,
            on_error=on_error,
        )

    def _close_windows_for_terminals(
        self, unique_ids: list[str], *, hub_window_id: int | None
    ) -> tuple[Any, str] | None:
        boss = self._windows.boss
        target_set = set(unique_ids)
        to_close: list[tuple[int, Any]] = []
        closed_wids: set[int] = set()
        closed_by_tm: dict[int, set[int]] = {}
        affected_tms: dict[int, tuple[Any, SessionKey]] = {}
        for tm in boss.all_tab_managers:
            if self._windows.is_detaching(tm):
                continue
            tm_key = self._windows.tm_session_key(tm)
            os_wid = int(tm.os_window_id)
            for w in list(iter_tm_windows(tm)):
                if self._hub.is_float_window(w):
                    continue
                if self._windows.hc_id(w) in target_set:
                    wid = int(w.id)
                    to_close.append((os_wid, w))
                    closed_wids.add(wid)
                    closed_by_tm.setdefault(os_wid, set()).add(wid)
                    if tm_key is not None:
                        affected_tms[os_wid] = (tm, tm_key)

        remaining_by_tm = {
            os_wid: self._windows.has_surviving_hc_window(
                iter_tm_windows(tm), closed_wids
            )
            for os_wid, (tm, _) in affected_tms.items()
        }

        hub_win, hub_tm = self._hub_host.resolve_visible_hub(hub_window_id)
        replacement: tuple[Any, str] | None = None
        if (
            hub_tm is not None
            and (hub_os_wid := int(hub_tm.os_window_id)) in affected_tms
        ):
            if not remaining_by_tm[hub_os_wid]:
                replacement = self._hub_host.prepare_host_replacement(
                    hub_tm,
                    affected_tms[hub_os_wid][1],
                    hub_window_id=hub_window_id,
                    block_msg="Cannot close the last pane of the only remaining session",
                    open_session=lambda k: self.open_session(k, hide_hub=False),
                )
            elif hub_win is not None:
                self._hub_host.switch_away_from_dying_tab(hub_tm, hub_win, closed_wids)
                self._hub_host.pin(
                    hub_os_wid, int(hub_win.id), closed_by_tm.get(hub_os_wid)
                )

        migrated = (
            self._hub_host.migrate_to_tm(replacement[0], view=replacement[1])
            if replacement is not None
            else None
        )

        closing_os_wids: set[int] = set()
        for os_wid, (tm, key) in affected_tms.items():
            if not remaining_by_tm[os_wid]:
                closing_os_wids.add(os_wid)
                self._windows.mark_detaching(tm)
                self._recovery.cancel_autosave_timer(tm)
                self._recovery.clear_session_recovery(key)
                self._windows.forget_os_window(os_wid)
                with suppress(*RECOVERABLE_ERRORS):
                    self._recovery.drop_snapshot_notify(key)
                boss.mark_os_window_for_close(tm.os_window_id)
        for os_wid, w in to_close:
            if os_wid not in closing_os_wids:
                boss.mark_window_for_close(w)
        for os_wid, (tm, key) in affected_tms.items():
            if remaining_by_tm[os_wid]:
                self._recovery.schedule_autosave(tm, key_hint=key, reset=True)
        return migrated

    def remove_terminals_async(
        self,
        hc_ids: Sequence[str],
        *,
        hub_window_id: int | None = None,
        on_done: Callable[[tuple[Any, str] | None], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        unique_ids = list(dict.fromkeys(h for h in hc_ids if h))
        if not unique_ids:
            on_done(None)
            return
        migrated = self._close_windows_for_terminals(
            unique_ids, hub_window_id=hub_window_id
        )
        self._client.terminal_kill_many_async(
            unique_ids,
            on_reply=lambda _r: on_done(migrated),
            on_error=on_error,
        )

    def _apply_renamed_session_windows(
        self, open_tm: Any, old_key: SessionKey, new_key: SessionKey
    ) -> None:
        self._recovery.clear_session_recovery(old_key)
        self._recovery.invalidate_saved_layout(old_key)
        if open_tm is None or self._windows.is_detaching(open_tm):
            return
        for w in iter_tm_windows(open_tm):
            if self._windows.session_key(w) == old_key:
                w.set_user_var(USER_VAR_HC_SESSION, new_key.display)
        self._notify_bar(open_tm)
        self._recovery.save_snapshot_notify(open_tm, new_key)

    def rename_session_async(
        self,
        old_key: SessionKey,
        new_name: str,
        *,
        on_done: Callable[[SessionKey], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        new_key = SessionKey(old_key.machine, validate_session_name(new_name))
        if new_key == old_key:
            on_done(old_key)
            return
        open_tm = self._windows.find_open_session_tm(old_key)
        open_os_wid = int(open_tm.os_window_id) if open_tm is not None else None
        if open_tm is not None:
            self._recovery.cancel_autosave_timer(open_tm)
        open_keys = self._windows.open_session_keys()

        def _on_renamed(actual_key: SessionKey) -> None:
            cur_tm = (
                self._windows.boss.os_window_map.get(open_os_wid)
                if open_os_wid is not None
                else None
            )
            self._apply_renamed_session_windows(cur_tm, old_key, actual_key)
            on_done(actual_key)

        self._store.rename_async(
            old_key,
            new_key.name,
            open_sessions=open_keys,
            on_reply=_on_renamed,
            on_error=on_error,
        )

    def delete_session_async(
        self,
        key: SessionKey,
        *,
        hub_window_id: int | None = None,
        on_done: Callable[[tuple[Any, str] | None], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        open_tm = self._windows.find_open_session_tm(key)
        open_os_wid = int(open_tm.os_window_id) if open_tm is not None else None
        replacement = (
            self._hub_host.prepare_host_replacement(
                open_tm,
                key,
                hub_window_id=hub_window_id,
                block_msg="Cannot delete the only remaining session",
                open_session=lambda k: self.open_session(k, hide_hub=False),
            )
            if open_tm is not None
            else None
        )
        if open_tm is not None:
            self._windows.mark_detaching(open_tm)
            self._recovery.cancel_autosave_timer(open_tm)
        self._recovery.clear_session_recovery(key)
        self._recovery.invalidate_saved_layout(key)

        def _on_deleted(_res: Any) -> None:
            migrated = (
                self._hub_host.migrate_to_tm(replacement[0], view=replacement[1])
                if replacement is not None
                else None
            )
            if open_os_wid is not None:
                cur_tm = self._windows.boss.os_window_map.get(open_os_wid)
                self._windows.forget_os_window(open_os_wid)
                if cur_tm is not None:
                    self._windows.boss.mark_os_window_for_close(cur_tm.os_window_id)
            on_done(migrated)

        def _on_err(exc: Exception) -> None:
            if open_os_wid is not None:
                cur_tm = self._windows.boss.os_window_map.get(open_os_wid)
                if cur_tm is not None:
                    self._windows.unmark_detaching(cur_tm)
            on_error(exc)

        self._store.delete_async(key, on_reply=_on_deleted, on_error=_on_err)

    def _apply_renamed_machine_windows(self, old: str, actual: str) -> None:
        self._recovery.clear_machine_state(old)
        self._windows.flush_pending_tags()
        old_sess_prefix = f"{old}:"
        old_hc_prefix = f"{old}/"
        for tm in list(self._windows.boss.all_tab_managers):
            changed = False
            for w in iter_tm_windows(tm):
                sess = str(w.user_vars.get(USER_VAR_HC_SESSION) or "")
                if sess.startswith(old_sess_prefix):
                    w.set_user_var(
                        USER_VAR_HC_SESSION,
                        f"{actual}:{sess[len(old_sess_prefix) :]}",
                    )
                    changed = True
                hc_id = str(w.user_vars.get(USER_VAR_HC_ID) or "")
                if hc_id.startswith(old_hc_prefix):
                    w.set_user_var(
                        USER_VAR_HC_ID,
                        f"{actual}/{hc_id[len(old_hc_prefix) :]}",
                    )
                    changed = True
            if changed:
                with suppress(AttributeError, RuntimeError):
                    tm.mark_tab_bar_dirty()
                self._notify_bar(tm)

    def rename_machine_async(
        self,
        old_name: str,
        new_name: str,
        *,
        on_done: Callable[[], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        old = old_name.strip()
        new = validate_machine_name(new_name)
        if not old or old == new:
            on_done()
            return

        def _on_renamed(res: Any) -> None:
            actual = str((res or {}).get("name") or new)
            self._apply_renamed_machine_windows(old, actual)
            on_done()

        self._client.machine_rename_async(
            old, new, on_reply=_on_renamed, on_error=on_error
        )

    def remove_machine_async(
        self,
        machine: str,
        *,
        on_done: Callable[[], None],
        on_error: Callable[[Exception], None],
    ) -> None:
        name = machine.strip()
        if not name:
            raise ValueError("Machine name cannot be empty.")

        def _on_removed(_res: Any) -> None:
            self._recovery.clear_machine_state(name)
            on_done()

        self._client.machine_rm_async(name, on_reply=_on_removed, on_error=on_error)

    def run_task(self, target_window_id: int, argv: list[str]) -> None:
        location = "tab"
        cmd_parts: list[str] = []
        i = 0
        while i < len(argv):
            if not cmd_parts and argv[i] == "--location" and i + 1 < len(argv):
                location = argv[i + 1]
                i += 2
                continue
            cmd_parts.append(argv[i])
            i += 1

        src_win, tm = self._windows.resolve_source(target_window_id)
        key = self._windows.tm_session_key(tm)
        boss = self._windows.boss
        if key is None:
            boss.show_error(
                "herdr-core run",
                "Current Kitty OS window is not attached to a herdr-core session.",
            )
            return

        src_wid = int(src_win.id) if src_win is not None else None

        def _run_line(raw_line: str) -> None:
            if not (cmd_line := (raw_line or "").strip()):
                return
            try:
                self.spawn_in_session_async(
                    key,
                    line=cmd_line,
                    location=location,
                    window_id=src_wid,
                    on_done=lambda _w: None,
                    on_error=lambda exc: boss.show_error("herdr-core (run)", str(exc)),
                )
            except RECOVERABLE_ERRORS as exc:
                boss.show_error("herdr-core (run)", str(exc))

        if cmd_parts:
            _run_line(" ".join(cmd_parts))
            return

        where = f" on {key.machine}" if key.machine else ""
        boss.get_line(
            f"Run command{where}:",
            _run_line,
            window=src_win,
            prompt=f"{key.machine}$ " if key.machine else "$ ",
            window_title=f"Run herdr-core command ({key.machine or 'local'})",
        )
