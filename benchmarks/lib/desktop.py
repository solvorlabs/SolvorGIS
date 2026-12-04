"""Desktop app benchmark: the real app (release build) on this machine.

Windows: cold start to the start screen (fresh workspace each launch), memory at the start
screen; then, attached over WebView2 remote debugging, memory with the example project in 2D and
in 3D (sampled by the app itself after the debugger detaches), frame times during a pan/zoom trace
in 2D and 3D, main-thread stalls, and identify / place lookup latency. This reuses the release
gate's harness (tests/gates/release/budgets.py).

Linux: the app has no remote-debugging port (WebKitGTK); the Linux desktop gate covers
correctness, and desktop timings on Linux are not measured yet.
"""
from __future__ import annotations

import importlib.util
import sys

from .common import EXE, ROOT, WINDOWS, log


def _budgets():
    spec = importlib.util.spec_from_file_location("release_budgets", ROOT / "tests" / "gates" / "release" / "budgets.py")
    mod = importlib.util.module_from_spec(spec)
    sys.modules["release_budgets"] = mod
    spec.loader.exec_module(mod)
    return mod


def run(quick: bool = False) -> dict:
    if not WINDOWS:
        return {"skipped": "desktop timings are measured on Windows only (WebKitGTK has no remote-debugging port)"}
    exe = ROOT / "target" / "release" / f"solvor-desktop{EXE}"
    if not exe.exists():
        return {"missing": f"{exe.name} (pnpm --filter @solvor/desktop run tauri build --no-bundle)"}
    b = _budgets()
    b.WORK.mkdir(parents=True, exist_ok=True)
    runs = 5 if quick else 20
    log(f"[desktop] cold start x{runs}")
    start = b.startup(runs)
    log("[desktop] memory, frames and interactions over CDP")
    live = b.desktop()
    # Per-process memory lists: keep the four largest processes (the app and its WebView2 helpers).
    live = {k: (v[:4] if k.endswith("_processes") and isinstance(v, list) else v) for k, v in live.items()}
    return {"startup": start, **live}
