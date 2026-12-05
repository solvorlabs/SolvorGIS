"""Cartography gate: comparison, cartography, charts and print (Windows).

    pixi run gate-cartography [--skip-build] [--db native] [--web-only] [--no-installer]

1. Builds the web app and the hosted API, and the signed desktop installer (unless --skip-build;
   --no-installer uses the release binary instead of a clean install).
2. Hosted (`cartography-web`): a linked imagery comparison of two Sentinel-2 dates (sync, no echo,
   drag-follow, unlinked mode, restore from the project, stacked on a narrow screen), a chart
   that filters the map with the source chart unfiltered and a second chart showing the
   filtered total, the style editor and its legend, an A3 layout and every export format, and
   the style/legend handoffs.
3. Desktop from a clean per-user install (`cartography-desktop`), PATH limited to the Windows system
   folders, networking blocked, bundled data set: the same flow.
4. Independent readers (`cartography-readers`): PDF.js parses and renders each PDF, the browser's SVG
   engine renders each SVG. pypdf and ElementTree read the page size and content; GDAL reads the
   rasters (size, DPI, bands and alpha) and the GeoTIFF (EPSG:3857, extent from the layout's
   centre, scale and frame computed here, not by Solvor).
5. Parity: the hosted and desktop scenes for the same inputs have the same digest and the PNG
   exports are pixel-identical.
Writes .build/evidence/cartography/gate.json.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
from osgeo import gdal

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "scripts"))
_spec = importlib.util.spec_from_file_location("core_gate", HERE.parent / "core" / "gate.py")
core = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(core)
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, desktop_dataset_root, write_json  # noqa: E402

gdal.UseExceptions()
EVIDENCE = ROOT / ".build" / "evidence" / "cartography" / "gate.json"
OUT = ROOT / "tests" / "proof-output" / "cartography"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
PT_PER_MM = 72 / 25.4
EARTH_R = 6378137.0


def sha256(p: Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def playwright(project: str, env: dict) -> dict:
    report = OUT / f"playwright-{project}.json"
    e = dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report))
    t0 = time.time()
    r = core.sh(["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project, "--reporter=list,json"], env=e, check=False)
    data = json.loads(report.read_text(encoding="utf-8")) if report.exists() else {}
    tests = []
    for suite in data.get("suites", []):
        for spec in suite.get("specs", []):
            for t in spec.get("tests", []):
                res = (t.get("results") or [{}])[-1]
                tests.append({"title": spec["title"], "status": res.get("status"), "ms": res.get("duration"),
                              "error": ((res.get("error") or {}).get("message") or "")[:1500] or None})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "tests": tests}


def bundled_dataset() -> Path:
    """The data set folder the installer bundles (the plain installer copy when one was built)."""
    return desktop_dataset_root()


def system_only_env() -> dict:
    """The environment of a clean machine: no pixi/conda/GDAL on PATH."""
    sysroot = os.environ.get("SystemRoot", r"C:\Windows")
    keep = {k: v for k, v in os.environ.items() if k.upper() in (
        "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "COMSPEC", "PATHEXT",
        "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS", "USERNAME", "COMPUTERNAME", "HOMEDRIVE", "HOMEPATH",
        "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMDATA", "SYSTEMDRIVE")}
    keep["PATH"] = os.pathsep.join([str(Path(sysroot) / "System32"), sysroot])
    return keep


# ------------------------------------------------------------------ independent oracles

def frame_of(layout: dict) -> dict:
    """Map frame of a layout (page minus margins) and its Web Mercator extent, from the layout's
    centre and scale: 1 mm on the page is scale/1000 m on the ground at the centre, which is
    scale/1000/cos(lat) Web Mercator metres."""
    w, h = layout["page"]["widthMm"], layout["page"]["heightMm"]
    t, r, b, l = layout["map"]["margins"]
    fw, fh = w - l - r, h - t - b
    lon, lat = layout["map"]["center"]
    cx = EARTH_R * math.radians(lon)
    cy = EARTH_R * math.log(math.tan(math.pi / 4 + math.radians(lat) / 2))
    m_per_mm = layout["map"]["scale"] / 1000 / math.cos(math.radians(lat))
    return {"frameMm": [fw, fh], "extent3857": [cx - fw / 2 * m_per_mm, cy - fh / 2 * m_per_mm, cx + fw / 2 * m_per_mm, cy + fh / 2 * m_per_mm],
            "mercPerMm": m_per_mm}


def px(mm: float, dpi: float) -> int:
    return round(mm / 25.4 * dpi)


def png_dpi(p: Path) -> float | None:
    data = p.read_bytes()
    i = data.find(b"pHYs")
    if i < 0:
        return None
    x, _, unit = struct.unpack(">IIB", data[i + 4:i + 13])
    return round(x * 0.0254, 2) if unit == 1 else None


def jpeg_dpi(p: Path) -> float | None:
    data = p.read_bytes()
    i = data.find(b"JFIF\x00")
    if i < 0:
        return None
    unit, x, _ = struct.unpack(">BHH", data[i + 7:i + 12])
    return float(x) if unit == 1 else (round(x * 2.54, 2) if unit == 2 else None)


def check_pdf(p: Path, layout: dict, title: str) -> dict:
    import pypdf
    try:
        pypdf.overwrite_configuration(pypdf.Configuration(stream_parsing_work_maximum_count=200_000_000))
    except Exception:  # older pypdf: default limits
        pass
    r = pypdf.PdfReader(str(p))
    page = r.pages[0]
    box = [float(v) for v in page.mediabox]
    want = [layout["page"]["widthMm"] * PT_PER_MM, layout["page"]["heightMm"] * PT_PER_MM]
    try:
        text = page.extract_text() or ""
        text_error = None
    except Exception as e:  # noqa: BLE001
        text, text_error = "", f"{type(e).__name__}: {e}"
    raw = page.get_contents().get_data() if page.get_contents() is not None else b""
    ops = {op: raw.count(f" {op}\n".encode()) for op in ("re", "l", "c", "f", "S", "m")}
    meta = r.metadata or {}
    return {"reader": f"pypdf {pypdf.__version__}", "pages": len(r.pages), "mediaBoxPt": box, "expectedPt": want,
            "pageMatches": len(r.pages) == 1 and abs(box[2] - box[0] - want[0]) < 0.05 and abs(box[3] - box[1] - want[1]) < 0.05,
            "titleInText": title in text, "osmInText": "OpenStreetMap" in text, "textError": text_error,
            "pathOps": ops, "vector": ops["m"] + ops["l"] + ops["c"] > 1000,
            "subject": str(meta.get("/Subject") or ""), "title": str(meta.get("/Title") or "")}


def check_svg(p: Path, layout: dict, title_chars: int) -> dict:
    root = ET.parse(p).getroot()
    def mm(v: str) -> float | None:
        for unit, k in (("pt", 1 / PT_PER_MM), ("mm", 1.0), ("in", 25.4), ("cm", 10.0)):
            if v.endswith(unit):
                return float(v[:-len(unit)]) * k
        return None
    w, h = mm(root.get("width", "")), mm(root.get("height", ""))
    ns = "{http://www.w3.org/2000/svg}"
    paths = len(root.findall(f".//{ns}path"))
    uses = len(root.findall(f".//{ns}use"))
    return {"reader": "Python ElementTree", "widthMm": w, "heightMm": h,
            "pageMatches": w is not None and h is not None and abs(w - layout["page"]["widthMm"]) < 0.01 and abs(h - layout["page"]["heightMm"]) < 0.01,
            "paths": paths, "glyphUses": uses, "vector": paths > 1000 and uses >= title_chars}


def check_raster(p: Path, layout: dict, dpi: float, kind: str) -> dict:
    ds = gdal.Open(str(p))
    w, h = ds.RasterXSize, ds.RasterYSize
    bands = ds.RasterCount
    if kind == "geotiff":
        fr = frame_of(layout)
        want = (px(fr["frameMm"][0], dpi), px(fr["frameMm"][1], dpi))
    else:
        want = (px(layout["page"]["widthMm"], dpi), px(layout["page"]["heightMm"], dpi))
    out: dict = {"reader": f"GDAL {gdal.__version__} ({ds.GetDriver().ShortName})", "size": [w, h], "expected": list(want), "bands": bands,
                 "sizeMatches": (w, h) == want}
    if kind in ("png", "geotiff"):
        alpha = ds.GetRasterBand(bands).GetColorInterpretation() == gdal.GCI_AlphaBand
        a = ds.GetRasterBand(bands).ReadAsArray()
        out["alpha"] = {"band": alpha, "min": int(a.min()), "max": int(a.max())}
    if kind == "png":
        out["dpi"] = png_dpi(p)
    if kind == "jpeg":
        out["dpi"] = jpeg_dpi(p)
        arr = ds.GetRasterBand(1).ReadAsArray(0, 0, 8, 8)
        out["background"] = int(arr.mean())
    if kind == "geotiff":
        fr = frame_of(layout)
        gt = ds.GetGeoTransform()
        srs = ds.GetSpatialRef()
        srs.AutoIdentifyEPSG()
        e = fr["extent3857"]
        res = fr["mercPerMm"] * 25.4 / dpi
        # The frame is rounded to whole pixels: compare the origin and the pixel size.
        out.update({"epsg": srs.GetAuthorityCode(None), "geotransform": list(gt), "expectedOrigin": [e[0], e[3]], "expectedRes": res,
                    "originErrorM": max(abs(gt[0] - e[0]), abs(gt[3] - e[3])),
                    "resRelError": max(abs(gt[1] - res), abs(-gt[5] - res)) / res,
                    "extentMatches": srs.GetAuthorityCode(None) == "3857" and max(abs(gt[0] - e[0]), abs(gt[3] - e[3])) < res and max(abs(gt[1] - res), abs(-gt[5] - res)) / res < 2e-3,
                    "metadata": ds.GetMetadataItem("SOLVOR_SCENE")})
    out["dpiMatches"] = kind == "geotiff" or abs((out.get("dpi") or 0) - dpi) < 0.6
    ds = None
    return out


def check_target(f: dict) -> dict:
    """All checks for one target's facts (comparison, chart, style, print files, handoffs)."""
    c = f.get("comparison") or {}
    ch = f.get("chart") or {}
    pr = f.get("print") or {}
    layout = pr.get("layout") or {}
    files = {k: Path(v) for k, v in (pr.get("files") or {}).items()}
    title = next((e.get("text") for e in layout.get("elements", []) if e.get("type") == "title"), "") or ""
    dpi = float(pr.get("dpi") or 150)
    out: dict = {
        "comparison": {
            "panesShowTheirDate": c.get("styles", {}).get("left") == [["u-lyr-s2-june-raster", "visible"], ["u-lyr-s2-sept-raster", "none"]]
            and c.get("styles", {}).get("right") == [["u-lyr-s2-june-raster", "none"], ["u-lyr-s2-sept-raster", "visible"]],
            "followsWithoutEcho": (c.get("moveEvents") or {}).get("rightFollow") == 1 and (c.get("moveEvents") or {}).get("leftFollow") == 0,
            "restored": (c.get("saved") or {}).get("linked") is False and (c.get("saved") or {}).get("active") == "right",
        },
        "chart": {
            "mapFiltered": bool((ch.get("map") or {}).get("allHouse")) and (ch.get("map") or {}).get("rendered", 0) > 0,
            "filteredTotalMatchesOracle": f"{ch.get('oracleTotal', -1):,} features" in (ch.get("filteredTotal") or ""),
            "accessibleTable": (ch.get("tableRows") or 0) > 3,
        },
        "files": {},
    }
    for k, p in files.items():
        if not p.exists():
            out["files"][k] = {"exists": False}
            continue
        if k == "pdf":
            v = check_pdf(p, layout, title)
            v["matches"] = v["pageMatches"] and v["vector"] and v["titleInText"] and v["osmInText"] and v["subject"] == f"solvor-scene:{pr.get('previewDigest')}"
        elif k == "svg":
            v = check_svg(p, layout, len(title.replace(" ", "")))
            v["matches"] = v["pageMatches"] and v["vector"]
        else:
            v = check_raster(p, layout, dpi, k)
            ok = v["sizeMatches"] and v["dpiMatches"]
            if k == "png":
                # RGBA kept; an opaque page covers every pixel.
                ok = ok and v["bands"] == 4 and v["alpha"]["band"] and v["alpha"]["min"] == 255
            if k == "jpeg":
                ok = ok and v["bands"] == 3 and v["background"] > 200
            if k == "geotiff":
                ok = ok and v["bands"] == 4 and v["alpha"]["band"] and v["alpha"]["min"] == 255 and v["extentMatches"] and v.get("metadata") == pr.get("previewDigest")
            v["matches"] = bool(ok)
        v["sha256"] = sha256(p)
        v["bytes"] = p.stat().st_size
        out["files"][k] = v
    out["files"]["allFormats"] = sorted(k for k in files) == sorted(["pdf", "svg", "png", "jpeg", "geotiff"])
    rd = f.get("readers") or {}
    out["readers"] = {
        "pdfjs": (rd.get("pdf") or {}).get("pages") == 1 and abs((rd.get("pdf") or {}).get("widthPt", 0) - layout.get("page", {}).get("widthMm", 0) * PT_PER_MM) < 0.05
        and (rd.get("pdf") or {}).get("inkRatio", 0) > 0.2 and bool((rd.get("pdf") or {}).get("hasTitle")) and bool((rd.get("pdf") or {}).get("hasOsm")),
        "browserSvg": not (rd.get("svg") or {}).get("parseError", True) and (rd.get("svg") or {}).get("inkRatio", 0) > 0.2,
    }
    ho = f.get("handoff") or {}
    try:
        style = json.loads(Path(ho.get("style", "")).read_text(encoding="utf-8"))
        legend = ET.parse(ho.get("legend", "")).getroot()
        out["handoff"] = {"style": style.get("format") == "solvor-style" and any(l.get("style") for l in style.get("layers", [])),
                          "legend": legend.tag.endswith("svg") and "OpenStreetMap" in Path(ho["legend"]).read_text(encoding="utf-8"),
                          "attribution": style.get("attribution")}
    except Exception as e:  # noqa: BLE001
        out["handoff"] = {"error": str(e)}
    out["previewMatchesExport"] = pr.get("previewDigest") == (f.get("apiExport") or {}).get("digest")
    return out


