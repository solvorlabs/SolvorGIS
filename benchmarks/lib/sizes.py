"""Sizes of everything that ships or is downloaded: installers and packages, binaries, the native
bundle, the web app's code, data sets, region and tool packs, the website and the feature video.

Sizes are properties of the build, not of the machine: the same commit gives the same numbers
anywhere. Items that are not built on this machine are listed as missing, not guessed.
"""
from __future__ import annotations

import gzip
import json
import re
import subprocess
import tarfile
import io
from pathlib import Path

from .common import EXE, ROOT, WINDOWS, app_version, dir_size, log, mib, target_triple


def _file(p: Path) -> dict | None:
    return {"file": p.name, "MiB": mib(p.stat().st_size, 2)} if p.exists() else None


def _gz(data: bytes) -> int:
    return len(gzip.compress(data, 9))


def web_code() -> dict:
    """The web app build: everything, and the part the browser loads before the map."""
    dist = ROOT / "apps" / "web" / "dist"
    if not (dist / "index.html").exists():
        return {"missing": "apps/web/dist (pnpm --filter @solvor/web run build)"}
    files = [p for p in dist.rglob("*") if p.is_file()]
    by_kind: dict[str, dict] = {}
    for p in files:
        k = p.suffix.lstrip(".") or "other"
        d = by_kind.setdefault(k, {"files": 0, "bytes": 0, "gzipBytes": 0})
        raw = p.read_bytes()
        d["files"] += 1
        d["bytes"] += len(raw)
        d["gzipBytes"] += _gz(raw) if k in ("js", "mjs", "css", "html", "json", "svg") else len(raw)
    html = (dist / "index.html").read_text(encoding="utf-8")
    initial = re.findall(r'(?:src|href)="(/assets/[^"]+\.(?:js|css))"', html)
    init_raw = sum((dist / r.lstrip("/")).stat().st_size for r in initial)
    init_gz = sum(_gz((dist / r.lstrip("/")).read_bytes()) for r in initial)
    return {
        "totalMiB": mib(sum(d["bytes"] for d in by_kind.values()), 2),
        "totalGzipMiB": mib(sum(d["gzipBytes"] for d in by_kind.values()), 2),
        "initialLoad": {"files": len(initial), "KiB": round(init_raw / 1024, 1), "gzipKiB": round(init_gz / 1024, 1)},
        "byKind": {k: {"files": v["files"], "KiB": round(v["bytes"] / 1024, 1), "gzipKiB": round(v["gzipBytes"] / 1024, 1)}
                   for k, v in sorted(by_kind.items(), key=lambda kv: -kv[1]["bytes"])},
    }


def _deb_installed(deb: Path) -> float | None:
    """Installed-Size from the .deb's control file (KiB), read without dpkg."""
    data = deb.read_bytes()
    if data[:8] != b"!<arch>\n":
        return None
    i = 8
    while i < len(data):
        h = data[i:i + 60]
        name, size = h[:16].decode().strip().rstrip("/"), int(h[48:58])
        if name.startswith("control"):
            with tarfile.open(fileobj=io.BytesIO(data[i + 60:i + 60 + size])) as t:
                for m in t:
                    if m.name.endswith("control") and m.isfile():
                        text = t.extractfile(m).read().decode()
                        kb = re.search(r"Installed-Size:\s*(\d+)", text)
                        return round(int(kb.group(1)) / 1024, 1) if kb else None
        i += 60 + size + size % 2
    return None


def release_files(version: str) -> dict:
    rel = ROOT / "dist" / "release" / version
    if not rel.exists():
        return {"missing": f"dist/release/{version} (pixi run release)"}
    out: dict = {"folderMiB": mib(dir_size(rel), 1)}
    desk = rel / "desktop"
    for label, pat in (("windowsInstaller", "*_x64-setup.exe"), ("windowsOfflineInstaller", "*_x64-offline-setup.exe"),
                       ("linuxDeb", "*.deb"), ("linuxAppImage", "*.AppImage")):
        hits = [p for p in sorted(desk.glob(pat)) if not (label == "windowsInstaller" and "offline" in p.name)]
        out[label] = _file(hits[0]) if hits else None
    if out.get("linuxDeb"):
        out["linuxDeb"]["installedMiB"] = _deb_installed(next(desk.glob("*.deb")))
    out["server"] = [_file(p) for p in sorted((rel / "server").glob("*.zip"))] or None
    out["web"] = [_file(p) for p in sorted((rel / "web").glob("*.zip"))] or None
    out["toolPacks"] = [_file(p) for p in sorted((rel / "tool-packs").glob("*.sgistool"))] or None
    return out


