"""Write apps/site/src/data/release.json from the assembled release folder (dist/release/<version>/),
so the website's download page lists exactly the files, sizes and checksums that were released.

    pixi run python scripts/site_data.py [--base-url https://gis.solvor.co.in/downloads]
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import ROOT  # noqa: E402

VERSION = json.loads((ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))["version"]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", default="https://gis.solvor.co.in/downloads")
    a = ap.parse_args()
    rel = ROOT / "dist" / "release" / VERSION
    sums = {}
    for line in (rel / "SHA256SUMS.txt").read_text(encoding="utf-8").splitlines():
        h, p = line.split("  ", 1)
        sums[p] = h
    files = []
    for p, h in sums.items():
        f = rel / p
        meta = {}
        side = f.with_suffix(".json")
        if f.suffix in (".sgispack", ".sgistool") and side.exists():
            meta = json.loads(side.read_text(encoding="utf-8"))
        files.append({
            "path": p, "kind": p.split("/")[0], "name": f.name, "bytes": f.stat().st_size, "sha256": h,
            "url": f"{a.base_url}/{VERSION}/{p}",
            **({"title": meta.get("name"), "dataSet": meta.get("dataSet")} if f.suffix == ".sgispack" else {}),
            **({"title": f"{meta.get('id')} {meta.get('version')}"} if f.suffix == ".sgistool" else {}),
        })
    out = ROOT / "apps" / "site" / "src" / "data" / "release.json"
    out.write_text(json.dumps({"version": VERSION, "baseUrl": a.base_url, "files": files}, indent=1) + "\n", encoding="utf-8")
    print(f"{len(files)} files -> {out.relative_to(ROOT).as_posix()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
