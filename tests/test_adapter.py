"""Kitty-side behavior that does not need a GUI or a running daemon."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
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


if __name__ == "__main__":
    unittest.main()
