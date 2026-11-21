"""Phase 5 exit gate: terrain, water and 3D (Windows).

    pixi run exit-gate-phase5 [--skip-build] [--db native] [--web-only]

1. Builds the web app, the desktop release binary and the hosted API (unless --skip-build).
2. Independent oracles (GDAL/NumPy/OGR in Python, not the Solvor engine):
   - contours of the Fiesole DEM (Copernicus GLO-30) at 25 m: lines per level and their lengths
     in UTM 32N, and the elevation range;
   - an elevation profile: bilinear values at the returned sample points;
   - hillshade: an analytic plane, and gdaldem on the same resampled grid as Solvor's result;
   - drainage: the Phase 0 GRASS r.watershed results on the synthetic valley (accumulation
     21·(r+1), basin 441 cells = 44 100 m², stream 200 m);
   - 3D: a building with a mapped height and one with storeys only (heights from the data set).
3. Hosted (`web-phase5`) and desktop with networking blocked (`desktop-phase5`, one session):
   sources, profile, contours, hillshade and slope, hydrology, and the 3D scene with terrain
   and buildings from local resources only; interaction frame times and memory before, during
   and after 3D (GPU resources dropped when leaving).
Writes docs/evidence/phase5/exit-gate.json.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
from osgeo import gdal, ogr, osr

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "scripts"))
_spec = importlib.util.spec_from_file_location("phase1_exit_gate", HERE.parent / "phase1" / "exit_gate.py")
phase1 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(phase1)
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, write_json  # noqa: E402

gdal.UseExceptions()
EVIDENCE = ROOT / "docs" / "evidence" / "phase5" / "exit-gate.json"
OUT = ROOT / "tests" / "proof-output" / "phase5"
RASTERS = ROOT / "fixtures" / "small" / "raster"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
FIESOLE = RASTERS / "dem_firenze_fiesole.tif"
VALLEY = RASTERS / "synthetic_valley_dem.tif"
INTERVAL = 25.0


def srs(epsg: int) -> osr.SpatialReference:
    s = osr.SpatialReference()
    s.ImportFromEPSG(epsg)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s


def contour_oracle() -> dict:
    """GDAL contours of the native grid, lengths in UTM 32N, per level."""
    ds = gdal.Open(str(FIESOLE))
    drv = ogr.GetDriverByName("Memory")
    mem = drv.CreateDataSource("c")
    lyr = mem.CreateLayer("c", srs(4326), ogr.wkbLineString)
    lyr.CreateField(ogr.FieldDefn("id", ogr.OFTInteger))
    lyr.CreateField(ogr.FieldDefn("elev", ogr.OFTReal))
    band = ds.GetRasterBand(1)
    gdal.ContourGenerateEx(band, lyr, options=[f"LEVEL_INTERVAL={INTERVAL}", "LEVEL_BASE=0", "ID_FIELD=0", "ELEV_FIELD=1"])
    t = osr.CoordinateTransformation(srs(4326), srs(32632))
    levels: dict[float, list] = {}
    for f in lyr:
        g = f.GetGeometryRef().Clone()
        g.Transform(t)
        e = f.GetField("elev")
        levels.setdefault(e, [0.0, 0])
        levels[e][0] += g.Length()
        levels[e][1] += 1
    a = band.ReadAsArray()
    return {"levels": {str(k): {"lengthM": round(v[0], 3), "lines": v[1]} for k, v in sorted(levels.items())},
            "totalLengthM": round(sum(v[0] for v in levels.values()), 3), "range": [min(levels), max(levels)],
            "demRangeM": [float(a.min()), float(a.max())], "method": "gdal.ContourGenerateEx, lengths in EPSG:32632"}


def bilinear(path: Path, pts: list) -> list:
    ds = gdal.Open(str(path))
    gt = ds.GetGeoTransform()
    a = ds.GetRasterBand(1).ReadAsArray().astype("float64")
    out = []
    for lon, lat in pts:
        fx, fy = (lon - gt[0]) / gt[1] - 0.5, (lat - gt[3]) / gt[5] - 0.5
        c0, r0 = int(np.floor(fx)), int(np.floor(fy))
        if c0 < 0 or r0 < 0 or c0 + 1 >= a.shape[1] or r0 + 1 >= a.shape[0]:
            out.append(None)
            continue
        tx, ty = fx - c0, fy - r0
        v = a[r0, c0] * (1 - tx) * (1 - ty) + a[r0, c0 + 1] * tx * (1 - ty) + a[r0 + 1, c0] * (1 - tx) * ty + a[r0 + 1, c0 + 1] * tx * ty
        out.append(float(v))
    return out


def gdaldem_like(ours: str) -> dict:
    """gdaldem hillshade on the DEM warped onto the grid of Solvor's result (bilinear)."""
    o = gdal.Open(ours)
    gt, w, h = o.GetGeoTransform(), o.RasterXSize, o.RasterYSize
    bounds = (gt[0], gt[3] + gt[5] * h, gt[0] + gt[1] * w, gt[3])
    warped = gdal.Warp("/vsimem/fiesole-utm.tif", str(FIESOLE), dstSRS=o.GetProjection(), outputBounds=bounds, width=w, height=h,
                       resampleAlg="bilinear", outputType=gdal.GDT_Float32, dstNodata=-9999)
    hs = gdal.DEMProcessing("/vsimem/hs.tif", warped, "hillshade", azimuth=315, altitude=45)
    b = hs.GetRasterBand(1).ReadAsArray().astype("float64")
    a = o.GetRasterBand(1).ReadAsArray().astype("float64")
    nd = o.GetRasterBand(1).GetNoDataValue()
    ok = (a != nd) & (b > 0)
    diff = np.abs(1 + 254 * a[ok] / 255 - b[ok])
    return {"comparedCells": int(ok.sum()), "maxDifference": float(diff.max()) if ok.any() else None, "meanDifference": float(diff.mean()) if ok.any() else None}


