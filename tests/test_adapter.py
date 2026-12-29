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
        windows, client, tm = Mock(), Mock(), Mock()
        windows.boss.is_quitting = False
        windows.is_detaching.return_value = False
        layout = {"active_tab_index": 0, "tabs": [{"title": "main"}]}
        windows.snapshot_tab_manager.return_value = layout
        recovery = RecoveryManager(
            windows,
            client,
            open_session=Mock(),
            session_for_addr=Mock(),
            is_shutting_down=lambda: False,
        )
        recovery.save_if_changed(tm, key_hint=key)
        recovery.save_if_changed(tm, key_hint=key)
        client.save_snapshot_notify.assert_called_once()
        self.assertNotIn("updated_ms", layout)
        recovery.save_snapshot_sync(tm, key, updated_ms=42)
        client.save_snapshot.assert_called_once_with(
            key, {**layout, "updated_ms": 42}, touch=True
        )
        recovery.invalidate_saved_layout(key)
        recovery.save_if_changed(tm, key_hint=key)
        self.assertEqual(client.save_snapshot_notify.call_count, 2)

    def test_open_while_async_plan_is_in_flight(self) -> None:
        key = SessionKey(None, "dev")
        windows, client, hub = Mock(), Mock(), Mock()
        manager = SessionManager(windows, client, hub, Mock(), Mock())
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
        windows.resolve_cwd.return_value = "/srv/work/api"
        hub.is_float_window.return_value = False
        client.put_files_async.return_value = 11
        controller = RemoteDropController(
            windows,
            hub,
            client,
            is_shutting_down=lambda: False,
        )
        with patch("herdr.transfer_float.schedule_kitty_timer", return_value=None):
            controller.handle_window_drop(
                win, {"text/uri-list": b"file:///tmp/source.png"}, Mock()
            )
        win.paste_text.assert_not_called()
        call_kwargs = client.put_files_async.call_args.kwargs
        self.assertEqual(call_kwargs["cwd"], "/srv/work/api")
        self.assertFalse(call_kwargs["stage_only"])
        self.assertFalse(call_kwargs["unlink_after"])
        reply = call_kwargs["on_reply"]
        reply({"paths": ["/remote/it's here.png"], "refused": []})
        win.paste_text.assert_called_once_with("'/remote/it'\\''s here.png' ")

    def test_clipboard_hook_delegates_when_paste_events_enabled(self) -> None:
        orig_paste = Mock()
        clipboard = Mock()
        clipboard.get_available_mime_types_for_paste.return_value = ("image/png",)
        win = SimpleNamespace(
            id=5,
            os_window_id=7,
            destroyed=False,
            screen=SimpleNamespace(paste_events=True),
        )
        windows, hub, client = Mock(), Mock(), Mock()
        windows.boss = SimpleNamespace(
            paste_from_clipboard=orig_paste,
            window_for_dispatch=win,
            active_window=win,
            clipboard=clipboard,
        )
        hub.is_float_window.return_value = False

        controller = RemoteDropController(
            windows, hub, client, is_shutting_down=lambda: False
        )
        controller.install_clipboard_hook()
        windows.boss.paste_from_clipboard()

        orig_paste.assert_called_once()
        clipboard.get_available_mime_types_for_paste.assert_not_called()

    def test_local_clipboard_image_registers_atexit_unlink(self) -> None:
        unlink_mock = Mock()
        win = SimpleNamespace(id=5, os_window_id=7, paste_text=Mock())
        windows, hub, client = Mock(), Mock(), Mock()
        windows.boss = SimpleNamespace(
            atexit=SimpleNamespace(unlink=unlink_mock),
            show_error=Mock(),
        )
        windows.ensure_bound.return_value = (None, None)
        hub.is_float_window.return_value = False

        controller = RemoteDropController(
            windows, hub, client, is_shutting_down=lambda: False
        )
        with patch(
            "herdr.drop._write_temp_image", return_value="/tmp/herdr-drop-local.png"
        ):
            controller.handle_window_drop(win, {"image/png": b"\x89PNGdata"}, Mock())

        unlink_mock.assert_called_once_with("/tmp/herdr-drop-local.png")
        win.paste_text.assert_called_once_with("/tmp/herdr-drop-local.png ")
        client.put_files_async.assert_not_called()

    def test_transfer_float_positions_under_cursor_and_flips_near_bottom(self) -> None:
        from herdr.hub.manager import compute_transfer_float_spec

        mid_win = SimpleNamespace(
            screen=SimpleNamespace(
                columns=100, lines=24, cursor=SimpleNamespace(x=10, y=5)
            )
        )
        spec_mid = compute_transfer_float_spec(mid_win)
        self.assertIn("size=46x2", spec_mid)
        self.assertIn("anchor=top-left", spec_mid)
        self.assertIn("offset=10,6", spec_mid)
        self.assertIn("focusable=no", spec_mid)
        self.assertIn("border-radius=10pt", spec_mid)
        self.assertIn("shadow=none", spec_mid)

        # Near bottom row (y=22 on 24-row screen) -> flips cleanly above cursor (y=20).
        bot_win = SimpleNamespace(
            screen=SimpleNamespace(
                columns=100, lines=24, cursor=SimpleNamespace(x=80, y=22)
            )
        )
        spec_bot = compute_transfer_float_spec(bot_win)
        self.assertIn("offset=54,20", spec_bot)

        # Narrow pane clamps width cleanly.
        narrow_win = SimpleNamespace(
            screen=SimpleNamespace(
                columns=30, lines=10, cursor=SimpleNamespace(x=25, y=2)
            )
        )
        spec_narrow = compute_transfer_float_spec(narrow_win)
        self.assertIn("size=28x2", spec_narrow)
        self.assertIn("offset=2,3", spec_narrow)

    def test_small_and_clipboard_transfers_stay_quiet_while_large_files_open_float_and_cancel(
        self,
    ) -> None:
        windows, hub, client = Mock(), Mock(), Mock()
        win = SimpleNamespace(id=5, os_window_id=7, paste_text=Mock())
        float_win = SimpleNamespace(id=88, os_window_id=7, user_vars={"hc_transfer": "21"})
        windows.boss.window_id_map = {5: win, 88: float_win}
        windows.boss.child_monitor.needs_write.return_value = True
        windows.ensure_bound.return_value = (SessionKey("vps", "dev"), "vps/t3")
        windows.resolve_cwd.return_value = "/srv/work"
        hub.is_float_window.return_value = False
        hub.open_transfer_float_for_window.return_value = float_win
        hub.transfer_req_id.return_value = 21

        timers: list[tuple[float, Any]] = []

        def _fake_timer(delay: float, cb: Any, **_kw: Any) -> int:
            timers.append((delay, cb))
            return len(timers)

        controller = RemoteDropController(
            windows,
            hub,
            client,
            is_shutting_down=lambda: False,
        )
        transfers = controller.transfers

        # 1. Small file (<= 1 MiB) stays silent before 0.5s timer and finishes with zero float spawn.
        client.put_files_async.return_value = 20
        with patch("herdr.transfer_float.schedule_kitty_timer", side_effect=_fake_timer):
            controller.handle_window_drop(
                win, {"text/uri-list": b"file:///tmp/tiny.txt"}, Mock()
            )
            transfers.on_transfer_progress(
                {
                    "req_id": 20,
                    "phase": "uploading",
                    "label": "tiny.txt",
                    "route": "ssh",
                    "bytes_sent": 50,
                    "bytes_total": 100,
                }
            )
            hub.open_transfer_float_for_window.assert_not_called()
            reply_small = client.put_files_async.call_args.kwargs["on_reply"]
            reply_small({"paths": ["/srv/work/tiny.txt"], "refused": []})
        hub.open_transfer_float_for_window.assert_not_called()
        win.paste_text.assert_called_once_with("/srv/work/tiny.txt ")

        # 2. Clipboard image sends stage_only=True, cwd=None, unlink_after=True and stays silent.
        client.put_files_async.return_value = 22
        with (
            patch("herdr.transfer_float.schedule_kitty_timer", side_effect=_fake_timer),
            patch("herdr.drop._write_temp_image", return_value="/tmp/herdr-drop-1.png"),
        ):
            controller.handle_window_drop(win, {"image/png": b"\x89PNGdata"}, Mock())
            img_kwargs = client.put_files_async.call_args.kwargs
            self.assertIsNone(img_kwargs["cwd"])
            self.assertTrue(img_kwargs["stage_only"])
            self.assertTrue(img_kwargs["unlink_after"])
            transfers.on_transfer_progress(
                {
                    "req_id": 22,
                    "phase": "uploading",
                    "label": "image.png",
                    "route": "hc",
                    "bytes_sent": 100,
                    "bytes_total": 2 * 1024 * 1024,
                }
            )
            hub.open_transfer_float_for_window.assert_not_called()
            img_kwargs["on_reply"]({"paths": ["/tmp/hc/image.png"], "refused": []})

        # 3. Large real file (> 1 MiB) opens transfer float immediately, pushes DCS on ready, and supports cancel.
        client.put_files_async.return_value = 21
        timers.clear()
        with patch("herdr.transfer_float.schedule_kitty_timer", side_effect=_fake_timer):
            controller.handle_window_drop(
                win, {"text/uri-list": b"file:///tmp/big.tar.gz"}, Mock()
            )
            transfers.on_transfer_progress(
                {
                    "req_id": 21,
                    "phase": "uploading",
                    "label": "big.tar.gz",
                    "route": "ssh",
                    "dest": "/srv/work",
                    "bytes_sent": 1024 * 1024,
                    "bytes_total": 10 * 1024 * 1024,
                    "speed_bps": 5 * 1024 * 1024,
                }
            )
            hub.open_transfer_float_for_window.assert_called_once_with(win, 21)
            transfers.handle_transfer_osc(float_win, {"action": "transfer_ready"})
            self.assertTrue(windows.boss.child_monitor.needs_write.called)
            sent_dcs = windows.boss.child_monitor.needs_write.call_args.args[1]
            self.assertNotIn(b'"duration_ms"', sent_dcs)

            # Clicking `×` cancels daemon transfer and arms auto-close timer.
            transfers.handle_transfer_osc(
                float_win, {"action": "cancel_transfer", "req_id": 21}
            )
            client.transport.cancel.assert_called_with(21)
            # Trigger auto-close timer -> closes float cleanly.
            self.assertTrue(timers)
            timers[-1][1]()
            hub.close_pane_float.assert_called_once_with(float_win)