def region_packs() -> list:
    seen, out = set(), []
    for p in sorted((ROOT / "dist" / "release").glob("*/data/*.sgispack")) + sorted((ROOT / ".build" / "packs").glob("*.sgispack")):
        if p.name in seen:
            continue
        seen.add(p.name)
        meta = p.with_suffix(".json")
        title = json.loads(meta.read_text(encoding="utf-8")).get("name") if meta.exists() else None
        out.append({"file": p.name, "region": title, "MiB": mib(p.stat().st_size, 1)})
    return out


def datasets() -> list:
    out = []
    for base in sorted((ROOT / ".build" / "datasets").glob("*")):
        cur = base / "current"
        if not cur.exists():
            continue
        d = base / cur.read_text(encoding="utf-8").strip()
        if not d.exists():
            continue
        parts: dict[str, int] = {}
        for f in d.rglob("*"):
            if f.is_file():
                top = f.relative_to(d).parts[0]
                parts[top] = parts.get(top, 0) + f.stat().st_size
        out.append({"dataSet": f"{base.name} {d.name}", "MiB": mib(dir_size(d), 1),
                    "largestParts": {k: mib(v, 1) for k, v in sorted(parts.items(), key=lambda kv: -kv[1])[:8]}})
    return out


def binaries() -> dict:
    rel = ROOT / "target" / "release"
    out = {}
    for name in ("solvor-desktop", "solvor-web-api", "solvor-pack"):
        p = rel / f"{name}{EXE}"
        out[name] = mib(p.stat().st_size, 1) if p.exists() else None
    worker = ROOT / "workers" / "routing" / "dist" / target_triple()
    out["routingWorkerWithLibraries"] = mib(dir_size(worker), 1) if worker.exists() else None
    native = ROOT / "apps" / "desktop" / "src-tauri" / "native"
    if native.exists():
        files = [f for f in native.rglob("*") if f.is_file()]
        libs = [f for f in files if f.suffix.lower() in (".dll", ".so") or ".so." in f.name]
        out["nativeBundle"] = {"MiB": mib(sum(f.stat().st_size for f in files), 1), "libraries": len(libs),
                               "librariesMiB": mib(sum(f.stat().st_size for f in libs), 1),
                               "gdalDataMiB": mib(dir_size(native / "share" / "gdal"), 1),
                               "projDbMiB": mib((native / "share" / "proj" / "proj.db").stat().st_size, 1) if (native / "share" / "proj" / "proj.db").exists() else None}
    return out


def installed_windows() -> dict | None:
    """Install the Windows installer silently into a temporary folder and measure it (Windows only)."""
    if not WINDOWS:
        return None
    import shutil
    import tempfile
    import time

    hits = [p for p in sorted((ROOT / "dist" / "release" / app_version() / "desktop").glob("*_x64-setup.exe")) if "offline" not in p.name]
    if not hits:
        return {"missing": "the Windows installer"}
    d = Path(tempfile.mkdtemp(prefix="solvor-bench-size-"))
    try:
        t = time.perf_counter()
        subprocess.run([str(hits[0]), "/S", f"/D={d}"], check=True)
        secs = time.perf_counter() - t
        files = [p for p in d.rglob("*") if p.is_file()]
        total = sum(p.stat().st_size for p in files)
        data = sum(p.stat().st_size for p in files if p.relative_to(d).parts[0] == "data")
        un = d / "uninstall.exe"
        if un.exists():
            subprocess.run([str(un), "/S"], check=False)
            for _ in range(20):
                time.sleep(1)
                if not (d / "solvor-desktop.exe").exists():
                    break
        return {"installSeconds": round(secs, 1), "files": len(files), "installedMiB": mib(total, 1),
                "builtInDataMiB": mib(data, 1), "withoutDataMiB": mib(total - data, 1)}
    finally:
        shutil.rmtree(d, ignore_errors=True)


def run(quick: bool = False) -> dict:
    log("[size] artifacts")
    v = app_version()
    site = ROOT / "apps" / "site" / "dist"
    video = ROOT / "apps" / "video" / "out"
    return {
        "version": v,
        "release": release_files(v),
        "installedWindows": None if quick else installed_windows(),
        "binaries": binaries(),
        "webApp": web_code(),
        "website": {"MiB": mib(dir_size(site), 2), "pages": len(list(site.rglob("index.html")))} if site.exists() else {"missing": "apps/site/dist"},
        "dataSets": datasets(),
        "regionPacks": region_packs(),
        "video": {p.name: mib(p.stat().st_size, 1) for p in sorted(video.glob("*.mp4"))} if video.exists() else None,
    }