def good(v) -> bool:
    """True when every boolean check below `v` is true (a `matches` key decides its own dict)."""
    if isinstance(v, dict):
        if "error" in v:
            return False
        if "matches" in v:
            return v["matches"] is True
        return all(good(x) for x in v.values() if isinstance(x, (bool, dict)))
    return v is True


# ------------------------------------------------------------------ run

def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--db", choices=["docker", "native"], default=os.environ.get("SOLVOR_GATE_DB", "native"))
    ap.add_argument("--web-only", action="store_true")
    ap.add_argument("--no-installer", action="store_true", help="run the release binary instead of a clean install")
    args = ap.parse_args()
    if OUT.exists():
        shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir(parents=True, exist_ok=True)
    env = native_env()
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}
    if not args.skip_build:
        core.sh(["pnpm", "--filter", "@solvor/web", "run", "build"], env=env)
        core.sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)
        if not args.web_only:
            if args.no_installer:
                core.sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
            else:
                # package.py records its own installer evidence; a build-only run must not replace
                # the full installer evidence, so keep that file as it was.
                inst = ROOT / ".build" / "evidence" / "proofs" / "installer.json"
                kept = inst.read_bytes() if inst.exists() else None
                try:
                    core.sh([sys.executable, "apps/desktop/package.py", "--no-install-test"], env=env)
                finally:
                    if kept is not None:
                        inst.write_bytes(kept)
    root = core.current_dataset_root()
    ev["dataset"] = f"{root.parent.name}/{root.name}"
    facts_file = OUT / "cartography-facts.json"
    facts_file.write_text("{}", encoding="utf-8")
    pw = dict(env, SOLVOR_WEB_URL=API, SOLVOR_CARTOGRAPHY_OUT=str(facts_file), SOLVOR_CARTOGRAPHY_DIR=str(OUT))

    # Hosted.
    if args.db == "docker":
        core.sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        core.sh([sys.executable, "scripts/postgis_native.py", "start"])
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"),
                           cwd=ROOT, stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    try:
        if not core.wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start")
        ev["web"] = playwright("cartography-web", pw)
    finally:
        api.terminate()
        api.wait(timeout=10)

    # Desktop: a clean per-user install, system PATH only, networking blocked.
    install_dir: Path | None = None
    if not args.web_only:
        workspace = Path(tempfile.mkdtemp(prefix="solvor-p7-ws-"))
        exports = OUT / "desktop-exports"
        exports.mkdir(parents=True, exist_ok=True)
        try:
            if args.no_installer:
                exe, cwd, base = ROOT / "target" / "release" / "solvor-desktop.exe", ROOT, dict(env, SOLVOR_DATASET_DIR=str(root))
                ev["install"] = {"mode": "release binary (--no-installer)"}
            else:
                installer = sorted((ROOT / "target" / "release" / "bundle" / "nsis").glob("*-setup.exe"))[-1]
                install_dir = Path(tempfile.mkdtemp(prefix="solvor-install-"))
                subprocess.run([str(installer), "/S", f"/D={install_dir}"], check=True)
                exe, cwd, base = install_dir / "solvor-desktop.exe", install_dir, system_only_env()
                ev["install"] = {"mode": "NSIS per-user silent install into an empty folder", "installer": installer.name, "installerSha256": sha256(installer),
                                 "cairoBundled": (install_dir / "cairo.dll").exists() or (install_dir / "native" / "cairo.dll").exists(),
                                 "datasetBundled": (install_dir / "data" / bundled_dataset().parent.name / bundled_dataset().name / "catalog.json").exists(),
                                 "env": "PATH = Windows system folders only; fresh workspace; networking blocked"}
            app_env = dict(core.desktop_env(base, workspace), SOLVOR_EXPORT_DIR=str(exports))
            log = OUT / "desktop.log"
            proc = core.launch_app(exe, app_env, cwd, log)
            ready = core.wait_cdp(proc)
            d_pw = dict(pw, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{core.CDP_PORT}")
            ev["desktop"] = playwright("cartography-desktop", d_pw) if ready else {"exit": 1, **core.diagnose_launch(proc, log.with_suffix(""))}
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        finally:
            shutil.rmtree(workspace, ignore_errors=True)
            if install_dir is not None:
                un = install_dir / "uninstall.exe"
                if un.exists():
                    subprocess.run([str(un), "/S"], check=False)
                    for _ in range(20):
                        time.sleep(1)
                        if not (install_dir / "solvor-desktop.exe").exists():
                            break
                ev.setdefault("install", {})["uninstalledCleanly"] = not any(p.is_file() for p in install_dir.rglob("*")) if install_dir.exists() else True
                shutil.rmtree(install_dir, ignore_errors=True)

    # Independent readers over every target's files.
    ev["readers"] = playwright("cartography-readers", pw)
    facts = json.loads(facts_file.read_text(encoding="utf-8"))
    checks = {t: check_target(facts.get(t, {})) for t in (["web"] if args.web_only else ["web", "desktop"])}
    if not args.web_only:
        w, d = facts.get("web", {}), facts.get("desktop", {})
        wf, df = checks["web"]["files"], checks["desktop"]["files"]
        def pixels(p: str | None) -> str | None:
            if not p or not Path(p).exists():
                return None
            ds = gdal.Open(p)
            a = np.stack([ds.GetRasterBand(i + 1).ReadAsArray() for i in range(ds.RasterCount)])
            return hashlib.sha256(a.tobytes()).hexdigest()
        checks["parity"] = {
            "sceneDigest": {"web": (w.get("print") or {}).get("previewDigest"), "desktop": (d.get("print") or {}).get("previewDigest")},
            "apiDigest": {"web": (w.get("apiExport") or {}).get("digest"), "desktop": (d.get("apiExport") or {}).get("digest")},
            "pngPixels": {"web": pixels((w.get("print") or {}).get("files", {}).get("png")), "desktop": pixels((d.get("print") or {}).get("files", {}).get("png"))},
            "geotiffPixels": {"web": pixels((w.get("print") or {}).get("files", {}).get("geotiff")), "desktop": pixels((d.get("print") or {}).get("files", {}).get("geotiff"))},
            "pdfBytesEqual": (wf.get("pdf") or {}).get("sha256") == (df.get("pdf") or {}).get("sha256"),
            "desktopExternalRequests": d.get("externalRequests"),
        }
        par = checks["parity"]
        par["equal"] = bool(par["sceneDigest"]["web"]) and par["sceneDigest"]["web"] == par["sceneDigest"]["desktop"] \
            and par["apiDigest"]["web"] == par["apiDigest"]["desktop"] and par["pngPixels"]["web"] == par["pngPixels"]["desktop"] \
            and par["geotiffPixels"]["web"] == par["geotiffPixels"]["desktop"] and d.get("externalRequests") == []
    ev["facts"] = facts
    ev["checks"] = checks
    ok = ev["web"]["exit"] == 0 and ev["readers"]["exit"] == 0 and good(checks["web"])
    if not args.web_only:
        ok = ok and ev["desktop"].get("exit") == 0 and good(checks["desktop"]) and checks["parity"]["equal"]
        if not args.no_installer:
            ok = ok and ev["install"].get("cairoBundled") and ev["install"].get("datasetBundled") and ev["install"].get("uninstalledCleanly")
    ev["passed"] = bool(ok)
    ev["navigationTest"] = "pending: the final navigation test needs human participants (docs/release/navigation-test.md)"
    write_json(EVIDENCE, json.loads(json.dumps(ev, default=lambda o: o.item() if hasattr(o, "item") else str(o))))
    print(json.dumps({"passed": ev["passed"], "web": ev["web"]["exit"], "desktop": (ev.get("desktop") or {}).get("exit"), "readers": ev["readers"]["exit"],
                      "checks": checks}, indent=1, default=str)[:12000])
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