class PreviewTests(unittest.TestCase):
    def test_capture_window_preview_trims_trailing_blank_lines_and_keeps_ansi(
        self,
    ) -> None:
        from herdr.hub_bridge import capture_window_preview

        win = Mock()
        win.as_text.return_value = (
            "\x1b[32mline1\x1b[0m\r\n\x1b[1;31mline2\x1b[0m\n\x1b[0m   \n\n"
        )
        self.assertEqual(
            capture_window_preview(win, max_lines=5),
            ["\x1b[32mline1\x1b[0m", "\x1b[1;31mline2\x1b[0m"],
        )
        self.assertEqual(
            capture_window_preview(win, max_lines=1),
            ["\x1b[1;31mline2\x1b[0m"],
        )

    def test_capture_window_preview_slices_bounded_historybuf_and_skips_alt_screen(
        self,
    ) -> None:
        from herdr.hub_bridge import capture_window_preview

        accessed: list[int] = []

        def fake_line(idx: int) -> Any:
            accessed.append(idx)
            # Index 0 is newest scrolled-off line ("h499"), index 499 is oldest ("h0").
            return SimpleNamespace(as_ansi=lambda: f"h{499 - idx}")

        hb = SimpleNamespace(count=500, line=fake_line)
        screen = SimpleNamespace(
            historybuf=hb,
            is_using_alternate_linebuf=lambda: False,
        )
        win = SimpleNamespace(
            screen=screen,
            as_text=Mock(return_value="s0\ns1\n   \n"),
        )
        lines = capture_window_preview(win, max_lines=6)
        self.assertEqual(lines, ["h496", "h497", "h498", "h499", "s0", "s1"])
        # Must only touch the 4 newest history lines (3, 2, 1, 0), never scanning all 500 lines.
        self.assertEqual(accessed, [3, 2, 1, 0])

        # Alternate screen (e.g. nvim / btop) must not prepend main-screen scrollback.
        accessed.clear()
        alt_win = SimpleNamespace(
            screen=SimpleNamespace(
                historybuf=hb,
                is_using_alternate_linebuf=lambda: True,
            ),
            as_text=Mock(return_value="alt0\nalt1\n"),
        )
        self.assertEqual(capture_window_preview(alt_win, max_lines=6), ["alt0", "alt1"])
        self.assertEqual(accessed, [])

    def test_hub_bridge_streams_deduplicated_preview_and_cancels_timer_on_hide(
        self,
    ) -> None:
        from herdr.common import encode_hub_preview_dcs
        from herdr.hub_bridge import HubBridge

        hub_win = SimpleNamespace(id=99, os_window_id=1)
        pane_win = SimpleNamespace(
            id=10, as_text=Mock(return_value="\x1b[36mhi\x1b[0m\n\n")
        )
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

    def test_toggle_hub_switches_live_between_surfaces_and_hides_on_repeat(
        self,
    ) -> None:
        from herdr.common import HUB_VIEW_ACTIVITY, HUB_VIEW_SEARCH, HUB_VIEW_SESSIONS
        from herdr.hub_bridge import HubBridge

        tm = SimpleNamespace(os_window_id=5)
        hub_win = SimpleNamespace(id=88, os_window_id=5)
        windows, hub, client, sessions = Mock(), Mock(), Mock(), Mock()
        windows.resolve_source.return_value = (None, tm)
        windows.tm_session_key.return_value = SessionKey(None, "dev")
        windows.window_tm.return_value = tm
        windows.boss.window_id_map = {88: hub_win}
        windows.boss.child_monitor.needs_write.return_value = True

        current_view = [HUB_VIEW_SESSIONS]
        hub.is_hub_focused_in_tm.return_value = True
        hub.view_for_os_window.side_effect = lambda _os_wid: current_view[0]

        def fake_show(_tm: Any, *, view: str) -> tuple[Any, bool]:
            changed = current_view[0] != view
            current_view[0] = view
            return hub_win, changed

        hub.show_in_tm.side_effect = fake_show

        bridge = HubBridge(
            windows,
            hub,
            client,
            sessions,
            on_bar_dirty=Mock(),
            has_live_bars=lambda: False,
            is_shutting_down=lambda: False,
        )
        bridge._ready_hub_wids.add(88)
        bridge._hub_last_snapshot = '{"entries":[]}'

        # 1. Hub already open in `sessions`: `alt+k` (`view="search"`) switches live to `search`!
        bridge.toggle_hub(toggle=True, view=HUB_VIEW_SEARCH)
        hub.hide_in_os_window.assert_not_called()
        hub.show_in_tm.assert_called_with(tm, view=HUB_VIEW_SEARCH)
        written = windows.boss.child_monitor.needs_write.call_args.args[1]
        self.assertIn(b'"view":"search"', written)

        # 2. Pressing `alt+.` (`view="activity"`) switches live from `search` to `activity`!
        bridge.toggle_hub(toggle=True, view=HUB_VIEW_ACTIVITY)
        hub.hide_in_os_window.assert_not_called()
        hub.show_in_tm.assert_called_with(tm, view=HUB_VIEW_ACTIVITY)
        written = windows.boss.child_monitor.needs_write.call_args.args[1]
        self.assertIn(b'"view":"activity"', written)

        # 3. Pressing `alt+.` again while already in `activity` hides the float.
        bridge.toggle_hub(toggle=True, view=HUB_VIEW_ACTIVITY)
        hub.hide_in_os_window.assert_called_once_with(5)

    def test_hub_create_with_open_flag_hides_float_and_chains_open_session(
        self,
    ) -> None:
        from herdr.hub_bridge import HubBridge

        windows, hub, client, sessions = Mock(), Mock(), Mock(), Mock()
        windows.boss.window_id_map = {99: SimpleNamespace(id=99, os_window_id=7)}
        windows.boss.child_monitor.needs_write.return_value = True

        bridge = HubBridge(
            windows,
            hub,
            client,
            sessions,
            on_bar_dirty=Mock(),
            has_live_bars=lambda: False,
            is_shutting_down=lambda: False,
        )
        bridge.sync_kitty_state = Mock()  # type: ignore[method-assign]

        captured_on_done: list[Any] = []

        def fake_create(key: SessionKey, *, on_done: Any, on_error: Any) -> None:
            self.assertEqual(key, SessionKey("vps", "gpu-run"))
            captured_on_done.append(on_done)

        sessions.create_session_async.side_effect = fake_create

        handled = bridge._start_async_hub_mutation(
            99,
            12,
            {"action": "create", "session": "vps:gpu-run", "open": True},
        )
        self.assertTrue(handled)
        hub.hide_all_floats.assert_called_once()
        sessions.create_session_async.assert_called_once()
        sessions.open_session_async.assert_not_called()

        # Once creation succeeds, Boss chains open_session_async for the new session.
        captured_on_done[0]("vps/t1")
        sessions.open_session_async.assert_called_once()
        self.assertEqual(
            sessions.open_session_async.call_args.args[0],
            SessionKey("vps", "gpu-run"),
        )

    def test_peek_overlays_visible_hub_and_restores_float_spec_on_close(self) -> None:
        from herdr.common import USER_VAR_HC_HUB, USER_VAR_HC_PEEK
        from herdr.engine import HerdrEngine
        from herdr.hub.manager import (
            HubWindowManager,
            _float_spec,
            _palette_float_spec,
            _peek_float_spec,
        )
        from herdr.windows import WindowRegistry

        full_spec = _float_spec(7)
        palette_spec = _palette_float_spec(7)
        peek_spec = _peek_float_spec(7)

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
            set_float_hidden=Mock(return_value=True),
        )
        hub_win = SimpleNamespace(
            id=51,
            os_window_id=7,
            user_vars={USER_VAR_HC_HUB: "1"},
            tabref=lambda: tab,
        )
        hub_grp = FakeGroup([hub_win], FakeSpec(full_spec, hidden=False))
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
            set_active_window=Mock(),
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
            self.assertTrue(getattr(peek_win, "is_kitty_popup", False))
            tab.set_float_hidden.assert_not_called()
            self.assertIn(
                "--type=overlay", fake_launch.parse_launch_args.call_args.args[0]
            )
            self.assertIs(
                fake_launch.launch.call_args.kwargs["overlay_target"], hub_win
            )
            self.assertEqual(tab.set_float_spec.call_args.args[1].raw, peek_spec)

            # Closing Peek overlay restores Hub's full _float_spec(7) when view is `sessions`.
            engine = HerdrEngine.__new__(HerdrEngine)
            engine.hub = hub
            engine.on_close(peek_win, {})
            restored = tab.set_float_spec.call_args.args[1]
            self.assertEqual(restored.raw, full_spec)
            self.assertFalse(restored.hidden)

            # Opening & closing Peek from compact `search` or `activity` restores _palette_float_spec(7)!
            for compact_view in ("search", "activity"):
                hub.show_in_tm(tm, view=compact_view)
                hub_grp.floating = FakeSpec(peek_spec, hidden=False)
                tab.set_float_spec.reset_mock()
                engine.on_close(peek_win, {})
                restored_compact = tab.set_float_spec.call_args.args[1]
                self.assertEqual(restored_compact.raw, palette_spec)
                self.assertFalse(restored_compact.hidden)

            hub.show_in_tm(tm, view="sessions")

            # Hiding Hub while a Peek overlay is mounted closes the Peek overlay and restores _float_spec(7).
            hub_grp.append(peek_win)
            hub_grp.floating = FakeSpec(peek_spec, hidden=False)
            tab.set_float_spec.reset_mock()
            tab.set_float_hidden.reset_mock()
            self.assertTrue(hub.hide_in_os_window(7))
            boss.mark_window_for_close.assert_called_once_with(peek_win)
            self.assertEqual(tab.set_float_spec.call_args.args[1].raw, full_spec)
            tab.set_float_hidden.assert_called_once_with(hub_win, True)
            hub_grp.remove(peek_win)

            # If Hub was hidden before Peek finished closing, restore preserves hidden=True.
            hub_grp.floating = FakeSpec(peek_spec, hidden=True)
            engine.on_close(peek_win, {})
            restored_hidden = tab.set_float_spec.call_args.args[1]
            self.assertEqual(restored_hidden.raw, full_spec)
            self.assertTrue(restored_hidden.hidden)

            # Forgetting an OS window prunes its stored Hub view state back to default `sessions`.
            hub.show_in_tm(tm, view="search")
            self.assertEqual(hub.view_for_os_window(7), "search")
            registry = WindowRegistry(boss, hub, Mock())
            registry.note_last_session_os_window(7)
            registry.forget_os_window(7)
            self.assertIsNone(registry.last_session_os_wid)
            self.assertEqual(hub.view_for_os_window(7), "sessions")

    def test_floats_follow_outer_background_opacity_with_native_chrome_and_no_shadow(
        self,
    ) -> None:
        import importlib

        from herdr.common import (
            USER_VAR_HC_HUB,
            USER_VAR_HC_PEEK,
            USER_VAR_HC_REMOTE_FILE,
            USER_VAR_HC_TOAST,
            USER_VAR_HC_TRANSFER,
        )
        from herdr.hub.manager import (
            HubWindowManager,
            _float_spec,
            _palette_float_spec,
            _peek_float_spec,
            _toast_float_spec,
            compute_remote_file_float_spec,
            compute_transfer_float_spec,
            effective_bg_opacity,
        )

        os_opacity = {7: 0.8}
        fake_fdt = SimpleNamespace(
            background_opacity_of=lambda os_wid: os_opacity.get(int(os_wid)),
            get_options=lambda: SimpleNamespace(background_opacity=1.0),
        )

        next_wid = 200
        launched_args: list[list[str]] = []

        def _parse_launch_args(args: list[str]) -> tuple[list[str], list[str]]:
            launched_args.append(list(args))
            return args, []

        def _fake_launch(*_a: Any, **_kw: Any) -> Any:
            nonlocal next_wid
            next_wid += 1
            args = _a[1]
            uv: dict[str, str] = {}
            for item in args:
                if item.startswith("--var="):
                    k, _, v = item[len("--var=") :].partition("=")
                    uv[k] = v
            return SimpleNamespace(
                id=next_wid,
                os_window_id=7,
                destroyed=False,
                user_vars=uv,
                effective_border=None,
                tabref=lambda: tab,
            )

        class FakeGroup(list):
            def __init__(self, wins: list[Any], *, opacity: float = 0.8) -> None:
                super().__init__(wins)
                self.floating = SimpleNamespace(
                    hidden=False,
                    border_color=0x45475A,
                    opacity=opacity,
                    _replace=lambda **kw: SimpleNamespace(
                        hidden=kw.get("hidden", False),
                        border_color=kw.get("border_color", 0x45475A),
                        opacity=kw.get("opacity", opacity),
                    ),
                )

        tab_floats: list[Any] = []
        tab = SimpleNamespace(
            relayout=Mock(),
            set_float_spec=Mock(return_value=True),
            set_float_hidden=Mock(),
            windows=SimpleNamespace(
                float_for_window_id=lambda wid: next(
                    (
                        g
                        for g in (tm.os_window_floats + tab_floats)
                        if any(w.id == wid for w in g)
                    ),
                    None,
                ),
                iter_all_floats=lambda: list(tab_floats),
            ),
        )
        target_win = SimpleNamespace(
            id=10,
            os_window_id=7,
            destroyed=False,
            tabref=lambda: tab,
            screen=SimpleNamespace(
                columns=100, lines=30, cursor=SimpleNamespace(x=2, y=2)
            ),
        )
        tm = SimpleNamespace(
            os_window_id=7,
            tabs=[tab],
            active_tab=tab,
            active_window=target_win,
            os_window_docks=[],
            os_window_floats=[],
            sync_os_window_docks=Mock(),
        )
        boss = SimpleNamespace(
            os_window_map={7: tm},
            all_tab_managers=[tm],
            focus_os_window=Mock(),
            set_active_window=Mock(),
        )
        hub = HubWindowManager(boss)
        fake_launch = SimpleNamespace(
            parse_launch_args=Mock(side_effect=_parse_launch_args),
            launch=Mock(side_effect=_fake_launch),
        )
        fake_types = SimpleNamespace(
            parse_float_spec=lambda raw: SimpleNamespace(
                raw=raw,
                hidden=False,
                opacity=0.8,
                _replace=lambda **kw: SimpleNamespace(raw=raw, **kw),
            )
        )
        real_import = importlib.import_module

        def _fake_import(name: str, package: str | None = None) -> Any:
            if name == "kitty.launch":
                return fake_launch
            if name == "kitty.types":
                return fake_types
            return real_import(name, package)

        with (
            patch("herdr.hub.manager.kitty_fdt", return_value=fake_fdt),
            patch("herdr.hub.manager.find_ui_binary", return_value="kitty-herdr"),
            patch("herdr.hub.manager.find_hc_binary", return_value="hc"),
            patch(
                "herdr.hub.manager.importlib.import_module", side_effect=_fake_import
            ),
        ):
            self.assertAlmostEqual(effective_bg_opacity(7), 0.8)
            for spec in (
                _float_spec(7),
                _palette_float_spec(7),
                _peek_float_spec(7),
                _toast_float_spec(7),
                compute_transfer_float_spec(target_win),
                compute_remote_file_float_spec(target_win),
            ):
                self.assertIn("opacity=0.8 ", spec)
                self.assertIn("shadow=none", spec)

            self.assertIn("border-radius=8pt", _float_spec(7))
            self.assertIn("border-radius=8pt", _palette_float_spec(7))
            for card_spec in (
                _toast_float_spec(7),
                compute_transfer_float_spec(target_win),
                compute_remote_file_float_spec(target_win),
            ):
                self.assertIn("border-style=solid", card_spec)
                self.assertIn("border-width=1pt", card_spec)
                self.assertIn("border-radius=10pt", card_spec)

            toast_win = hub.ensure_toast_in_tm(tm)
            hub_win, _ = hub.show_in_tm(tm, view="sessions")
            transfer_win = hub.open_transfer_float_for_window(target_win, 1)
            rf_win = hub.open_remote_file_float_for_window(target_win, 2)

            # Hub preserves default outer padding; Toast, Transfer, and Remote-file set #181825 + native padding.
            hub_launch_args = launched_args[1]
            self.assertFalse(any(a.startswith("--spacing=") for a in hub_launch_args))
            for card_args in (launched_args[0], launched_args[2], launched_args[3]):
                self.assertIn("--color=background=#181825", card_args)
                self.assertIn("--spacing=margin=0", card_args)

            bar_win = hub.ensure_bar_in_tm(tm)
            self.assertIsNotNone(bar_win)
            self.assertIn("--color=background=#11111b", launched_args[4])

            for ui_win in (toast_win, hub_win, transfer_win, rf_win):
                self.assertTrue(getattr(ui_win, "is_kitty_popup", False))
            self.assertIn(USER_VAR_HC_TOAST, toast_win.user_vars)
            self.assertIn(USER_VAR_HC_HUB, hub_win.user_vars)
            self.assertIn(USER_VAR_HC_TRANSFER, transfer_win.user_vars)
            self.assertIn(USER_VAR_HC_REMOTE_FILE, rf_win.user_vars)

            tm.os_window_floats = [FakeGroup([hub_win]), FakeGroup([toast_win])]
            tab_floats.extend([FakeGroup([transfer_win]), FakeGroup([rf_win])])

            # No redundant set_float_spec when opacity is unchanged (0.8).
            hub.sync_visible_floats_bg_opacity(tm)
            tab.set_float_spec.assert_not_called()

            # Switch OS window 7 to non-transparent (1.0) -> all visible floats sync FloatSpec.opacity to 1.0!
            os_opacity[7] = 1.0
            for spec in (
                _float_spec(7),
                _palette_float_spec(7),
                _peek_float_spec(7),
                _toast_float_spec(7),
                compute_transfer_float_spec(target_win),
                compute_remote_file_float_spec(target_win),
            ):
                self.assertIn("opacity=1 ", spec)

            hub.sync_visible_floats_bg_opacity(tm)
            synced_wids = {c.args[0].id for c in tab.set_float_spec.call_args_list}
            self.assertEqual(
                synced_wids,
                {hub_win.id, toast_win.id, transfer_win.id, rf_win.id},
            )
            for call in tab.set_float_spec.call_args_list:
                self.assertAlmostEqual(call.args[1].opacity, 1.0)
                self.assertEqual(call.args[1].border_color, 0x45475A)

            # Opening Peek at 1.0 sets opacity=1 on hub_win.
            peek_win = hub.open_peek_in_tm(tm, "t1")
            self.assertIn(USER_VAR_HC_PEEK, peek_win.user_vars)
            self.assertIn("opacity=1 ", tab.set_float_spec.call_args.args[1].raw)