def make_plane(path: Path) -> dict:
    """z = 100 + 0.2·x + 0.1·y (m), 10 m cells, UTM 32N; analytic hillshade at azimuth 315°, altitude 45°."""
    w, h = 60, 40
    drv = gdal.GetDriverByName("GTiff")
    ds = drv.Create(str(path), w, h, 1, gdal.GDT_Float32)
    ds.SetGeoTransform((600000, 10, 0, 4850000, 0, -10))
    ds.SetProjection(srs(32632).ExportToWkt())
    rr, cc = np.mgrid[0:h, 0:w]
    z = 100 + 0.2 * (cc * 10) + 0.1 * ((h - rr) * 10)
    b = ds.GetRasterBand(1)
    b.WriteArray(z.astype("float32"))
    b.SetNoDataValue(-9999)
    b.SetUnitType("m")
    ds = None
    az, alt = np.radians(315), np.radians(45)
    cos_i = (-0.2 * np.sin(az) * np.cos(alt) - 0.1 * np.cos(az) * np.cos(alt) + np.sin(alt)) / np.sqrt(1 + 0.05)
    return {"hillshade": float(255 * cos_i), "slopeDeg": float(np.degrees(np.arctan(np.hypot(0.2, 0.1))))}


def building_oracle(dataset_root: Path) -> dict:
    ds = ogr.Open(str(dataset_root / "features" / "osm-delft.gpkg"))
    lyr = ds.GetLayerByName("buildings")
    lyr.SetSpatialFilterRect(4.355, 52.008, 4.362, 52.014)
    mapped, est = None, None
    for f in lyr:
        g = f.GetGeometryRef()
        h, v = f.GetField("height"), f.GetField("levels")
        a = g.GetArea()
        if h is not None and (mapped is None or a > mapped[0]):
            p = g.PointOnSurface()
            mapped = (a, {"fid": f.GetFID(), "height": h, "levels": v, "point": [p.GetX(), p.GetY()]})
        elif h is None and v is not None and (est is None or a > est[0]):
            p = g.PointOnSurface()
            est = (a, {"fid": f.GetFID(), "levels": v, "estimatedM": v * 3, "point": [p.GetX(), p.GetY()]})
    return {"mapped": mapped[1], "estimated": est[1]}


def playwright(project: str, env: dict) -> dict:
    report = OUT / f"playwright-{project}.json"
    report.unlink(missing_ok=True)
    t0 = time.time()
    r = phase1.sh(["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project, "--reporter=list,json"],
                  env=dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report)), check=False)
    data = json.loads(report.read_text()) if report.exists() else {}
    tests = [{"title": s["title"], "status": (t.get("results") or [{}])[-1].get("status")}
             for su in data.get("suites", []) for s in su.get("specs", []) for t in s.get("tests", [])]
    st = data.get("stats", {})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "expected": st.get("expected"), "unexpected": st.get("unexpected"), "tests": tests}


