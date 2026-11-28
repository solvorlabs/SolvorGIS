"""Package a built region data set as an installable offline package (.sgispack).

    pixi run python pipelines/public-data/pack_region.py --id solvor-luxembourg-city [--version V] [--out DIR]

Reads .build/datasets/<id>/<version> (default: the `current` version), writes
<out>/<id>-<version>.sgispack (default out: .build/packs) with a starter project, and prints the
package summary. On the desktop, Offline → Install a package opens it as a project that works
with networking disabled: map, search, routing, population, elevation and imagery of the region.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import ROOT  # noqa: E402


def pack_exe() -> Path:
    name = "solvor-pack.exe" if sys.platform == "win32" else "solvor-pack"
    exe = ROOT / "target" / "release" / name
    if not exe.exists():
        subprocess.run(["cargo", "build", "--release", "-p", "solvor-workspace-data", "--bin", "solvor-pack"],
                       check=True, cwd=ROOT)
    return exe


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--id", required=True, help="data set id, e.g. solvor-luxembourg-city")
    ap.add_argument("--version", default=None)
    ap.add_argument("--out", type=Path, default=ROOT / ".build" / "packs")
    ap.add_argument("--max-zoom", type=int, default=14)
    args = ap.parse_args()
    base = ROOT / ".build" / "datasets" / args.id
    version = args.version or (base / "current").read_text(encoding="utf-8").strip()
    ds = base / version
    if not (ds / "catalog.json").exists():
        raise SystemExit(f"no built data set at {ds}: run build_dataset.py --pin first")
    out = args.out / f"{args.id}-{version}.sgispack"
    res = subprocess.run([str(pack_exe()), "--dataset", str(ds), "--out", str(out), "--max-zoom", str(args.max_zoom)],
                         check=True, capture_output=True, text=True, encoding="utf-8")
    summary = json.loads(res.stdout.strip().splitlines()[-1])
    (out.with_suffix(".json")).write_text(json.dumps(summary, indent=1) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