def bar_window(wid: int, title: str, record: Any = None) -> Any:
    return SimpleNamespace(
        id=wid,
        title=title,
        program_status=SimpleNamespace(
            most_urgent=Mock(return_value=record),
            rank=lambda _: (3, wid),
            app_for=lambda r: r.app,
        ),
        progress=SimpleNamespace(state=SimpleNamespace(name="unset"), percent=0),
    )


class BarGroup(list[Any]):
    def __init__(self, gid: int, *windows: Any) -> None:
        super().__init__(windows)
        self.id = gid
        self.needs_attention = False


def bar_tab(tab_id: int, *groups: BarGroup) -> Any:
    return SimpleNamespace(
        id=tab_id,
        name="",
        last_focused_window_with_progress_id=0,
        windows=SimpleNamespace(
            active_main_window=groups[0][0],
            iter_all_layoutable_groups=lambda: iter(groups),
        ),
        current_layout=SimpleNamespace(name="splits", layout_state=Mock()),
    )


class BarSplitAndToastTests(unittest.TestCase):
    def test_bar_uses_layout_groups_and_inherited_program_status(self) -> None:
        from herdr.bar.bridge import BarBridge

        windows = Mock()
        windows.hc_id.return_value = None
        windows.cached_cwd.return_value = ""
        bridge = BarBridge(
            windows, Mock(), Mock(), toggle_hub=Mock(), is_shutting_down=lambda: False
        )
        record = SimpleNamespace(
            state=SimpleNamespace(value="blocked"), progress=0, title="Approve", app=""
        )
        active = bar_window(1, "shell", record)
        active.program_status.app_for = lambda _: "claude"
        group = BarGroup(10, active, bar_window(2, "overlay"))
        single = bar_tab(1, group)
        payload = bridge._tab_payload(single, True)
        self.assertEqual(payload["group_ids"], [10])
        self.assertNotIn("active_group_id", payload)
        self.assertNotIn("panes", payload)
        single.current_layout.layout_state.assert_not_called()
        active.program_status.most_urgent.assert_called_once()
        self.assertEqual(payload["app"], "claude")
        self.assertEqual(payload["osc_title"], "Approve")
        self.assertEqual(payload["progress"], 0)

        other = BarGroup(20, bar_window(3, "build", record))
        other.needs_attention = True
        multi = bar_tab(2, group, other)
        multi.current_layout.layout_state.return_value = {
            "pairs": {"horizontal": False, "bias": 0.65, "one": 10, "two": 20}
        }
        payload = bridge._tab_payload(multi, False)
        self.assertEqual(payload["group_ids"], [10, 20])
        self.assertEqual(payload["active_group_id"], 10)
        self.assertEqual(
            payload["panes"],
            [{"app": "claude", "title": "shell"}, {"title": "build"}],
        )
        self.assertEqual(payload["splits"], {"h": False, "one": 10, "two": 20})
        self.assertTrue(payload["needs_attention"])
        self.assertEqual(payload["status_count"], 2)
        self.assertEqual(payload["status"], "blocked")

        # Switching focus to the second group updates active_group_id and brings its pane to front.
        multi.windows.active_main_group = other
        multi.windows.active_main_window = other[0]
        payload = bridge._tab_payload(multi, True)
        self.assertEqual(payload["active_group_id"], 20)
        self.assertEqual(
            payload["panes"],
            [{"title": "build"}, {"app": "claude", "title": "shell"}],
        )

    def test_move_tab_preserves_focus_without_recording_a_tab_switch(self) -> None:
        from herdr.bar.bridge import BarBridge

        bridge = BarBridge(
            Mock(), Mock(), Mock(), toggle_hub=Mock(), is_shutting_down=lambda: False
        )
        tabs = [SimpleNamespace(id=i) for i in (1, 2, 3)]
        tm = Mock(tabs=tabs, active_tab=tabs[0])
        tm.tab_for_id.side_effect = lambda tid: next(
            (t for t in tabs if t.id == tid), None
        )

        def swap(i: int, j: int) -> None:
            tabs[i], tabs[j] = tabs[j], tabs[i]

        tm.swap_tabs.side_effect = swap
        with patch.object(bridge, "push_for_tm") as push:
            bridge._move_tab(tm, 1, 2)
            self.assertEqual([t.id for t in tabs], [2, 3, 1])
            tm.set_active_tab.assert_not_called()
            tm._set_active_tab.assert_called_once_with(2, store_in_history=False)
            tm.mark_tab_bar_dirty.assert_called_once()
            push.assert_called_once_with(tm)
            push.reset_mock()
            bridge._move_tab(tm, 99, 0)
            push.assert_called_once_with(tm)

    def test_bar_progress_fallback_prefers_last_focused_pane_in_tab(self) -> None:
        from herdr.bar.bridge import _Pane, _tab_status

        first = bar_window(1, "build")
        first.progress.state.name = "indeterminate"
        second = bar_window(2, "download")
        second.progress.state.name = "paused"
        second.progress.percent = 65
        panes = [_Pane.capture(w) for w in (first, second)]
        self.assertEqual(_tab_status(panes, 2), ("blocked", 1, 65))
        self.assertEqual(_tab_status(panes, 99), ("working", 1, None))

    def test_toast_payload_includes_duration_ms(self) -> None:
        from herdr.toast import (
            _TOAST_BORDER_BLOCKED,
            _TOAST_BORDER_DONE,
            _TOAST_BORDER_HOVER,
            ToastController,
        )

        windows, hub = Mock(), Mock()
        tm = SimpleNamespace(os_window_id=1)
        toast_win = SimpleNamespace(id=77, os_window_id=1)
        windows.find_window_by_hc_id.return_value = None
        windows.boss.os_window_map = {1: tm}
        windows.find_last_session_tm.return_value = tm
        windows.boss.child_monitor.needs_write.return_value = True
        hub.show_toast_in_tm.return_value = toast_win

        ctrl = ToastController(
            windows,
            hub,
            jump_to_attention=Mock(),
            is_shutting_down=lambda: False,
        )
        ctrl._ready_wids.add(77)

        with (
            patch("herdr.toast.schedule_kitty_timer", return_value=1) as sched_mock,
            patch("herdr.toast.cancel_kitty_timer") as cancel_mock,
        ):
            ctrl.on_attention({"addr": "t1", "state": "blocked", "unseen_count": 3})
            sent_blocked = windows.boss.child_monitor.needs_write.call_args.args[1]
            self.assertIn(b'"duration_ms":10000', sent_blocked)
            self.assertIn(b'"extra_count":2', sent_blocked)
            hub.set_toast_border_color.assert_called_with(
                toast_win, _TOAST_BORDER_BLOCKED
            )

            ctrl.on_attention({"addr": "t2", "state": "done", "unseen_count": 1})
            sent_done = windows.boss.child_monitor.needs_write.call_args.args[1]
            self.assertIn(b'"duration_ms":6000', sent_done)
            hub.set_toast_border_color.assert_called_with(toast_win, _TOAST_BORDER_DONE)

            # Hovering pauses Python's auto-hide timer and tints border cyan; leaving restores state border and rearms.
            cancel_mock.reset_mock()
            sched_mock.reset_mock()
            ctrl.handle_osc(toast_win, {"action": "toast_hover", "hovered": True})
            cancel_mock.assert_called_once_with(1)
            self.assertIsNone(ctrl._hide_timer)
            hub.set_toast_border_color.assert_called_with(
                toast_win, _TOAST_BORDER_HOVER
            )

            ctrl.handle_osc(
                toast_win,
                {"action": "toast_hover", "hovered": False, "remaining_ms": 2400},
            )
            self.assertEqual(sched_mock.call_args.args[0], 2.4)
            hub.set_toast_border_color.assert_called_with(toast_win, _TOAST_BORDER_DONE)

    def test_bar_payload_resolves_tab_app_from_osc_and_daemon_pane_meta(self) -> None:
        from herdr.bar.bridge import BarBridge

        win_osc = bar_window(
            1,
            "fix bug",
            SimpleNamespace(
                state=SimpleNamespace(value="working"),
                app="claude",
                title="",
                progress=None,
            ),
        )
        win_hc = bar_window(2, "main.rs")
        win_plain = bar_window(3, "nvim foo.rs")
        t1 = bar_tab(11, BarGroup(1, win_osc))
        t2 = bar_tab(12, BarGroup(2, win_hc))
        t3 = bar_tab(13, BarGroup(3, win_plain))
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
        windows.cached_cwd.side_effect = lambda w: (
            "/home/u/local" if w is win_plain else ""
        )
        t3.name = "pinned-ops"
        bridge.on_daemon_bar_meta(
            (0, 0, 0, 0),
            {"t2": ("nvim src/main.rs", "Fix push", "/srv/remote/repo")},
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

        local_win = bar_window(1, "fish")
        remote_win = bar_window(2, "fish")
        t_local = bar_tab(1, BarGroup(1, local_win))
        t_remote = bar_tab(2, BarGroup(2, remote_win))
        tm = SimpleNamespace(
            os_window_id=1, tabs=[t_local, t_remote], active_tab=t_local
        )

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
        bridge.on_daemon_bar_meta(
            (0, 0, 0, 0),
            {
                "t1": ("fish", "", "/home/u/stale-hc"),
                "vps/t2": ("fish", "", "/srv/remote/api"),
            },
        )
        payload = bridge.build_payload_for_tm(tm)
        self.assertEqual(
            [t.get("cwd", "") for t in payload["tabs"]],
            ["/home/u/fresh-local", "/srv/remote/api"],
        )

    def test_event_subscriber_pushes_atomic_bar_meta_once_per_snapshot(
        self,
    ) -> None:
        from herdr.bar.bridge import BarBridge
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

        win = bar_window(1, "shell")
        tab = bar_tab(11, BarGroup(1, win))
        tm = SimpleNamespace(os_window_id=1, tabs=[tab], active_tab=tab)
        bar_win = SimpleNamespace(id=300, os_window_id=1)

        windows, hub, sessions = Mock(), Mock(), Mock()
        windows.boss.os_window_map = {1: tm}
        windows.boss.all_tab_managers = [tm]
        windows.boss.child_monitor.needs_write.return_value = True
        windows.tm_session_key.return_value = SessionKey(None, "dev")
        windows.hc_id.return_value = "t1"
        windows.cached_cwd.return_value = ""
        hub.find_bar_in_tm.return_value = bar_win
        hub.find_float_in_tm.return_value = None

        bar_bridge = BarBridge(
            windows,
            hub,
            sessions,
            toggle_hub=Mock(),
            is_shutting_down=lambda: False,
        )
        bar_bridge._ready_wids.add(300)

        on_snap = Mock()
        sub = HcEventSubscriber(
            Mock(),
            on_hub_snapshot=on_snap,
            on_bar_meta=bar_bridge.on_daemon_bar_meta,
        )
        sub.handle_message(msg)

        # Single atomic Top Bar DCS write containing both updated counts and pane_meta!
        self.assertEqual(windows.boss.child_monitor.needs_write.call_count, 1)
        written_dcs = windows.boss.child_monitor.needs_write.call_args.args[1]
        self.assertIn(b'"blocked":1', written_dcs)
        self.assertIn(b'"working":2', written_dcs)
        self.assertIn(b'"app":"codex"', written_dcs)
        self.assertIn(b'"osc_title":"Approve push"', written_dcs)
        on_snap.assert_called_once_with('{"entries":[]}', False, None, None)

    def test_engine_on_focus_change_clears_done_on_blur_and_visible_splits(
        self,
    ) -> None:
        from enum import Enum

        from herdr.engine import HerdrEngine

        class FakeState(Enum):
            working = "working"
            done = "done"
            error = "error"

        class FakeProgramStatus:
            def __init__(self, records: list[Any]) -> None:
                self.records = list(records)

            def remove(self, predicate: Any) -> bool:
                kept = [r for r in self.records if not predicate(r)]
                changed = len(kept) != len(self.records)
                self.records = kept
                return changed

        def mk_win(
            wid: int,
            states: list[FakeState],
            *,
            visible: bool = True,
            focused: bool = False,
        ) -> SimpleNamespace:
            return SimpleNamespace(
                id=wid,
                os_window_id=7,
                is_focused=focused,
                is_visible_in_layout=visible,
                program_status=FakeProgramStatus(
                    [SimpleNamespace(state=s) for s in states]
                ),
                program_status_changed=Mock(),
                tabref=lambda: tab,
            )

        w_active = mk_win(
            1, [FakeState.done, FakeState.working], visible=True, focused=False
        )
        w_sib = mk_win(2, [FakeState.done], visible=True, focused=False)
        w_hidden = mk_win(3, [FakeState.done], visible=False, focused=False)
        tab = [w_active, w_sib, w_hidden]
        tm = SimpleNamespace(os_window_id=7, active_window=w_active)

        engine = HerdrEngine.__new__(HerdrEngine)
        engine.hub = Mock()
        engine.hub.is_bar_window.return_value = False
        engine.hub.is_toast_window.return_value = False
        engine.hub.is_transfer_window.return_value = False
        engine.hub.is_remote_file_window.return_value = False
        engine.hub.is_peek_window.return_value = False
        engine.hub.is_hub_window.return_value = False
        engine.hub.is_float_window.return_value = False
        engine.hub_host = Mock(is_keeping_open=False)
        engine.hub_host.restore_pinned.return_value = False
        engine.windows = Mock()
        engine.windows.window_tm.return_value = tm
        engine.windows.tm_session_key.return_value = SessionKey(None, "dev")
        engine.windows.ensure_bound.return_value = (SessionKey(None, "dev"), "t1")
        hc_ids = {1: "t1", 2: "t2", 3: "t3"}
        engine.windows.hc_id.side_effect = lambda w: hc_ids.get(w.id)
        engine.client = Mock()
        engine._toast = Mock()
        engine._bar_bridge = Mock()

        # 1. Blur (leaving a tab where `done` arrived while focused) clears `done` on visible
        #    panes without touching `working` or hidden stacked panes.
        engine.on_focus_change(w_active, {"focused": False})
        self.assertEqual(
            [r.state for r in w_active.program_status.records], [FakeState.working]
        )
        self.assertEqual(w_sib.program_status.records, [])
        self.assertEqual(
            [r.state for r in w_hidden.program_status.records], [FakeState.done]
        )
        w_active.program_status_changed.assert_called_once()
        w_sib.program_status_changed.assert_called_once()
        w_hidden.program_status_changed.assert_not_called()
        self.assertEqual(
            [c.args[0] for c in engine.client.mark_seen.call_args_list], ["t1", "t2"]
        )
        self.assertEqual(
            [c.args[0] for c in engine._toast.hide_if_addr.call_args_list], ["t1", "t2"]
        )
        engine._bar_bridge.schedule_push.assert_called_once_with(tm)

        # Repeating blur with no remaining `done` records is a clean no-op.
        engine.client.mark_seen.reset_mock()
        engine._toast.hide_if_addr.reset_mock()
        engine._bar_bridge.schedule_push.reset_mock()
        engine.on_focus_change(w_active, {"focused": False})
        engine.client.mark_seen.assert_not_called()
        engine._bar_bridge.schedule_push.assert_not_called()

        # 2. Focusing a split tab clears `done` on both active pane and visible split sibling
        #    (preserving `error` and skipping hidden stacked panes).
        w_active.is_focused = True
        w_active.program_status = FakeProgramStatus(
            [
                SimpleNamespace(state=FakeState.done),
                SimpleNamespace(state=FakeState.error),
            ]
        )
        w_active.program_status_changed.reset_mock()
        w_sib.program_status = FakeProgramStatus(
            [SimpleNamespace(state=FakeState.done)]
        )
        w_sib.program_status_changed.reset_mock()

        engine.on_focus_change(w_active, {"focused": True})
        self.assertEqual(
            [r.state for r in w_active.program_status.records], [FakeState.error]
        )
        self.assertEqual(w_sib.program_status.records, [])
        self.assertEqual(
            [r.state for r in w_hidden.program_status.records], [FakeState.done]
        )
        w_active.program_status_changed.assert_called_once()
        w_sib.program_status_changed.assert_called_once()
        w_hidden.program_status_changed.assert_not_called()
        self.assertEqual(
            [c.args[0] for c in engine.client.mark_seen.call_args_list], ["t1", "t2"]
        )
        self.assertEqual(
            [c.args[0] for c in engine._toast.hide_if_addr.call_args_list], ["t1", "t2"]
        )
        engine._bar_bridge.schedule_push.assert_called_once_with(tm)


class RemoteFileControllerTests(unittest.TestCase):
    def test_remote_file_float_spec_anchors_at_click_and_flips_near_bottom(self) -> None:
        from herdr.hub.manager import compute_remote_file_float_spec

        win = SimpleNamespace(
            screen=SimpleNamespace(columns=100, lines=30, cursor=SimpleNamespace(x=2, y=2))
        )
        mid = compute_remote_file_float_spec(win, anchor_cell=(15, 10))
        self.assertIn("size=52x3", mid)
        self.assertIn("offset=15,11", mid)
        self.assertIn("focusable=yes", mid)
        self.assertIn("border-radius=10pt", mid)
        self.assertIn("shadow=none", mid)

        bottom = compute_remote_file_float_spec(win, anchor_cell=(80, 28))
        self.assertIn("size=52x3", bottom)
        # Flips above click (28 - 3 = 25) and clamps x to 100 - 52 = 48.
        self.assertIn("offset=48,25", bottom)

    def test_click_flow_file_open_folder_save_cancel_and_focus_dismiss(self) -> None:
        import os
        import tempfile

        from herdr.remote_file import RemoteFileController

        with tempfile.TemporaryDirectory() as td:
            prev_xdg = os.environ.get("XDG_CACHE_HOME")
            os.environ["XDG_CACHE_HOME"] = td
            try:
                written: list[tuple[int, bytes]] = []
                opened_urls: list[str] = []
                atexit_rmtrees: list[str] = []
                timers: list[tuple[float, Any]] = []

                target_win = SimpleNamespace(
                    id=50,
                    os_window_id=1,
                    destroyed=False,
                    current_mouse_position=lambda: {"cell_x": 12, "cell_y": 8},
                    screen=SimpleNamespace(
                        columns=100, lines=30, cursor=SimpleNamespace(x=0, y=0)
                    ),
                )
                prompt_win = SimpleNamespace(id=501, destroyed=False, user_vars={})
                progress_win = SimpleNamespace(id=601, destroyed=False, user_vars={})
                boss = SimpleNamespace(
                    window_id_map={50: target_win, 501: prompt_win, 601: progress_win},
                    child_monitor=SimpleNamespace(
                        needs_write=lambda wid, data: (written.append((wid, data)), True)[1]
                    ),
                    set_active_window=Mock(),
                    show_error=Mock(),
                    open_url=opened_urls.append,
                    atexit=SimpleNamespace(rmtree=atexit_rmtrees.append),
                )
                windows = Mock()
                windows.boss = boss
                windows.ensure_bound.return_value = (SessionKey("vps", "work"), "vps/t1")
                windows.resolve_cwd.return_value = "/srv/work"

                hub = Mock()
                hub.open_remote_file_float_for_window.return_value = prompt_win
                hub.open_transfer_float_for_window.return_value = progress_win
                hub.remote_file_req_id.return_value = None
                hub.transfer_req_id.return_value = None

                stat_cbs: dict[str, Any] = {}
                get_cbs: dict[str, Any] = {}
                client = Mock()
                client.transport = Mock()
                client.lookup_machine.return_value = {
                    "name": "vps",
                    "target": "alice@vps.lan",
                    "host": "vps.lan",
                    "via": False,
                    "network": False,
                }

                def _stat_async(machine, path, *, on_reply=None, on_error=None, **_kw):
                    stat_cbs.clear()
                    stat_cbs.update(
                        machine=machine, path=path, on_reply=on_reply, on_error=on_error
                    )
                    return 700

                def _get_async(
                    machine,
                    path,
                    *,
                    dest="",
                    open_temp=False,
                    expected_kind=None,
                    expected_size=None,
                    on_reply=None,
                    on_error=None,
                    **_kw,
                ):
                    get_cbs.clear()
                    get_cbs.update(
                        machine=machine,
                        path=path,
                        dest=dest,
                        open_temp=open_temp,
                        expected_kind=expected_kind,
                        expected_size=expected_size,
                        on_reply=on_reply,
                        on_error=on_error,
                    )
                    return 800

                client.stat_remote_async.side_effect = _stat_async
                client.get_file_async.side_effect = _get_async

                ctrl = RemoteFileController(windows, hub, client)

                def _sched(delay, cb):
                    timers.append((delay, cb))
                    return len(timers)

                with (
                    patch(
                        "herdr.transfer_float.schedule_kitty_timer", side_effect=_sched
                    ),
                    patch("herdr.transfer_float.cancel_kitty_timer"),
                ):
                    # 1. Click relative file URL -> opens prompt float at click cell (12, 8) + probes.
                    handled = ctrl.handle_open_url(
                        boss, target_win, "file://vps.lan/srv/work/report.pdf", 1
                    )
                    self.assertTrue(handled)
                    hub.open_remote_file_float_for_window.assert_called_once_with(
                        target_win, 1, anchor_cell=(12, 8)
                    )
                    self.assertEqual(stat_cbs["machine"], "vps")
                    self.assertEqual(stat_cbs["path"], "/srv/work/report.pdf")

                    # Float becomes ready & stat arrives -> DCS pushed with probed file metadata (no hostname).
                    ctrl.handle_remote_file_osc(
                        prompt_win, {"action": "remote_file_ready"}
                    )
                    stat_cbs["on_reply"](
                        {
                            "kind": "file",
                            "size": 5000,
                            "route": "ssh",
                            "can_download": True,
                            "refusal": "",
                        }
                    )
                    prompt_writes = [data for wid, data in written if wid == 501]
                    self.assertTrue(any(b'"kind":"file"' in data for data in prompt_writes))
                    self.assertTrue(all(b'"hostname"' not in data for data in prompt_writes))

                    # Choosing Open closes prompt, restores focus, starts get_file(open_temp=True).
                    ctrl.handle_remote_file_osc(
                        prompt_win, {"action": "remote_file_open", "req_id": 1}
                    )
                    hub.close_pane_float.assert_called_once_with(prompt_win)
                    boss.set_active_window.assert_called_with(
                        50, switch_os_window_if_needed=False
                    )
                    self.assertTrue(get_cbs["open_temp"])
                    # Small Open (<= 1 MiB) stays quiet under 500ms.
                    hub.open_transfer_float_for_window.assert_not_called()

                    # Completion opens local file & registers temp dir cleanup.
                    with patch("herdr.remote_file.open_local_file") as open_mock:
                        get_cbs["on_reply"](
                            {
                                "path": "/tmp/kitty-herdr-open-abc/report.pdf",
                                "temp_dir": "/tmp/kitty-herdr-open-abc",
                                "kind": "file",
                                "bytes": 5000,
                                "route": "ssh",
                            }
                        )
                        open_mock.assert_called_once_with(
                            boss,
                            "/tmp/kitty-herdr-open-abc/report.pdf",
                            temp_dir="/tmp/kitty-herdr-open-abc",
                        )

                    # 2. Click folder -> Save opens transfer float immediately at click cell & settles done.
                    hub.reset_mock()
                    written.clear()
                    timers.clear()
                    ctrl.handle_open_url(
                        boss, target_win, "file://vps.lan/srv/work/logs", 1
                    )
                    ctrl.handle_remote_file_osc(
                        prompt_win, {"action": "remote_file_ready"}
                    )
                    stat_cbs["on_reply"](
                        {
                            "kind": "dir",
                            "size": 0,
                            "route": "ssh",
                            "can_download": True,
                            "refusal": "",
                        }
                    )
                    save_dest = os.path.join(td, "logs")
                    ctrl.handle_remote_file_osc(
                        prompt_win,
                        {"action": "remote_file_save", "req_id": 2, "dest": save_dest},
                    )
                    self.assertFalse(get_cbs["open_temp"])
                    self.assertEqual(get_cbs["dest"], save_dest)
                    hub.open_transfer_float_for_window.assert_called_once_with(
                        target_win, 800, anchor_cell=(12, 8)
                    )
                    ctrl.transfers.handle_transfer_osc(
                        progress_win, {"action": "transfer_ready"}
                    )
                    get_cbs["on_reply"](
                        {
                            "path": save_dest,
                            "temp_dir": None,
                            "kind": "dir",
                            "bytes": 4096,
                            "route": "ssh",
                        }
                    )
                    progress_writes = [data for wid, data in written if wid == 601]
                    self.assertTrue(
                        any(b'"phase":"done"' in data for data in progress_writes)
                    )
                    self.assertTrue(
                        all(b'"duration_ms"' not in data for data in progress_writes)
                    )
                    # Firing auto-close timer closes progress float cleanly.
                    self.assertTrue(timers)
                    timers[-1][1]()
                    hub.close_pane_float.assert_called_with(progress_win)

                    # 3. Focus loss after initial focus auto-closes prompt and cancels pending probe.
                    hub.reset_mock()
                    client.transport.cancel.reset_mock()
                    ctrl.handle_open_url(
                        boss, target_win, "file://vps.lan/srv/work/slow.bin", 1
                    )
                    ctrl.on_remote_file_focus_change(prompt_win, False)
                    hub.close_pane_float.assert_not_called()
                    ctrl.on_remote_file_focus_change(prompt_win, True)
                    ctrl.on_remote_file_focus_change(prompt_win, False)
                    hub.close_pane_float.assert_called_once_with(prompt_win)
                    client.transport.cancel.assert_called_once_with(700)
            finally:
                if prev_xdg is None:
                    os.environ.pop("XDG_CACHE_HOME", None)
                else:
                    os.environ["XDG_CACHE_HOME"] = prev_xdg

    def test_remote_file_prompt_survives_os_window_blur_and_closes_on_hub_or_jump(
        self,
    ) -> None:
        from herdr.engine import HerdrEngine
        from herdr.remote_file import RemoteFileController

        target_win = SimpleNamespace(
            id=50,
            os_window_id=1,
            destroyed=False,
            current_mouse_position=lambda: {"cell_x": 10, "cell_y": 5},
        )
        prompt_win = SimpleNamespace(id=501, os_window_id=1, destroyed=False, user_vars={})
        tm = SimpleNamespace(os_window_id=1, active_window=prompt_win)
        boss = SimpleNamespace(
            window_id_map={50: target_win, 501: prompt_win},
            child_monitor=SimpleNamespace(needs_write=lambda _w, _d: True),
            set_active_window=Mock(),
            show_error=Mock(),
        )
        windows, hub, client = Mock(), Mock(), Mock()
        windows.boss = boss
        windows.ensure_bound.return_value = (SessionKey("vps", "work"), "vps/t1")
        windows.window_tm.return_value = tm
        hub.open_remote_file_float_for_window.return_value = prompt_win
        hub.remote_file_req_id.return_value = None
        client.lookup_machine.return_value = {
            "name": "vps",
            "target": "alice@vps.lan",
            "via": False,
            "network": False,
        }
        client.stat_remote_async.return_value = 701

        ctrl = RemoteFileController(windows, hub, client)
        self.assertTrue(
            ctrl.handle_open_url(boss, target_win, "file://vps/srv/file.log", 1)
        )
        ctrl.on_remote_file_focus_change(prompt_win, True)

        # Alt-Tab / OS-window blur keeps tm.active_window == prompt_win -> prompt stays open.
        ctrl.on_remote_file_focus_change(prompt_win, False)
        hub.close_pane_float.assert_not_called()
        client.transport.cancel.assert_not_called()

        # Clicking onto another Kitty pane updates tm.active_window -> prompt closes cleanly.
        tm.active_window = target_win
        ctrl.on_remote_file_focus_change(prompt_win, False)
        hub.close_pane_float.assert_called_once_with(prompt_win)
        client.transport.cancel.assert_called_once_with(701)

        # HerdrEngine.toggle_hub and jump_to_attention explicitly close any open remote-file prompts.
        engine = HerdrEngine.__new__(HerdrEngine)
        engine._shutting_down = False
        engine._remote_file = Mock()
        engine._toast = Mock()
        engine._hub_bridge = Mock()
        engine.hub = Mock()
        engine.windows = Mock()
        engine.windows.resolve_source.return_value = (None, None)
        engine.client = Mock()
        engine.client.next_attention.return_value = None

        engine.toggle_hub(toggle=True, view="search")
        engine._remote_file.close_all_prompts.assert_called_once()

        engine.jump_to_attention()
        self.assertEqual(engine._remote_file.close_all_prompts.call_count, 2)

    def test_shared_transfer_float_cross_dismisses_and_preserves_batch_label(
        self,
    ) -> None:
        from herdr.remote_file import RemoteFileController
        from herdr.transfer_float import TransferFloatManager

        written: list[tuple[int, bytes]] = []
        timers: list[tuple[float, Any]] = []
        target_win = SimpleNamespace(
            id=50,
            os_window_id=1,
            destroyed=False,
            paste_text=Mock(),
            current_mouse_position=lambda: {"cell_x": 4, "cell_y": 4},
        )
        upload_float = SimpleNamespace(id=601, destroyed=False, user_vars={})
        download_float = SimpleNamespace(id=602, destroyed=False, user_vars={})
        prompt_win = SimpleNamespace(id=501, destroyed=False, user_vars={})
        boss = SimpleNamespace(
            window_id_map={
                50: target_win,
                501: prompt_win,
                601: upload_float,
                602: download_float,
            },
            child_monitor=SimpleNamespace(
                needs_write=lambda wid, data: (written.append((wid, data)), True)[1]
            ),
            set_active_window=Mock(),
            show_error=Mock(),
        )
        windows, hub, client = Mock(), Mock(), Mock()
        windows.boss = boss
        windows.ensure_bound.return_value = (SessionKey("vps", "work"), "vps/t1")
        windows.resolve_cwd.return_value = "/srv/work"
        hub.is_float_window.return_value = False
        hub.open_transfer_float_for_window.side_effect = [upload_float, download_float]
        hub.open_remote_file_float_for_window.return_value = prompt_win
        hub.transfer_req_id.return_value = None
        hub.remote_file_req_id.return_value = None
        client.lookup_machine.return_value = {
            "name": "vps",
            "target": "alice@vps.lan",
            "via": False,
            "network": False,
        }
        client.put_files_async.return_value = 31
        client.stat_remote_async.return_value = 32
        client.get_file_async.return_value = 33

        transfers = TransferFloatManager(
            windows, hub, client, is_shutting_down=lambda: False
        )
        drop_ctrl = RemoteDropController(
            windows, hub, client, transfers=transfers, is_shutting_down=lambda: False
        )
        rf_ctrl = RemoteFileController(
            windows, hub, client, transfers=transfers, is_shutting_down=lambda: False
        )

        def _sched(delay: float, cb: Any, **_kw: Any) -> int:
            timers.append((delay, cb))
            return len(timers)

        with (
            patch("herdr.transfer_float.schedule_kitty_timer", side_effect=_sched),
            patch("herdr.transfer_float.cancel_kitty_timer"),
            patch("herdr.remote_file.save_last_download_dir"),
        ):
            # 1. Start a 2-file upload -> initial batch label is "file1.txt +1".
            drop_ctrl.handle_window_drop(
                target_win,
                {"text/uri-list": b"file:///tmp/file1.txt\r\nfile:///tmp/file2.txt\r\n"},
                Mock(),
            )
            # Progress mutates payload label to the last item ("file2.txt") and opens upload_float.
            transfers.on_transfer_progress(
                {
                    "req_id": 31,
                    "phase": "uploading",
                    "label": "file2.txt",
                    "route": "ssh",
                    "bytes_sent": 5 * 1024 * 1024,
                    "bytes_total": 5 * 1024 * 1024,
                    "files_done": 1,
                    "files_total": 2,
                }
            )
            transfers.handle_transfer_osc(upload_float, {"action": "transfer_ready"})
            written.clear()

            # Settling the multi-file upload restores the batch summary label "file1.txt +1".
            upload_reply = client.put_files_async.call_args.kwargs["on_reply"]
            upload_reply(
                {"paths": ["/srv/work/file1.txt", "/srv/work/file2.txt"], "refused": []}
            )
            settled_writes = [data for wid, data in written if wid == 601]
            self.assertTrue(settled_writes)
            self.assertIn(b'"phase":"done"', settled_writes[-1])
            self.assertIn(b'"label":"file1.txt +1"', settled_writes[-1])
            self.assertNotIn(b'"duration_ms"', settled_writes[-1])

            # 2. Starting a download on the same target_wid dismisses the settled upload float first.
            rf_ctrl.handle_open_url(
                boss, target_win, "file://vps/srv/work/report.pdf", 1
            )
            stat_reply = client.stat_remote_async.call_args.kwargs["on_reply"]
            stat_reply(
                {
                    "kind": "file",
                    "size": 1024,
                    "route": "ssh",
                    "can_download": True,
                    "refusal": "",
                }
            )
            hub.close_pane_float.reset_mock()
            rf_ctrl.handle_remote_file_osc(
                prompt_win,
                {"action": "remote_file_save", "req_id": 1, "dest": "/tmp/report.pdf"},
            )
            # Both prompt_win and the settled upload_float are closed; download_float opens cleanly.
            closed_wins = [c.args[0] for c in hub.close_pane_float.call_args_list]
            self.assertIn(prompt_win, closed_wins)
            self.assertIn(upload_float, closed_wins)
            self.assertEqual(hub.open_transfer_float_for_window.call_count, 2)


class PerformanceOptimizationTests(unittest.TestCase):
    def test_cached_preview_skips_historybuf_rescans_on_idle_and_inplace_screen_updates(
        self,
    ) -> None:
        from herdr.hub_bridge import HubBridge

        history_reads: list[int] = []
        hist_lines = [f"\x1b[36mhist-{i}\x1b[0m" for i in range(5)]

        class CountingHistory:
            count = len(hist_lines)
            xnum = 80
            ynum = 2000

            def line(self, idx: int) -> Any:
                history_reads.append(idx)
                return SimpleNamespace(as_ansi=lambda: hist_lines[idx])

        active_rows = ["\x1b[32mprompt 1\x1b[0m", ""]

        win = SimpleNamespace(
            id=42,
            destroyed=False,
            as_text=lambda **_kw: "\n".join(active_rows),
            screen=SimpleNamespace(
                lines=2,
                is_using_alternate_linebuf=lambda: False,
                historybuf=CountingHistory(),
            ),
        )
        windows, hub, client, sessions = Mock(), Mock(), Mock(), Mock()
        windows.boss.window_id_map = {42: win}
        hub.is_float_window.return_value = False
        bridge = HubBridge(
            windows,
            hub,
            client,
            sessions,
            on_bar_dirty=Mock(),
            has_live_bars=lambda: False,
            is_shutting_down=lambda: False,
        )

        # 1. Initial capture reads history lines once (plus line(0) signature probe).
        first = bridge._capture_cached_preview(77, 42, win, force=True)
        self.assertEqual(
            first,
            [*(reversed(hist_lines)), "\x1b[32mprompt 1\x1b[0m"],
        )
        self.assertGreaterEqual(len(history_reads), 5)

        # 2. Unchanged 250 ms tick touches at most history.line(0) and short-circuits with None.
        history_reads.clear()
        second = bridge._capture_cached_preview(77, 42, win, force=False)
        self.assertIsNone(second)
        self.assertEqual(history_reads, [0])

        # 3. In-place active-screen edit reuses cached historybuf lines without reading history.line(1..).
        history_reads.clear()
        active_rows[0] = "\x1b[32mprompt 2\x1b[0m"
        third = bridge._capture_cached_preview(77, 42, win, force=False)
        self.assertEqual(
            third,
            [*(reversed(hist_lines)), "\x1b[32mprompt 2\x1b[0m"],
        )
        self.assertEqual(history_reads, [0])

    def test_toggle_hub_suppresses_duplicate_focus_push_and_throttles_tab_bar_dirty(
        self,
    ) -> None:
        from herdr.common import HUB_VIEW_SESSIONS, USER_VAR_HC_HUB
        from herdr.engine import HerdrEngine
        from herdr.hub_bridge import HubBridge

        timers: list[tuple[float, Any]] = []
        windows, hub, client, sessions = Mock(), Mock(), Mock(), Mock()
        tm = SimpleNamespace(os_window_id=3, tabs=[])
        hub_win = SimpleNamespace(id=77, os_window_id=3, user_vars={USER_VAR_HC_HUB: "1"})
        windows.boss.all_tab_managers = [tm]
        windows.is_detaching.return_value = False
        windows.resolve_source.return_value = (None, tm)
        windows.find_last_session_tm.return_value = tm
        windows.window_tm.return_value = tm
        windows.tm_session_key.return_value = SessionKey("", "dev")
        hub.is_launching_internal = False
        hub.is_visible_in_os_window.return_value = False
        hub.is_any_hub_visible.return_value = True
        hub.is_remote_file_window.return_value = False
        hub.is_bar_window.return_value = False
        hub.is_toast_window.return_value = False
        hub.is_transfer_window.return_value = False
        hub.is_peek_window.return_value = False
        hub.is_hub_window.side_effect = lambda w: w is hub_win

        bridge = HubBridge(
            windows,
            hub,
            client,
            sessions,
            on_bar_dirty=Mock(),
            has_live_bars=lambda: False,
            is_shutting_down=lambda: False,
        )
        engine = HerdrEngine.__new__(HerdrEngine)
        engine.hub = hub
        engine._hub_bridge = bridge
        engine._bar_bridge = Mock()
        engine.windows = windows
        engine._client = client
        engine._remote_file = Mock()
        engine._shutting_down = False

        # Simulate Kitty firing on_focus_change(hub_win, {"focused": True}) synchronously inside show_in_tm.
        def fake_show(target_tm: Any, view: str = HUB_VIEW_SESSIONS) -> tuple[Any, bool]:
            engine.on_focus_change(hub_win, {"focused": True})
            return hub_win, False

        hub.show_in_tm.side_effect = fake_show
        bridge.toggle_hub(toggle=True, view=HUB_VIEW_SESSIONS)
        self.assertEqual(
            client.sync_kitty_windows.call_count,
            1,
            "toggle_hub + synchronous on_focus_change should emit a single snapshot push",
        )

        # Rapid on_tab_bar_dirty calls run once on the leading edge and coalesce the burst into one timer.
        with (
            patch.object(bridge, "sync_kitty_state") as sync_mock,
            patch(
                "herdr.hub_bridge.schedule_kitty_timer",
                side_effect=lambda d, cb, **_kw: (timers.append((d, cb)) or len(timers)),
            ),
            patch("herdr.hub_bridge.cancel_kitty_timer"),
        ):
            engine.on_tab_bar_dirty(hub_win, {"tab_manager": tm})
            engine.on_tab_bar_dirty(hub_win, {"tab_manager": tm})
            engine.on_tab_bar_dirty(hub_win, {"tab_manager": tm})
            self.assertEqual(sync_mock.call_count, 1)
            self.assertEqual(len(timers), 1)
            self.assertTrue(bridge._trailing_kitty_sync)

    def test_bar_tab_payload_skips_layout_state_serialization_past_four_splits(
        self,
    ) -> None:
        from herdr.bar.bridge import BarBridge

        class FakeGroup(list[Any]):
            def __init__(self, gid: int, win: Any) -> None:
                super().__init__([win])
                self.id = gid
                self.needs_attention = False

        windows = Mock()
        windows.hc_id.return_value = None
        windows.cached_cwd.return_value = ""
        bridge = BarBridge(
            windows,
            Mock(),
            Mock(),
            toggle_hub=Mock(),
            is_shutting_down=lambda: False,
        )

        panes = [bar_window(i, f"pane-{i}") for i in range(1, 6)]
        groups = [FakeGroup(i, w) for i, w in enumerate(panes, 1)]
        layout = SimpleNamespace(name="splits", layout_state=Mock())
        tab = SimpleNamespace(
            id=9,
            name="many",
            title="many",
            last_focused_window_with_progress_id=0,
            current_layout=layout,
            windows=SimpleNamespace(
                active_main_window=panes[0],
                iter_all_layoutable_groups=lambda: groups,
            ),
        )
        payload = bridge._tab_payload(tab, True)
        self.assertEqual(payload["group_ids"], [1, 2, 3, 4, 5])
        self.assertNotIn("active_group_id", payload)
        self.assertNotIn("splits", payload)
        self.assertEqual(
            payload["panes"],
            [{"title": "pane-1"}, {"title": "pane-2"}, {"title": "pane-3"}],
        )
        layout.layout_state.assert_not_called()


if __name__ == "__main__":
    unittest.main()