def check_target(name: str, f: dict, want: dict) -> dict:
    """Compare one target's facts with the oracles."""
    c: dict = {}
    lv = {str(float(x["elev"])): x for x in f.get("contours", {}).get("levels", [])}
    wl = want["contours"]["levels"]
    c["contourLevels"] = sorted(lv) == sorted(wl)
    c["contourLengths"] = bool(lv) and all(abs(lv[k]["lengthM"] - wl[k]["lengthM"]) <= 1e-6 * max(1.0, wl[k]["lengthM"]) + 1e-3 for k in wl if k in lv)
    c["contourRange"] = f.get("contours", {}).get("elevationRange") == want["contours"]["range"]
    prof = f.get("profile") or {}
    samples = prof.get("samples", [])
    ref = bilinear(FIESOLE, [[s["lon"], s["lat"]] for s in samples])
    c["profileValues"] = bool(samples) and all((s["elevationM"] is None and r is None) or (s["elevationM"] is not None and r is not None and abs(s["elevationM"] - r) < 1e-3) for s, r in zip(samples, ref))
    d = [s["distanceM"] for s in samples]
    c["profileInterval"] = bool(d) and all(abs((b - a) - prof.get("intervalM", 0)) < 1e-3 for a, b in zip(d[:-2], d[1:-1]))
    if f.get("hillshadeFile"):
        g = gdaldem_like(f["hillshadeFile"])
        c["hillshadeVsGdaldem"] = {**g, "matches": g["maxDifference"] is not None and g["maxDifference"] <= 1.0}
    c["planeHillshade"] = f.get("planeHillshade") is not None and abs(f["planeHillshade"] - want["plane"]["hillshade"]) < 1e-3
    c["planeSlope"] = f.get("planeSlope") is not None and abs(f["planeSlope"] - want["plane"]["slopeDeg"]) < 1e-3
    hy = dict(f.get("hydro", {}))
    if hy.get("accFile") and os.path.exists(hy["accFile"]):
        # Read the exported accumulation raster: AOI cell (r, c) is grid (r + 1, c + 1).
        a = gdal.Open(hy["accFile"])
        acc, flag = a.GetRasterBand(1).ReadAsArray(), a.GetRasterBand(2).ReadAsArray()
        hy["floor"] = [float(acc[r + 1, 11]) for r in range(21)]
        hy["clippedCells"] = int((flag[1:22, 1:22] == 1).sum())
    g = want["grass"]
    c["valleyAccumulation"] = hy.get("floor") == [float(x) for x in g["accumulation_floor"]]
    c["valleyBasin"] = hy.get("basinCells") == g["basin_cells"] and abs((hy.get("basinAreaM2") or 0) - 44_100.0) < 1e-6
    c["valleyStream"] = hy.get("links") == 1 and abs((hy.get("streamLengthM") or 0) - g["stream_length_m"]) < 1e-6
    c["valleyClippedFlag"] = hy.get("clippedUpstream") is True and hy.get("clippedCells") == g["aoi_cells_flagged_clipped_upstream"]
    c["conservation"] = hy.get("balanced") is True
    c["spillToDisk"] = hy.get("diskBacked") is True and hy.get("diskDigestEqual") is True
    v3 = f.get("view3d", {})
    b = want["buildings"]
    c["terrainLocal"] = v3.get("terrainTiles", 0) > 0 and v3.get("externalRequests") == []
    c["extrusions"] = v3.get("extrudedFeatures", 0) > 0
    c["mappedHeight"] = v3.get("mappedText", "").startswith(f"Height {b['mapped']['height']:g} m (mapped)")
    c["estimatedHeight"] = f"about {b['estimated']['estimatedM']:g} m" in v3.get("estimatedText", "")
    mem = v3.get("memory", {})
    c["memoryRecovered"] = mem.get("during") is not None and mem.get("after") is not None and mem["after"] < mem["during"]
    c["resourcesDropped"] = v3.get("afterLeave", {}).get("terrain") is None and v3.get("afterLeave", {}).get("extrusionLayer") is False and v3.get("afterLeave", {}).get("terrainSource") is False
    return c


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--db", choices=["docker", "native"], default=os.environ.get("SOLVOR_EXIT_GATE_DB", "docker"))
    ap.add_argument("--web-only", action="store_true")
    args = ap.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    env = native_env()
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}
    if not args.skip_build:
        phase1.sh(["pnpm", "--filter", "@solvor/web", "run", "build"], env=env)
        if not args.web_only:
            phase1.sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
        phase1.sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)
    dataset_root = phase1.current_dataset_root()
    plane = OUT / "plane-dem.tif"
    want = {
        "contours": contour_oracle(),
        "plane": make_plane(plane),
        "grass": json.loads((ROOT / "docs/evidence/phase0/hydrology-proof.json").read_text())["dev_environment"]["synthetic_valley"]["validation"],
        "buildings": building_oracle(dataset_root),
    }
    ev["oracle"] = {k: v for k, v in want.items() if k != "grass"}
    ev["oracle"]["grass"] = {k: want["grass"][k] for k in ("accumulation_floor", "basin_cells", "stream_length_m", "aoi_cells_flagged_clipped_upstream")}
    print(json.dumps({"oracle": {"contourTotalM": want["contours"]["totalLengthM"], "range": want["contours"]["range"], "buildings": want["buildings"]}}), flush=True)
    facts_file = OUT / "phase5-facts.json"
    facts_file.write_text("{}", encoding="utf-8")
    to_geo = osr.CoordinateTransformation(srs(32632), srs(4326))
    plane_ll = list(to_geo.TransformPoint(600300.0, 4849800.0)[:2])
    outlet_ll = list(to_geo.TransformPoint(600105.0, 4850005.0)[:2])
    pw = dict(env, SOLVOR_WEB_URL=API, SOLVOR_P5_OUT=str(facts_file), SOLVOR_P5_DIR=str(OUT), SOLVOR_P5_PLANE=str(plane),
              SOLVOR_P5_BUILDINGS=json.dumps(want["buildings"]), SOLVOR_P5_PLANE_LONLAT=json.dumps(plane_ll), SOLVOR_P5_OUTLET=json.dumps(outlet_ll))
    if args.db == "docker":
        phase1.sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        phase1.sh([sys.executable, "scripts/postgis_native.py", "start"])
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"),
                           cwd=ROOT, stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    try:
        if not phase1.wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start")
        ev["web"] = playwright("web-phase5", pw)
    finally:
        api.terminate()
        api.wait(timeout=10)
    facts = json.loads(facts_file.read_text(encoding="utf-8"))
    checks = {"web": check_target("web", facts.get("web", {}), want)}
    ev["web3d"] = facts.get("web", {}).get("view3d")
    if not args.web_only:
        exe = ROOT / "target" / "release" / "solvor-desktop.exe"
        workspace = Path(tempfile.mkdtemp(prefix="solvor-p5-ws-"))
        exports = Path(tempfile.mkdtemp(prefix="solvor-p5-exports-"))
        try:
            app_env = dict(phase1.desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports), SOLVOR_DATASET_DIR=str(dataset_root))
            d_pw = dict(pw, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}")
            log = OUT / "desktop.log"
            proc = phase1.launch_app(exe, app_env, ROOT, log)
            ready = phase1.wait_cdp(proc)
            ev["desktop"] = playwright("desktop-phase5", d_pw) if ready else {"exit": 1, **phase1.diagnose_launch(proc, log.with_suffix(""))}
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
            facts = json.loads(facts_file.read_text(encoding="utf-8"))
            checks["desktop"] = check_target("desktop", facts.get("desktop", {}), want)
            ev["desktop3d"] = facts.get("desktop", {}).get("view3d")
            w, d = facts.get("web", {}).get("digests"), facts.get("desktop", {}).get("digests")
            checks["parity"] = {"web": w, "desktop": d, "equal": bool(w) and w == d}
        finally:
            shutil.rmtree(workspace, ignore_errors=True)
            shutil.rmtree(exports, ignore_errors=True)
    checks = json.loads(json.dumps(checks, default=lambda o: o.item() if hasattr(o, "item") else str(o)))
    ev["checks"] = checks

    def good(v) -> bool:
        if isinstance(v, dict):
            if "matches" in v or "equal" in v:
                return v.get("matches", v.get("equal")) is True
            return all(good(x) for x in v.values())
        return v is True

    ok = ev["web"]["exit"] == 0 and good(checks["web"])
    if not args.web_only:
        ok = ok and ev["desktop"].get("exit") == 0 and good(checks["desktop"]) and good(checks["parity"])
    ev["passed"] = bool(ok)
    write_json(EVIDENCE, json.loads(json.dumps(ev, default=lambda o: o.item() if hasattr(o, "item") else str(o))))
    print(json.dumps({"passed": ev["passed"], "checks": checks}, indent=1, default=str))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
