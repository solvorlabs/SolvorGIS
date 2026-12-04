"""Shared helpers for the benchmark suites: statistics, timing, process memory, paths, output.

Everything here works on Windows and Linux without extra packages: process memory comes from the
Windows API (psapi) or /proc, and statistics are computed with the standard library.
"""
from __future__ import annotations

import ctypes
import json
import os
import platform
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BENCH = ROOT / "benchmarks"
WINDOWS = sys.platform == "win32"
EXE = ".exe" if WINDOWS else ""


def target_triple() -> str:
    machine = platform.machine().lower()
    arch = "aarch64" if machine in ("arm64", "aarch64") else "x86_64"
    if WINDOWS:
        return f"{arch}-pc-windows-msvc"
    if sys.platform == "darwin":
        return f"{arch}-apple-darwin"
    return f"{arch}-unknown-linux-gnu"


# ------------------------------------------------------------------ statistics

def pct(xs: list[float], q: float) -> float:
    """Nearest-rank percentile (q in 0..1)."""
    s = sorted(xs)
    if not s:
        return float("nan")
    k = max(0, min(len(s) - 1, int(-(-q * len(s) // 1)) - 1))
    return s[k]


def summary(xs: list[float], digits: int = 2) -> dict:
    """n, min, p50, p95, max, mean and standard deviation of a sample."""
    if not xs:
        return {"n": 0}
    r = lambda v: round(v, digits)  # noqa: E731
    return {"n": len(xs), "min": r(min(xs)), "p50": r(statistics.median(xs)), "p95": r(pct(xs, 0.95)),
            "max": r(max(xs)), "mean": r(statistics.fmean(xs)), "stdev": r(statistics.stdev(xs)) if len(xs) > 1 else 0.0}


def timed(fn, runs: int, warmup: int = 2) -> tuple[dict, list]:
    """Run `fn` `warmup` times unmeasured, then `runs` times; return (milliseconds summary, results)."""
    for _ in range(warmup):
        fn()
    ms, out = [], []
    for _ in range(runs):
        t = time.perf_counter()
        out.append(fn())
        ms.append((time.perf_counter() - t) * 1000)
    return summary(ms), out


# ------------------------------------------------------------------ process memory

if WINDOWS:
    class _PMC(ctypes.Structure):
        _fields_ = [("cb", ctypes.c_ulong), ("PageFaultCount", ctypes.c_ulong), ("PeakWorkingSetSize", ctypes.c_size_t),
                    ("WorkingSetSize", ctypes.c_size_t), ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                    ("QuotaPagedPoolUsage", ctypes.c_size_t), ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                    ("QuotaNonPagedPoolUsage", ctypes.c_size_t), ("PagefileUsage", ctypes.c_size_t),
                    ("PeakPagefileUsage", ctypes.c_size_t), ("PrivateUsage", ctypes.c_size_t)]


def process_memory(pid: int) -> dict | None:
    """Resident and private memory of a process, now and at its peak, in MiB (None if it is gone)."""
    mib = lambda b: round(b / 1048576, 1)  # noqa: E731
    if WINDOWS:
        k32, psapi = ctypes.windll.kernel32, ctypes.windll.psapi
        h = k32.OpenProcess(0x0400 | 0x0010, False, pid)  # QUERY_INFORMATION | VM_READ
        if not h:
            return None
        try:
            c = _PMC()
            c.cb = ctypes.sizeof(c)
            if not psapi.GetProcessMemoryInfo(h, ctypes.byref(c), c.cb):
                return None
            return {"rssMiB": mib(c.WorkingSetSize), "peakRssMiB": mib(c.PeakWorkingSetSize),
                    "privateMiB": mib(c.PrivateUsage), "peakPrivateMiB": mib(c.PeakPagefileUsage)}
        finally:
            k32.CloseHandle(h)
    try:
        status = Path(f"/proc/{pid}/status").read_text()
    except OSError:
        return None
    kb = {ln.split(":")[0]: int(ln.split()[1]) for ln in status.splitlines() if ln.split(":")[0] in ("VmRSS", "VmHWM", "RssAnon")}
    return {"rssMiB": mib(kb.get("VmRSS", 0) * 1024), "peakRssMiB": mib(kb.get("VmHWM", 0) * 1024),
            "privateMiB": mib(kb.get("RssAnon", 0) * 1024), "peakPrivateMiB": None}


def dir_size(p: Path) -> int:
    return sum(f.stat().st_size for f in p.rglob("*") if f.is_file()) if p.exists() else 0


def mib(n: int | float | None, digits: int = 1) -> float | None:
    return None if n is None else round(n / 1048576, digits)


def git_commit() -> str | None:
    try:
        return subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def app_version() -> str:
    conf = json.loads((ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    return conf["version"]


def native_env() -> dict:
    sys.path.insert(0, str(ROOT / "scripts"))
    from nativeenv import native_env as ne  # type: ignore

    return ne()


def log(msg: str) -> None:
    print(msg, flush=True)
