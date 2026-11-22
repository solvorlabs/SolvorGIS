"""Assemble the versioned native bundle for this target triple and measure pack sizes.

    pixi run python scripts/native_bundle.py [--out DIR]

* core bundle: gdal.dll (or libgdal), cairo.dll and freetype.dll (map print and export, Phase 7)
  and their non-system shared-library closure, GDAL_DATA, and PROJ data (proj.db) — shipped with
  the desktop shell.
* optional packs: the GDAL plugins for Arrow/Parquet and OpenJPEG plus whatever they add
  beyond the core closure — measured to decide pack boundaries (decision 0002).
Writes <out>/bundle-manifest.json and docs/evidence/phase0/native-sizes.json.
"""

from __future__ import annotations

import argparse
import io
import json
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import ROOT, conda_prefix, library_prefix, msvc_environment, sha256_file, target_triple, write_json  # noqa: E402

SYSTEM_PREFIXES = ("api-ms-win-", "ext-ms-", "kernel32", "user32", "advapi32", "ws2_32", "ole32", "oleaut32",
                   "shell32", "gdi32", "crypt32", "bcrypt", "ntdll", "msvcrt", "ucrtbase", "secur32", "wldap32",
                   "normaliz", "comdlg32", "winmm", "version", "shlwapi", "rpcrt4", "iphlpapi", "dbghelp",
                   "psapi", "userenv", "setupapi", "cfgmgr32", "wintrust", "imm32", "comctl32", "winspool",
                   "msimg32", "dwrite", "d2d1", "windowscodecs", "opengl32", "dnsapi", "mswsock", "netapi32",
                   "powrprof", "dxgi", "d3d11", "ncrypt", "mpr")


def deps_windows(dll: Path, env) -> list[str]:
    dumpbin = shutil.which("dumpbin", path=env.get("PATH") or env.get("Path"))
    out = subprocess.check_output([dumpbin, "/nologo", "/dependents", str(dll)], text=True, env=env)
    return [l.strip() for l in out.splitlines() if l.strip().lower().endswith(".dll")]


def closure(roots: list[Path], bindir: Path, env) -> dict[str, Path]:
    found: dict[str, Path] = {}
    pending = list(roots)
    while pending:
        cur = pending.pop()
        key = cur.name.lower()
        if key in found:
            continue
        found[key] = cur
        for name in deps_windows(cur, env):
            low = name.lower()
            if low.startswith(SYSTEM_PREFIXES) or low in found:
                continue
            cand = bindir / name
            if cand.exists():
                pending.append(cand)
    return found


def zipped_size(paths: list[Path]) -> int:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for p in paths:
            z.write(p, p.name)
    return buf.tell()


def summarize(files: dict[str, Path]) -> dict:
    paths = sorted(files.values(), key=lambda p: p.name.lower())
    return {"files": len(paths), "bytes": sum(p.stat().st_size for p in paths), "zip_bytes": zipped_size(paths),
            "names": [p.name for p in paths]}


def main() -> None:
    if sys.platform != "win32":
        raise SystemExit("native_bundle.py currently implements the Windows closure walk; "
                         "Linux/macOS use ldd/otool in Phase 0 CI (not yet run)")
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=Path, default=ROOT / "apps" / "desktop" / "src-tauri" / "native")
    args = ap.parse_args()
    env = msvc_environment()
    lib = library_prefix(conda_prefix())
    bindir = lib / "bin"
    plugins = lib / "lib" / "gdalplugins"

    core = closure([bindir / "gdal.dll", bindir / "cairo.dll", bindir / "freetype.dll"], bindir, env)
    plugin_sets = {}
    for label, pattern in (("arrow-parquet", "*arquet*.dll"), ("jpeg2000-openjpeg", "*JP2OpenJPEG*.dll")):
        roots = sorted(plugins.glob(pattern))
        if label == "arrow-parquet":
            roots += sorted(plugins.glob("*Arrow*.dll"))
        full = closure(roots, bindir, env)
        extra = {k: v for k, v in full.items() if k not in core}
        plugin_sets[label] = {"plugins": [p.name for p in roots], **summarize(extra)}

    proj_db = lib / "share" / "proj" / "proj.db"
    gdal_data = lib / "share" / "gdal"
    data_bytes = proj_db.stat().st_size + sum(p.stat().st_size for p in gdal_data.rglob("*") if p.is_file())

    # Assemble the core bundle for the desktop shell.
    out = args.out
    if out.exists():
        shutil.rmtree(out)
    (out / "share" / "proj").mkdir(parents=True)
    for p in core.values():
        shutil.copy2(p, out / p.name)
    shutil.copy2(proj_db, out / "share" / "proj" / "proj.db")
    shutil.copytree(gdal_data, out / "share" / "gdal")
    files = sorted(p for p in out.rglob("*") if p.is_file())
    manifest = {
        "component": "native-core",
        "target": target_triple(),
        "gdal_closure_root": "gdal.dll",
        "closure_roots": ["gdal.dll", "cairo.dll", "freetype.dll"],
        "files": [{"path": p.relative_to(out).as_posix(), "bytes": p.stat().st_size, "sha256": sha256_file(p)}
                  for p in files],
        "total_bytes": sum(p.stat().st_size for p in files),
    }
    write_json(out / "bundle-manifest.json", manifest)

    report = {
        "target": target_triple(),
        "source_environment": "pixi default (conda-forge), see pixi.lock",
        "core_gdal_closure": summarize(core),
        "core_data_bytes": data_bytes,
        "optional_increments": plugin_sets,
        "core_bundle_total_bytes": manifest["total_bytes"],
    }
    write_json(ROOT / "docs" / "evidence" / "phase0" / "native-sizes.json", report)
    mib = lambda b: round(b / 1048576, 1)  # noqa: E731
    print(json.dumps({"core_dlls_mib": mib(report["core_gdal_closure"]["bytes"]),
                      "core_dlls_zip_mib": mib(report["core_gdal_closure"]["zip_bytes"]),
                      "core_bundle_mib": mib(manifest["total_bytes"]),
                      **{k: {"mib": mib(v["bytes"]), "zip_mib": mib(v["zip_bytes"]), "files": v["files"]}
                         for k, v in plugin_sets.items()}}, indent=1))


if __name__ == "__main__":
    main()
