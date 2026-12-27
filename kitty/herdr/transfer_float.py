from __future__ import annotations

from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

from .common import cancel_kitty_timer, encode_transfer_dcs, schedule_kitty_timer

if TYPE_CHECKING:
    from collections.abc import Callable

    from .hub import HubWindowManager
    from .rpc import HerdrClient
    from .windows import WindowRegistry

QUIET_TRANSFER_BYTES = 1 * 1024 * 1024  # 1 MiB
QUIET_TRANSFER_DELAY = 0.5
DONE_CLOSE_DELAY = 2.5
CANCELLED_CLOSE_DELAY = 1.5
ERROR_CLOSE_DELAY = 5.0


@dataclass(slots=True)
class TransferState:
    req_id: int
    target_wid: int
    label: str
    default_phase: str
    default_files_total: int = 1
    ephemeral: bool = False
    anchor_cell: tuple[int, int] | None = None
    quiet_timer_id: int | None = None
    close_timer_id: int | None = None
    float_wid: int | None = None
    float_ready: bool = False
    float_launched: bool = False
    settled: bool = False
    cancelled: bool = False
    payload: dict[str, Any] = field(default_factory=dict)


class TransferFloatManager:
    """Shared per-pane transfer progress float lifecycle for both uploads and downloads."""

    def __init__(
        self,
        windows: WindowRegistry,
        hub: HubWindowManager,
        client: HerdrClient,
        *,
        is_shutting_down: Callable[[], bool] = lambda: False,
    ) -> None:
        self._windows = windows
        self._hub = hub
        self._client = client
        self._is_shutting_down = is_shutting_down
        self._transfers: dict[int, TransferState] = {}
        self._float_wid_to_req: dict[int, int] = {}

    def create_state(
        self,
        *,
        target_wid: int,
        label: str,
        phase: str,
        route: str = "",
        dest: str = "",
        bytes_total: int = 0,
        files_total: int = 1,
        ephemeral: bool = False,
        anchor_cell: tuple[int, int] | None = None,
    ) -> TransferState:
        return TransferState(
            req_id=0,
            target_wid=target_wid,
            label=label,
            default_phase=phase,
            default_files_total=files_total,
            ephemeral=ephemeral,
            anchor_cell=anchor_cell,
            payload={
                "req_id": 0,
                "phase": phase,
                "label": label,
                "route": route,
                "dest": dest,
                "bytes_sent": 0,
                "bytes_total": bytes_total,
                "speed_bps": 0,
                "files_done": 0,
                "files_total": files_total,
                "message": "",
            },
        )

    def register(
        self,
        state: TransferState,
        req_id: int,
        *,
        open_immediately: bool = False,
    ) -> None:
        state.req_id = req_id
        state.payload["req_id"] = req_id
        self._transfers[req_id] = state
        if open_immediately:
            self._ensure_float_open(state)
            return

        def _on_quiet_timer(_timer_id: int | None = None) -> None:
            state.quiet_timer_id = None
            if state.settled or state.cancelled or self._is_shutting_down():
                return
            self._ensure_float_open(state)

        state.quiet_timer_id = schedule_kitty_timer(
            QUIET_TRANSFER_DELAY, _on_quiet_timer
        )

    def _write_to_float(self, wid: int, payload: dict[str, Any]) -> bool:
        cm = getattr(self._windows.boss, "child_monitor", None)
        needs_write = getattr(cm, "needs_write", None)
        if not callable(needs_write):
            return False
        return bool(needs_write(wid, encode_transfer_dcs(payload)))

    def _push_payload(self, state: TransferState) -> None:
        if state.float_wid is None or not state.float_ready or not state.payload:
            return
        if not self._write_to_float(state.float_wid, state.payload):
            state.float_ready = False

    def _dismiss_settled_for_target(
        self, target_wid: int, *, except_req: int
    ) -> None:
        for req_id, st in list(self._transfers.items()):
            if req_id != except_req and st.target_wid == target_wid and st.settled:
                self.cleanup(req_id, close_float=True)

    def _ensure_float_open(self, state: TransferState) -> bool:
        if self._is_shutting_down() or state.req_id <= 0:
            return False
        if state.float_launched:
            return state.float_wid is not None
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        state.float_launched = True
        self._dismiss_settled_for_target(state.target_wid, except_req=state.req_id)

        target_win = self._windows.boss.window_id_map.get(state.target_wid)
        if target_win is None or getattr(target_win, "destroyed", False):
            return False
        opener = getattr(self._hub, "open_transfer_float_for_window", None)
        if not callable(opener):
            return False
        float_win = (
            opener(target_win, state.req_id, anchor_cell=state.anchor_cell)
            if state.anchor_cell is not None
            else opener(target_win, state.req_id)
        )
        if float_win is None:
            return False
        raw_wid = getattr(float_win, "id", None)
        if not isinstance(raw_wid, int) or raw_wid <= 0:
            return False
        state.float_wid = raw_wid
        self._float_wid_to_req[raw_wid] = state.req_id
        return True

    def cleanup(self, req_id: int, *, close_float: bool) -> None:
        state = self._transfers.pop(req_id, None)
        if state is None:
            return
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        cancel_kitty_timer(state.close_timer_id)
        state.close_timer_id = None
        float_wid = state.float_wid
        state.float_wid = None
        state.float_ready = False
        if float_wid is not None:
            self._float_wid_to_req.pop(float_wid, None)
            if close_float:
                float_win = self._windows.boss.window_id_map.get(float_wid)
                closer = getattr(self._hub, "close_pane_float", None)
                if float_win is not None and callable(closer):
                    closer(float_win)

    def _schedule_auto_close(self, state: TransferState, delay: float) -> None:
        cancel_kitty_timer(state.close_timer_id)
        req_id = state.req_id

        def _on_close_timer(_timer_id: int | None = None) -> None:
            cur = self._transfers.get(req_id)
            if cur is not None:
                cur.close_timer_id = None
            self.cleanup(req_id, close_float=True)

        state.close_timer_id = schedule_kitty_timer(delay, _on_close_timer)

    def settle(
        self,
        state: TransferState,
        *,
        phase: str,
        message: str,
        delay: float,
        open_if_hidden: bool,
        final_bytes: int | None = None,
    ) -> bool:
        cancel_kitty_timer(state.quiet_timer_id)
        state.quiet_timer_id = None
        state.settled = True
        files_total = max(
            state.default_files_total, int(state.payload.get("files_total") or 0)
        )
        use_batch_label = files_total > 1 or phase == "error"
        settled_label = (
            state.label
            if use_batch_label and state.label
            else (state.payload.get("label") or state.label)
        )
        payload = {
            **state.payload,
            "req_id": state.req_id,
            "phase": phase,
            "label": settled_label,
            "message": message,
        }
        if final_bytes is not None and final_bytes > 0:
            payload["bytes_sent"] = final_bytes
            payload["bytes_total"] = max(
                int(payload.get("bytes_total") or 0), final_bytes
            )
        state.payload = payload

        if not state.float_launched:
            if not open_if_hidden:
                self.cleanup(state.req_id, close_float=False)
                return False
            if not self._ensure_float_open(state):
                self.cleanup(state.req_id, close_float=False)
                return False
        elif state.float_wid is None:
            self.cleanup(state.req_id, close_float=False)
            return False

        if state.float_wid is not None:
            float_win = self._windows.boss.window_id_map.get(state.float_wid)
            set_border = getattr(self._hub, "set_float_border_color", None)
            if float_win is not None and callable(set_border):
                border_col = 0x3E5045 if phase == "done" else 0x5A3B4B
                set_border(float_win, border_col)
        self._push_payload(state)
        self._schedule_auto_close(state, delay)
        return True

    def on_transfer_progress(self, msg: dict[str, Any]) -> None:
        if self._is_shutting_down():
            return
        try:
            req_id = int(msg.get("req_id") or 0)
        except (TypeError, ValueError):
            return
        state = self._transfers.get(req_id)
        if state is None or state.settled or state.cancelled:
            return
        state.payload = {
            "req_id": req_id,
            "phase": str(msg.get("phase") or state.default_phase),
            "label": str(msg.get("label") or state.label),
            "route": str(msg.get("route") or state.payload.get("route") or ""),
            "dest": str(msg.get("dest") or state.payload.get("dest") or ""),
            "bytes_sent": int(msg.get("bytes_sent") or 0),
            "bytes_total": int(msg.get("bytes_total") or 0),
            "speed_bps": int(msg.get("speed_bps") or 0),
            "files_done": int(msg.get("files_done") or 0),
            "files_total": int(msg.get("files_total") or state.default_files_total),
            "message": "",
        }
        # Large non-ephemeral transfers (> 1 MiB) open the progress card immediately;
        # small files and temp clipboard images stay silent unless they outlive 500 ms.
        if (
            not state.float_launched
            and not state.ephemeral
            and state.payload["bytes_total"] > QUIET_TRANSFER_BYTES
        ):
            self._ensure_float_open(state)
        self._push_payload(state)

    def handle_transfer_osc(self, float_win: Any, payload: dict[str, Any]) -> None:
        if self._is_shutting_down():
            return
        action = payload.get("action")
        float_wid = int(float_win.id)
        req_id = self._float_wid_to_req.get(float_wid)
        if req_id is None:
            req_id = self._hub.transfer_req_id(float_win)
        if req_id is None:
            raw_req = payload.get("req_id")
            if isinstance(raw_req, int) and raw_req > 0:
                req_id = raw_req

        if action == "transfer_ready":
            state = self._transfers.get(req_id) if req_id is not None else None
            if state is None:
                self._hub.close_pane_float(float_win)
                return
            state.float_wid = float_wid
            state.float_ready = True
            self._float_wid_to_req[float_wid] = state.req_id
            self._push_payload(state)
            return

        if action == "cancel_transfer":
            if req_id is not None:
                self.cancel(req_id)
            return

        if action == "dismiss_transfer":
            if req_id is not None:
                self.cleanup(req_id, close_float=True)
            else:
                self._hub.close_pane_float(float_win)
            return

    def cancel(self, req_id: int) -> None:
        state = self._transfers.get(req_id)
        if state is None or state.settled or state.cancelled:
            return
        state.cancelled = True
        self._client.transport.cancel(req_id)
        self.settle(
            state,
            phase="cancelled",
            message="Cancelled · partial cleaned",
            delay=CANCELLED_CLOSE_DELAY,
            open_if_hidden=False,
        )

    def on_transfer_float_closed(self, float_wid: int) -> None:
        req_id = self._float_wid_to_req.pop(float_wid, None)
        if req_id is None:
            return
        state = self._transfers.get(req_id)
        if state is None:
            return
        state.float_wid = None
        state.float_ready = False
        if state.settled:
            self.cleanup(req_id, close_float=False)

    def on_target_window_closed(self, target_wid: int) -> None:
        for req_id, state in list(self._transfers.items()):
            if state.target_wid != target_wid:
                continue
            if not state.settled and not state.cancelled:
                self._client.transport.cancel(req_id)
            self.cleanup(req_id, close_float=True)

    def shutdown(self) -> None:
        for req_id, state in list(self._transfers.items()):
            if not state.settled and not state.cancelled:
                self._client.transport.cancel(req_id)
            self.cleanup(req_id, close_float=True)
        self._transfers.clear()
        self._float_wid_to_req.clear()
