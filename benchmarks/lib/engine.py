"""Engine benchmarks on synthetic, deterministic inputs (the same work on every machine):

- the Rust engine's heavy jobs (rust/workspace-data/tests/budgets.rs): a raster calculator over
  50 million cells, a spatial join of a million points, and the watershed kernels on 16 million
  cells;
- print and export (tests/proofs/print_proof.py): an A3 scene with 17,540 paths to PDF/SVG, A3 at
  300 dpi to PNG and JPEG, and a ~180-megapixel PNG, each in its own process for peak memory.
"""
from __future__ import annotations

import json
import re
import subprocess
import sys

from .common import ROOT, log, mib, native_env


def heavy_jobs() -> dict:
    log("[engine] heavy analysis jobs (cargo test --release budgets -- --ignored; several minutes)")
    r = subprocess.run([sys.executable, str(ROOT / "scripts" / "solvor.py"), "cargo", "test", "--release", "--locked", "-p", "solvor-workspace-data",
                        "--test", "budgets", "--", "--ignored", "--nocapture", "--test-threads", "1"],
                       env=native_env(), cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace")
    # cargo prints the first result on the same line as "test <name> ...", so the marker is not anchored.
    lines = [json.loads(m) for m in re.findall(r"BUDGET (\{.*\})", r.stdout)]
    out = {x["name"]: {"medianSeconds": round(x["medianSeconds"], 2), "maxSeconds": round(x["maxSeconds"], 2), "runs": len(x["runs"]),
                       "budgetSeconds": x.get("budgetSeconds"), "detail": x.get("detail")} for x in lines}
    if r.returncode != 0 and not out:
        out["error"] = (r.stdout + r.stderr)[-800:]
    return out


def print_export() -> dict:
    log("[engine] print and export (tests/proofs/print_proof.py)")
    r = subprocess.run([sys.executable, str(ROOT / "tests" / "proofs" / "print_proof.py")], env=native_env(), cwd=str(ROOT),
                       capture_output=True, text=True, encoding="utf-8", errors="replace")
    p = ROOT / ".build" / "evidence" / "proofs" / "print-proof.json"
    if r.returncode != 0 or not p.exists():
        return {"error": (r.stdout + r.stderr)[-800:]}
    d = json.loads(p.read_text(encoding="utf-8"))
    out = {"scene": d.get("scene")}
    for mode, x in d.get("renders", {}).items():
        res = x.get("result", {})
        img = res.get("png") or res.get("jpeg") or {}
        out[mode] = {
            "seconds": round(x.get("seconds") or 0, 2),
            "peakMemoryMiB": mib((x.get("memory_after_render") or {}).get("peak_resident_bytes"), 1),
            **({"pixels": f"{img['width']} x {img['height']}", "megapixels": round(img["width"] * img["height"] / 1e6, 1)} if img.get("width") else {}),
            **({"pdfMiB": mib(res["pdf_bytes"], 2), "svgMiB": mib(res["svg_bytes"], 2)} if "pdf_bytes" in res else {}),
        }
    out["bandedMemoryBounded"] = d.get("banded_memory_bounded")
    return out


def run(quick: bool = False) -> dict:
    return {"printExport": print_export(), **({} if quick else {"heavyJobs": heavy_jobs()})}
