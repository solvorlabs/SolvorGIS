"""`pixi run bench`: run every Phase 0 risk proof and write docs/evidence/phase0/summary.json.

    pixi run bench [--skip shell installer hydrology ...] [--shell-runs N]

Proofs (each also runnable on its own; commands are listed in docs/evidence/phase0/README.md):
  selftest   GDAL/PROJ/GEOS drivers, format decoding, raster round-trips, offline CRS grid
  sizes      native core bundle and optional pack increments
  routing    Valhalla worker vs oracle on Linux-built tiles (requires worker + graphs)
  hydrology  GRASS disk-backed watershed + self-extracting tool pack install test
  print      Cairo PDF/SVG and banded PNG/JPEG export
  shell      Tauri shell in the real webview, online and offline (GUI)
  installer  NSIS test-signed installer: install, run proofs from install, uninstall (GUI)
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from toolenv import write_json  # noqa: E402

PY = sys.executable
PROOFS = {
    "selftest": [PY, "scripts/solvor.py", "cargo", "run", "--release", "-q", "-p", "solvor-gis-engine", "--bin",
                 "solvor-gis-selftest", "--", "--fixtures", "fixtures", "--out", "docs/evidence/phase0/gis-selftest.json"],
    "sizes": [PY, "scripts/native_bundle.py"],
    "routing": [PY, "tests/proofs/routing_proof.py"],
    "hydrology": [PY, "workers/hydrology/run_watershed.py", "--pack-test"],
    "print": [PY, "tests/proofs/print_proof.py"],
    "shell": [PY, "tests/proofs/shell_proof.py", "--build", "--runs", "3"],
    "installer": [PY, "apps/desktop/package.py"],
}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip", nargs="*", default=[])
    ap.add_argument("--only", nargs="*")
    ap.add_argument("--shell-runs", type=int, default=3)
    args = ap.parse_args()
    PROOFS["shell"][-1] = str(args.shell_runs)
    results = {}
    for name, cmd in PROOFS.items():
        if name in args.skip or (args.only and name not in args.only):
            continue
        t0 = time.time()
        r = subprocess.run(cmd, cwd=ROOT)
        results[name] = {"command": " ".join(cmd[1:]), "exit": r.returncode, "seconds": round(time.time() - t0, 1)}
        print(f"[{name}] exit {r.returncode} in {results[name]['seconds']} s", flush=True)
    summary_path = ROOT / "docs" / "evidence" / "phase0" / "summary.json"
    prev = json.loads(summary_path.read_text()) if summary_path.exists() else {"proofs": {}}
    prev["proofs"].update(results)
    prev["updated"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    write_json(summary_path, prev)
    return 0 if all(r["exit"] == 0 for r in results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
