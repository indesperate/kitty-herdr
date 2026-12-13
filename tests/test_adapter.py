"""Kitty-side behavior that does not need a GUI or a running daemon."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "kitty"))

from herdr.common import SessionKey, parse_session_spec
from herdr.drop import RemoteDropController, quote_paste_paths
from herdr.recovery import RecoveryManager
from herdr.sessions import SessionManager


class SessionTests(unittest.TestCase):
    def test_window_tags(self) -> None:
        for tag, key in [
            (" dev ", SessionKey(None, "dev")),
            (":dev", SessionKey(None, "dev")),
            (" vps : dev ", SessionKey("vps", "dev")),
        ]:
            self.assertEqual(parse_session_spec(tag), key)
            self.assertEqual(parse_session_spec(key.display), key)
        for tag in ("", "vps:", "vps:a:b", "a\nb", "a\rb"):
            with self.assertRaises(ValueError):
                parse_session_spec(tag)

    def test_layout_cache_ignores_timestamps_but_explicit_saves_touch(self) -> None:
        key = SessionKey(None, "dev")
        windows, store, tm = Mock(), Mock(), Mock()
        windows.boss.is_quitting = False
        windows.is_detaching.return_value = False
        layout = {"active_tab_index": 0, "tabs": [{"title": "main"}]}
        windows.snapshot_tab_manager.return_value = layout
        recovery = RecoveryManager(
            windows,
            Mock(),
            store,
            open_session=Mock(),
            session_for_addr=Mock(),
            is_shutting_down=lambda: False,
        )
        recovery.save_if_changed(tm, key_hint=key)
        recovery.save_if_changed(tm, key_hint=key)
        store.save_snapshot_notify.assert_called_once()
        self.assertNotIn("updated_ms", layout)
        recovery.save_snapshot_sync(tm, key, updated_ms=42)
        store.save_snapshot.assert_called_once_with(
            key, {**layout, "updated_ms": 42}, touch=True
        )
        recovery.invalidate_saved_layout(key)
        recovery.save_if_changed(tm, key_hint=key)
        self.assertEqual(store.save_snapshot_notify.call_count, 2)

    def test_open_while_async_plan_is_in_flight(self) -> None:
        key = SessionKey(None, "dev")
        windows, client, hub = Mock(), Mock(), Mock()
        manager = SessionManager(windows, client, Mock(), hub, Mock(), Mock())
        tm = SimpleNamespace(os_window_id=42)
        windows.boss.os_window_map = {42: tm}
        windows.boss.add_os_window.return_value = 42
        windows.find_open_session_tm.return_value = None
        done, error = Mock(), Mock()
        manager.open_session_async(key, on_done=done, on_error=error)
        reply = client.plan_open_session_async.call_args.kwargs["on_reply"]

        with patch("herdr.sessions.materialize_session_plan") as materialize:
            materialize.return_value = (Mock(), {})
            self.assertEqual(manager.open_session(key, hide_hub=False), 42)
            hub.ensure_bar_in_tm.assert_called_once_with(tm)
            hub.focus_session_and_hide_hub.assert_not_called()
            windows.find_open_session_tm.return_value = tm
            reply({})
            materialize.assert_called_once()
        windows.boss.add_os_window.assert_called_once()
        done.assert_called_once_with(42)
        error.assert_not_called()
        hub.focus_session_and_hide_hub.assert_called_once_with(42)


class PasteTests(unittest.TestCase):
    def test_posix_quoting_and_control_character_rejection(self) -> None:
        safe = "/tmp/a_b-1.2+3=4:5@6%7~8,9/file.png"
        self.assertEqual(
            quote_paste_paths([safe, "/tmp/my file.png", "/tmp/it's$here"]),
            safe + " '/tmp/my file.png' '/tmp/it'\\''s$here' ",
        )
        self.assertIsNone(quote_paste_paths([]))
        for bad in ("", "\n", "\r", "\t", "\x1b", "\x7f", "\x9f"):
            self.assertIsNone(quote_paste_paths([safe, bad]))

    def test_uploaded_paths_are_quoted_at_paste_time(self) -> None:
        windows, hub, client = Mock(), Mock(), Mock()
        win = SimpleNamespace(id=5, os_window_id=7, paste_text=Mock())
        windows.boss.window_id_map = {5: win}
        windows.ensure_bound.return_value = (SessionKey("vps", "dev"), "vps/t3")
        hub.is_float_window.return_value = False
        controller = RemoteDropController(
            windows,
            hub,
            client,
            set_status_notice=Mock(),
            is_shutting_down=lambda: False,
        )
        with patch("herdr.drop.schedule_kitty_timer", return_value=None):
            controller.handle_window_drop(
                win, {"text/uri-list": b"file:///tmp/source.png"}, Mock()
            )
        win.paste_text.assert_not_called()
        reply = client.put_files_async.call_args.kwargs["on_reply"]
        reply({"paths": ["/remote/it's here.png"], "refused": []})
        win.paste_text.assert_called_once_with("'/remote/it'\\''s here.png' ")


class PreviewTests(unittest.TestCase):
    def test_capture_window_preview_trims_trailing_blank_lines_and_keeps_ansi(self) -> None:
        from herdr.hub_bridge import capture_window_preview

        win = Mock()
        win.as_text.return_value = (
            "\x1b[32mline1\x1b[0m\r\n"
            "\x1b[1;31mline2\x1b[0m\n"
            "\x1b[0m   \n"
            "\n"
        )
        self.assertEqual(
            capture_window_preview(win, max_lines=5),
            ["\x1b[32mline1\x1b[0m", "\x1b[1;31mline2\x1b[0m"],
        )
        self.assertEqual(
            capture_window_preview(win, max_lines=1),
            ["\x1b[1;31mline2\x1b[0m"],
        )

    def test_hub_bridge_streams_deduplicated_preview_and_cancels_timer_on_hide(self) -> None:
        from herdr.common import encode_hub_preview_dcs
        from herdr.hub_bridge import HubBridge

        hub_win = SimpleNamespace(id=99, os_window_id=1)
        pane_win = SimpleNamespace(id=10, as_text=Mock(return_value="\x1b[36mhi\x1b[0m\n\n"))
        windows = Mock()
        windows.boss.window_id_map = {99: hub_win, 10: pane_win}
        windows.boss.child_monitor.needs_write.return_value = True
        windows.window_tm.return_value = None
        hub = Mock()
        hub.is_float_window.return_value = False
        hub.is_float_visible.return_value = True
        hub.view_for_os_window.return_value = "sessions"
        bridge = HubBridge(
            windows,
            hub,
            Mock(),
            Mock(),
            on_bar_dirty=Mock(),
            on_snapshot_counts=Mock(),
            has_live_bars=lambda: False,
            is_shutting_down=lambda: False,
        )
        bridge._ready_hub_wids.add(99)

        scheduled: list[Any] = []

        def fake_schedule(_interval: float, cb: Any, *, repeats: bool = False) -> int:
            self.assertTrue(repeats)
            scheduled.append(cb)
            return 777

        with (
            patch("herdr.hub_bridge.schedule_kitty_timer", side_effect=fake_schedule),
            patch("herdr.hub_bridge.cancel_kitty_timer") as cancel_timer,
        ):
            bridge.handle_hub_osc(hub_win, {"action": "inspect", "window_id": 10})
            windows.boss.child_monitor.needs_write.assert_called_once_with(
                99, encode_hub_preview_dcs(10, ["\x1b[36mhi\x1b[0m"])
            )
            self.assertEqual(len(scheduled), 1)

            # Unchanged screen content on timer tick writes nothing.
            scheduled[0](777)
            self.assertEqual(windows.boss.child_monitor.needs_write.call_count, 1)

            # Changed screen content pushes updated preview.
            pane_win.as_text.return_value = "\x1b[32mdone\x1b[0m\n"
            scheduled[0](777)
            self.assertEqual(windows.boss.child_monitor.needs_write.call_count, 2)
            self.assertEqual(
                windows.boss.child_monitor.needs_write.call_args.args,
                (99, encode_hub_preview_dcs(10, ["\x1b[32mdone\x1b[0m"])),
            )

            # Hiding Hub cancels timer and clears inspect target.
            bridge.notify_hub_hidden(hub_win)
            cancel_timer.assert_called_once_with(777)

    def test_peek_overlays_visible_hub_and_restores_float_spec_on_close(self) -> None:
        from herdr.common import USER_VAR_HC_HUB, USER_VAR_HC_PEEK
        from herdr.engine import HerdrEngine
        from herdr.hub.manager import _FLOAT_SPEC, _PEEK_FLOAT_SPEC, HubWindowManager

        class FakeSpec:
            def __init__(self, raw: str, hidden: bool = False) -> None:
                self.raw = raw
                self.hidden = hidden

            def _replace(self, **kwargs: Any) -> FakeSpec:
                return FakeSpec(self.raw, hidden=kwargs.get("hidden", self.hidden))

        class FakeGroup(list[Any]):
            def __init__(self, windows: list[Any], floating: FakeSpec) -> None:
                super().__init__(windows)
                self.floating = floating

        tab = SimpleNamespace(
            windows=SimpleNamespace(float_for_window_id=lambda _wid: hub_grp),
            set_float_spec=Mock(),
            set_float_hidden=Mock(),
        )
        hub_win = SimpleNamespace(
            id=51,
            os_window_id=7,
            user_vars={USER_VAR_HC_HUB: "1"},
            tabref=lambda: tab,
        )
        hub_grp = FakeGroup([hub_win], FakeSpec(_FLOAT_SPEC, hidden=False))
        peek_win = SimpleNamespace(
            id=50,
            os_window_id=7,
            user_vars={USER_VAR_HC_PEEK: "1"},
            tabref=lambda: tab,
        )
        tm = SimpleNamespace(
            os_window_id=7,
            tabs=[tab],
            active_tab=tab,
            os_window_floats=[hub_grp],
            sync_os_window_docks=Mock(),
        )
        boss = SimpleNamespace(
            os_window_map={7: tm},
            all_tab_managers=[tm],
            focus_os_window=Mock(),
            mark_window_for_close=Mock(),
        )
        hub = HubWindowManager(boss)

        fake_launch = SimpleNamespace(
            parse_launch_args=Mock(return_value=("opts", [])),
            launch=Mock(return_value=peek_win),
        )
        fake_types = SimpleNamespace(parse_float_spec=lambda s: FakeSpec(s))

        import importlib

        real_import = importlib.import_module

        def fake_import(name: str, package: str | None = None) -> Any:
            if name == "kitty.launch":
                return fake_launch
            if name == "kitty.types":
                return fake_types
            return real_import(name, package)

        with (
            patch("herdr.hub.manager.importlib.import_module", side_effect=fake_import),
            patch("herdr.hub.manager.find_hc_binary", return_value="hc"),
        ):
            win = hub.open_peek_in_tm(tm, "t1")
            self.assertIs(win, peek_win)
            tab.set_float_hidden.assert_not_called()
            self.assertIn("--type=overlay", fake_launch.parse_launch_args.call_args.args[0])
            self.assertIs(fake_launch.launch.call_args.kwargs["overlay_target"], hub_win)
            self.assertEqual(tab.set_float_spec.call_args.args[1].raw, _PEEK_FLOAT_SPEC)

            # Closing Peek overlay restores Hub's borderless spec while keeping hidden=False.
            engine = HerdrEngine.__new__(HerdrEngine)
            engine.hub = hub
            engine.on_close(peek_win, {})
            restored = tab.set_float_spec.call_args.args[1]
            self.assertEqual(restored.raw, _FLOAT_SPEC)
            self.assertFalse(restored.hidden)

            # If Hub was hidden before Peek finished closing, restore preserves hidden=True.
            hub_grp.floating = FakeSpec(_PEEK_FLOAT_SPEC, hidden=True)
            engine.on_close(peek_win, {})
            restored_hidden = tab.set_float_spec.call_args.args[1]
            self.assertEqual(restored_hidden.raw, _FLOAT_SPEC)
            self.assertTrue(restored_hidden.hidden)


class BarSplitAndToastTests(unittest.TestCase):
    def test_tab_raw_splits_strips_bias_and_skips_single_pane_tabs(self) -> None:
        from herdr.bar.bridge import _tab_raw_splits

        class FakeTab(list[Any]):
            def __init__(self, wids: list[int], layout_state: dict[str, Any] | None) -> None:
                super().__init__(SimpleNamespace(id=w) for w in wids)
                self._lstate = layout_state
                self.serialize_calls = 0

            def serialize_layout_state_for_session(self) -> dict[str, Any] | None:
                self.serialize_calls += 1
                return self._lstate

        # Single-pane tabs never call serialize_layout_state_for_session.
        single = FakeTab([1], {"pairs": {"horizontal": True, "one": 1, "two": 2}})
        self.assertEqual(_tab_raw_splits(single, [1]), (None, []))
        self.assertEqual(single.serialize_calls, 0)

        # Multi-pane tabs strip volatile float bias and keep clean window_groups.
        multi = FakeTab(
            [1, 2, 3],
            {
                "pairs": {
                    "horizontal": True,
                    "bias": 0.4321,
                    "one": 1,
                    "two": {"horizontal": False, "bias": 0.65, "one": 10, "two": 3},
                },
                "all_windows": {
                    "window_groups": [
                        {"id": 10, "window_ids": [2], "active_window_id": 2},
                    ]
                },
            },
        )
        splits, groups = _tab_raw_splits(multi, [1, 2, 3])
        self.assertEqual(
            splits,
            {
                "h": True,
                "one": 1,
                "two": {"h": False, "one": 10, "two": 3},
            },
        )
        self.assertEqual(groups, [{"id": 10, "window_ids": [2]}])

    def test_toast_payload_includes_duration_ms(self) -> None:
        from herdr.toast import ToastController

        windows, hub = Mock(), Mock()
        tm = SimpleNamespace(os_window_id=1)
        toast_win = SimpleNamespace(id=77, os_window_id=1)
        windows.find_window_by_hc_id.return_value = None
        windows.boss.os_window_map = {1: tm}
        windows.find_last_session_tm.return_value = tm
        windows.boss.child_monitor.needs_write.return_value = True
        hub.show_toast_in_tm.return_value = toast_win
        hub.is_toast_launching.return_value = False

        ctrl = ToastController(
            windows,
            hub,
            jump_to_attention=Mock(),
            is_shutting_down=lambda: False,
        )
        ctrl._ready_wids.add(77)

        with patch("herdr.toast.schedule_kitty_timer", return_value=1):
            ctrl.on_attention({"addr": "t1", "state": "blocked", "unseen_count": 3})
            sent_blocked = windows.boss.child_monitor.needs_write.call_args.args[1]
            self.assertIn(b'"duration_ms":6000', sent_blocked)
            self.assertIn(b'"extra_count":2', sent_blocked)

            ctrl.on_attention({"addr": "t2", "state": "done", "unseen_count": 1})
            sent_done = windows.boss.child_monitor.needs_write.call_args.args[1]
            self.assertIn(b'"duration_ms":3500', sent_done)

    def test_bar_payload_resolves_tab_app_from_osc_and_daemon_pane_meta(self) -> None:
        from herdr.bar.bridge import BarBridge

        class FakeTab(list[Any]):
            def __init__(self, tab_id: int, title: str, wins: list[Any]) -> None:
                super().__init__(wins)
                self.id = tab_id
                self.name = ""
                self.active_window = wins[0] if wins else None
                self.windows = SimpleNamespace(active_main_window=self.active_window)
                self.current_layout = SimpleNamespace(name="splits")
                self.needs_attention = False
                if wins and not getattr(wins[0], "title", ""):
                    wins[0].title = title

        osc_ps = Mock()
        osc_ps.most_urgent.return_value = SimpleNamespace(
            state="working", app="claude", progress=None
        )
        osc_ps.rank.return_value = 3
        win_osc = SimpleNamespace(id=1, title="fix bug", program_status=osc_ps)
        win_hc = SimpleNamespace(id=2, title="main.rs", program_status=None)
        win_plain = SimpleNamespace(id=3, title="nvim foo.rs", program_status=None)
        t1 = FakeTab(11, "fix bug", [win_osc])
        t2 = FakeTab(12, "main.rs", [win_hc])
        t3 = FakeTab(13, "nvim foo.rs", [win_plain])
        tm = SimpleNamespace(os_window_id=1, tabs=[t1, t2, t3], active_tab=t1)

        windows, hub, sessions = Mock(), Mock(), Mock()
        windows.boss.os_window_map = {1: tm}
        windows.boss.all_tab_managers = [tm]
        windows.tm_session_key.return_value = SessionKey(None, "dev")
        windows.hc_id.side_effect = lambda w: "t2" if w is win_hc else None
        hub.is_float_window.return_value = False
        hub.find_float_in_tm.return_value = None

        bridge = BarBridge(
            windows,
            hub,
            sessions,
            toggle_hub=Mock(),
            is_shutting_down=lambda: False,
        )
        windows.cached_cwd.side_effect = lambda w: "/home/u/local" if w is win_plain else ""
        t3.name = "pinned-ops"
        bridge.on_snapshot_pane_meta(
            {"t2": ("nvim src/main.rs", "Fix push", "/srv/remote/repo")}
        )
        payload = bridge.build_payload_for_tm(tm)
        self.assertEqual(
            [t["app"] for t in payload["tabs"]],
            ["claude", "nvim src/main.rs", ""],
        )
        self.assertEqual(
            [t.get("pinned_title", False) for t in payload["tabs"]],
            [False, False, True],
        )
        self.assertEqual(
            [t.get("osc_title", "") for t in payload["tabs"]],
            ["", "Fix push", ""],
        )
        self.assertEqual(
            [t.get("cwd", "") for t in payload["tabs"]],
            ["", "/srv/remote/repo", "/home/u/local"],
        )

    def test_bar_payload_prefers_local_cached_cwd_and_remote_hc_cwd(self) -> None:
        from herdr.bar.bridge import BarBridge

        class FakeTab(list[Any]):
            def __init__(self, tab_id: int, win: Any) -> None:
                super().__init__([win])
                self.id = tab_id
                self.name = ""
                self.active_window = win
                self.windows = SimpleNamespace(active_main_window=win)
                self.current_layout = SimpleNamespace(name="splits")
                self.needs_attention = False

        local_win = SimpleNamespace(id=1, title="fish", program_status=None)
        remote_win = SimpleNamespace(id=2, title="fish", program_status=None)
        t_local = FakeTab(1, local_win)
        t_remote = FakeTab(2, remote_win)
        tm = SimpleNamespace(os_window_id=1, tabs=[t_local, t_remote], active_tab=t_local)

        windows, hub, sessions = Mock(), Mock(), Mock()
        windows.boss.os_window_map = {1: tm}
        windows.boss.all_tab_managers = [tm]
        windows.tm_session_key.return_value = SessionKey(None, "dev")
        windows.hc_id.side_effect = lambda w: "t1" if w is local_win else "vps/t2"
        windows.cached_cwd.side_effect = lambda w: (
            "/home/u/fresh-local" if w is local_win else "/home/u/local-host-cwd"
        )
        hub.is_float_window.return_value = False
        hub.find_float_in_tm.return_value = None

        bridge = BarBridge(
            windows,
            hub,
            sessions,
            toggle_hub=Mock(),
            is_shutting_down=lambda: False,
        )
        bridge.on_snapshot_pane_meta(
            {
                "t1": ("fish", "", "/home/u/stale-hc"),
                "vps/t2": ("fish", "", "/srv/remote/api"),
            }
        )
        payload = bridge.build_payload_for_tm(tm)
        self.assertEqual(
            [t.get("cwd", "") for t in payload["tabs"]],
            ["/home/u/fresh-local", "/srv/remote/api"],
        )

    def test_event_subscriber_forwards_daemon_pane_meta_without_json_parse(
        self,
    ) -> None:
        from herdr.rpc import HcEventSubscriber

        msg = {
            "event": "hub_snapshot",
            "snapshot_json": '{"entries":[]}',
            "counts": [0, 1, 2, 0],
            "pane_meta": {
                "t1": ["codex", "Approve push", "/srv/app"],
                "t2": ["lazygit", "", "/srv/repo"],
                "bad": ["too-short"],
            },
            "shown": False,
        }

        on_snap = Mock()
        on_meta = Mock()
        sub = HcEventSubscriber(
            Mock(),
            on_hub_snapshot=on_snap,
            on_pane_meta=on_meta,
        )
        sub.handle_message(msg)
        on_meta.assert_called_once_with(
            {
                "t1": ("codex", "Approve push", "/srv/app"),
                "t2": ("lazygit", "", "/srv/repo"),
            }
        )
        on_snap.assert_called_once_with('{"entries":[]}', (0, 1, 2, 0), False, None, None)

    def test_engine_on_cwd_change_pushes_bar_only_when_cwd_changes(self) -> None:
        from herdr.engine import HerdrEngine

        engine = HerdrEngine.__new__(HerdrEngine)
        tm = SimpleNamespace(os_window_id=7)
        win = SimpleNamespace(id=10, os_window_id=7)
        engine.hub = Mock()
        engine.hub.is_float_window.return_value = False
        engine.windows = Mock()
        engine.windows.note_cwd.side_effect = [True, False]
        engine.windows.window_tm.return_value = tm
        engine._bar_bridge = Mock()

        engine.on_cwd_change(win, {"cwd": "/home/u/proj"})
        engine.windows.note_cwd.assert_called_once_with(10, "/home/u/proj")
        engine._bar_bridge.schedule_push.assert_called_once_with(tm)

        engine.on_cwd_change(win, {"cwd": "/home/u/proj"})
        self.assertEqual(engine._bar_bridge.schedule_push.call_count, 1)

    def test_ensure_bar_disables_kitty_dock_border_idempotently(self) -> None:
        from herdr.common import USER_VAR_HC_BAR
        from herdr.hub.manager import HubWindowManager

        bar_win = SimpleNamespace(
            id=42,
            os_window_id=7,
            user_vars={USER_VAR_HC_BAR: "1"},
            effective_border=lambda: 1,
        )
        tab = SimpleNamespace(relayout=Mock())
        tm = SimpleNamespace(
            os_window_id=7,
            tabs=[tab],
            active_tab=tab,
            os_window_docks=[[bar_win]],
        )
        hub = HubWindowManager(SimpleNamespace())

        got = hub.ensure_bar_in_tm(tm)
        self.assertIs(got, bar_win)
        self.assertEqual(bar_win.effective_border(), 0)
        tab.relayout.assert_called_once()

        # Calling again is a no-op (no redundant relayout).
        hub.ensure_bar_in_tm(tm)
        self.assertEqual(bar_win.effective_border(), 0)
        tab.relayout.assert_called_once()


if __name__ == "__main__":
    unittest.main()
