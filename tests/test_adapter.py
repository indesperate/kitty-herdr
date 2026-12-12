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
        hub.view_for_os_window.return_value = "tree"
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

    def test_peek_close_returns_to_hub_unless_dismissed(self) -> None:
        from herdr.common import USER_VAR_HC_PEEK
        from herdr.engine import HerdrEngine
        from herdr.hub.manager import HubWindowManager

        peek_win = SimpleNamespace(
            id=50, os_window_id=7, user_vars={USER_VAR_HC_PEEK: "1"}
        )
        hub_win = SimpleNamespace(id=51, os_window_id=7, user_vars={})
        tm = SimpleNamespace(os_window_id=7, tabs=[Mock()], os_window_floats=[[peek_win]])
        boss = SimpleNamespace(
            os_window_map={7: tm},
            all_tab_managers=[tm],
            mark_window_for_close=Mock(),
        )
        hub = HubWindowManager(boss)
        hub.set_view_for_os_window(7, "tree")
        hub.show_in_tm = Mock(return_value=(hub_win, True))  # type: ignore[method-assign]

        engine = HerdrEngine.__new__(HerdrEngine)
        engine.boss = boss
        engine.hub = hub
        engine.windows = Mock(is_detaching=Mock(return_value=False))
        engine._hub_bridge = Mock()
        engine._bar_bridge = Mock()
        engine._shutting_down = False

        scheduled: list[Any] = []
        with patch(
            "herdr.engine.schedule_kitty_timer",
            side_effect=lambda _delay, cb: scheduled.append(cb),
        ):
            # Programmatic dismissal (clicking behind Peek) must not reopen Hub.
            self.assertTrue(hub.close_peek_in_os_window(7))
            engine.on_close(peek_win, {})
            self.assertEqual(scheduled, [])

            # Natural exit (Ctrl+\ detach) reopens Hub on the next tick once Peek is gone.
            tm.os_window_floats = []
            engine.on_close(peek_win, {})
            self.assertEqual(len(scheduled), 1)
            scheduled[0](1)
            hub.show_in_tm.assert_called_once_with(tm, view="tree")
            engine._hub_bridge.notify_hub_shown.assert_called_once_with(
                hub_win, needs_shown=True, view="tree"
            )
            engine._bar_bridge.schedule_push.assert_called_once_with(tm)


if __name__ == "__main__":
    unittest.main()
