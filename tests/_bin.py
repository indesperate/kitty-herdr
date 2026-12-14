"""Shared binary locator for E2E tests (uses KITTY_HERDR_BIN or newest target/ build)."""

from __future__ import annotations

import os
from collections.abc import Mapping
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent


def find_test_binary(
    repo_root: Path = REPO_ROOT,
    *,
    env: Mapping[str, str] | None = None,
) -> Path:
    eff_env = os.environ if env is None else env
    if override := (eff_env.get("KITTY_HERDR_BIN") or "").strip():
        cand = Path(override).expanduser()
        if cand.is_file() and os.access(cand, os.X_OK):
            return cand
        raise FileNotFoundError(
            f"KITTY_HERDR_BIN points to missing or non-executable binary: {cand}"
        )

    raw_target = (eff_env.get("CARGO_TARGET_DIR") or "").strip()
    target_dir = (
        Path(raw_target).expanduser() if raw_target else (repo_root / "target")
    )
    candidates = [
        p
        for p in (
            target_dir / "debug" / "kitty-herdr",
            target_dir / "release" / "kitty-herdr",
        )
        if p.is_file() and os.access(p, os.X_OK)
    ]
    if not candidates:
        raise FileNotFoundError(
            f"Build kitty-herdr first (`cargo build` or `cargo build --release`); "
            f"no executable binary under {target_dir}"
        )
    return max(candidates, key=lambda p: p.stat().st_mtime_ns)
