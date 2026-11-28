"""Write apps/site/src/data/release.json from the assembled release folder (dist/release/<version>/),
so the website's download page lists exactly the files, sizes and checksums that were released.

    pixi run python scripts/site_data.py [--base-url https://gis.solvor.co.in/downloads] [--version X.Y.Z]

Each file records its own version and platform, because platforms are not always released
together (Linux 0.2.0 shipped while Windows stayed on 0.1.0). Files of the previous release.json
whose kind and platform the new release does not provide are kept (for example the Windows
installer and the region packs), so the site never drops a download that is still current.
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import ROOT  # noqa: E402

VERSION = json.loads((ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))["version"]
OUT = ROOT / "apps" / "site" / "src" / "data" / "release.json"


def platform_of(path: str) -> str:
    n = path.lower()
    if n.endswith((".exe", ".exe.sig")) or "windows" in n:
        return "windows-x86_64"
    if n.endswith((".deb", ".deb.sig", ".appimage", ".appimage.sig")) or "linux" in n:
        return "linux-x86_64"
    return "any"


def version_key(v: str) -> tuple:
    return tuple(int(x) if x.isdigit() else 0 for x in v.split("."))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", default="https://gis.solvor.co.in/downloads")
    ap.add_argument("--version", default=VERSION, help="release folder to read (default: the app version)")
    a = ap.parse_args()
    rel = ROOT / "dist" / "release" / a.version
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
            "path": p, "kind": p.split("/")[0], "name": f.name, "version": a.version, "platform": platform_of(p),
            "bytes": f.stat().st_size, "sha256": h,
            "url": f"{a.base_url}/{a.version}/{p}",
            **({"title": meta.get("name"), "dataSet": meta.get("dataSet")} if f.suffix == ".sgispack" else {}),
            **({"title": f"{meta.get('id')} {meta.get('version')}"} if f.suffix == ".sgistool" else {}),
        })
    kept = []
    if OUT.exists():
        old = json.loads(OUT.read_text(encoding="utf-8"))
        covered = {(f["kind"], f["platform"]) for f in files}
        for f in old.get("files", []):
            f = {**f, "version": f.get("version", old.get("version")), "platform": f.get("platform", platform_of(f["path"]))}
            if f["version"] != a.version and (f["kind"], f["platform"]) not in covered:
                kept.append(f)
    versions = sorted({f["version"] for f in files + kept}, key=version_key, reverse=True)
    OUT.write_text(json.dumps({"version": versions[0], "versions": versions, "baseUrl": a.base_url, "files": files + kept},
                              indent=1) + "\n", encoding="utf-8")
    print(f"{len(files)} files from {a.version}, {len(kept)} kept from earlier releases -> {OUT.relative_to(ROOT).as_posix()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
