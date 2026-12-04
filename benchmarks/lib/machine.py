"""Machine profile and calibration.

The calibration runs fixed workloads that do not depend on Solvor GIS: a single-core integer and
floating-point loop, the same loop on every core, a memory copy and a sequential disk write and
read. Other suites divide their times by `cpuSingleMs` to give a normalised figure ("calibration
units"), which removes most of the difference in CPU speed between machines. The raw times are
always reported too.
"""
from __future__ import annotations

import multiprocessing as mp
import os
import platform
import subprocess
import sys
import tempfile
import time

from .common import WINDOWS, log, summary

WORK_ITERS = 3_000_000


def _work(n: int = WORK_ITERS) -> float:
    """Deterministic CPU work: an LCG with float maths, the same on every machine."""
    x, acc = 12345, 0.0
    for i in range(n):
        x = (1103515245 * x + 12345) & 0x7FFFFFFF
        acc += (x % 1000) * 0.001 + (i & 7) * 0.5
    return acc


def _cpu_name() -> str:
    if WINDOWS:
        try:
            out = subprocess.run(["powershell", "-NoProfile", "-Command", "(Get-CimInstance Win32_Processor | Select-Object -First 1).Name"],
                                 capture_output=True, text=True, timeout=30).stdout.strip()
            if out:
                return out
        except (OSError, subprocess.TimeoutExpired):
            pass
    try:
        for line in open("/proc/cpuinfo", encoding="utf-8"):
            if line.lower().startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or platform.machine()


def _ram_gib() -> float | None:
    if WINDOWS:
        import ctypes

        class MS(ctypes.Structure):
            _fields_ = [("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong), ("ullTotalPhys", ctypes.c_ulonglong),
                        ("ullAvailPhys", ctypes.c_ulonglong), ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                        ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong), ("ullAvailExtendedVirtual", ctypes.c_ulonglong)]
        m = MS()
        m.dwLength = ctypes.sizeof(m)
        ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m))
        return round(m.ullTotalPhys / 2**30, 1)
    try:
        for line in open("/proc/meminfo", encoding="utf-8"):
            if line.startswith("MemTotal"):
                return round(int(line.split()[1]) / 2**20, 1)
    except OSError:
        pass
    return None


def _gpu() -> str | None:
    if WINDOWS:
        try:
            return subprocess.run(["powershell", "-NoProfile", "-Command", "(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name) -join '; '"],
                                  capture_output=True, text=True, timeout=30).stdout.strip() or None
        except (OSError, subprocess.TimeoutExpired):
            return None
    try:
        out = subprocess.run(["lspci"], capture_output=True, text=True, timeout=10).stdout
        return "; ".join(ln.split(": ", 1)[1] for ln in out.splitlines() if " VGA " in ln or "3D controller" in ln) or None
    except OSError:
        return None


def profile() -> dict:
    return {
        "os": f"{platform.system()} {platform.release()} ({platform.version()})",
        "arch": platform.machine(),
        "cpu": _cpu_name(),
        "logicalCores": os.cpu_count(),
        "ramGiB": _ram_gib(),
        "gpu": _gpu(),
        "python": sys.version.split()[0],
    }


def calibrate(quick: bool = False) -> dict:
    log("[machine] calibration")
    runs = 3 if quick else 5
    single = []
    for _ in range(runs):
        t = time.perf_counter()
        _work()
        single.append((time.perf_counter() - t) * 1000)
    cores = os.cpu_count() or 1
    t = time.perf_counter()
    with mp.Pool(cores) as pool:
        pool.map(_work, [WORK_ITERS] * cores)
    multi_ms = (time.perf_counter() - t) * 1000
    # Memory bandwidth: copy a 256 MiB buffer.
    buf = bytearray(256 * 1048576)
    t = time.perf_counter()
    for _ in range(4):
        _ = bytes(buf)
    mem_gibs = 4 * 256 / 1024 / (time.perf_counter() - t)
    del buf
    # Disk: write 512 MiB with fsync, then read it back (the OS cache makes the read optimistic).
    chunk = os.urandom(8 * 1048576)
    with tempfile.NamedTemporaryFile(delete=False, dir=tempfile.gettempdir()) as f:
        path = f.name
        t = time.perf_counter()
        for _ in range(64):
            f.write(chunk)
        f.flush()
        os.fsync(f.fileno())
        write_mibs = 512 / (time.perf_counter() - t)
    t = time.perf_counter()
    with open(path, "rb") as f:
        while f.read(16 * 1048576):
            pass
    read_mibs = 512 / (time.perf_counter() - t)
    os.unlink(path)
    s = summary(single, 1)
    return {
        "cpuSingleMs": s["p50"],
        "cpuSingle": s,
        "cpuMultiMs": round(multi_ms, 1),
        "parallelSpeedup": round(cores * s["p50"] / multi_ms, 2),
        "memCopyGiBs": round(mem_gibs, 2),
        "diskWriteMiBs": round(write_mibs),
        "diskReadMiBs": round(read_mibs),
        "note": "cpuSingleMs: one fixed Python workload on one core; other suites' normalised values are ms / cpuSingleMs.",
    }
