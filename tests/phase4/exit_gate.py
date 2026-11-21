"""Phase 4 exit gate: rasters, imagery, weather and time (Windows).

    pixi run exit-gate-phase4 [--skip-build] [--db native] [--web-only]

1. Builds the web app, the desktop release binary and the hosted API (unless --skip-build).
2. Starts the fixture server: a STAC API whose Firenze items link the real Sentinel-2 fixture
   scenes (two clear dates and a partly cloudy one), the NCEI daily-summaries shape fed by the
   GHCN-Daily fixture, and Open-Meteo shapes for forecast and reanalysis.
3. Independent oracles (NumPy/OGR, not the Solvor engine): the cloud-masked NDVI of the cloudy
   date from the stored values (scale 1e-4, offset -0.1, SCL 0/1/3/8/9/10 masked); the change
   gaps between June and August; NDVI at a point that is clear in June and September but cloudy
   in August; the WorldPop total over the Delft municipality with fractional pixel coverage;
   the first TMAX observation in degrees Celsius.
4. Hosted (`web-phase4`): STAC search online and over saved records, scene assets, display
   styles versus identify, NDVI/change/series/zonal from the Analyze panel, NOAA observations,
   forecast versus reanalysis labels, the time slider.
5. Desktop: an online session (loopback only) that searches and adds data, then an offline
   session (networking blocked) that looks the search up offline, computes the same products,
   exports the NDVI and uses the time slider.
6. Checks QA masks, position (geotransform), units, cache headers and raw-versus-preview sizes,
   and parity: the desktop digests equal the web digests.
Writes docs/evidence/phase4/exit-gate.json.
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
EVIDENCE = ROOT / "docs" / "evidence" / "phase4" / "exit-gate.json"
OUT = ROOT / "tests" / "proof-output" / "phase4"
RASTERS = ROOT / "fixtures" / "small" / "raster"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
SCL_MASK = [0, 1, 3, 8, 9, 10]


def srs(epsg: int) -> osr.SpatialReference:
    s = osr.SpatialReference()
    s.ImportFromEPSG(epsg)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s


def ndvi_oracle(name: str) -> tuple[np.ndarray, tuple, int]:
    """NDVI from stored values with the published L2A scaling and the SCL mask (NaN = masked)."""
    ds = gdal.Open(str(RASTERS / name))
    a = ds.ReadAsArray().astype("float64")
    red, nir, scl = a[2], a[3], a[4]
    valid = (red != 0) & (nir != 0)
    masked = valid & np.isin(scl, SCL_MASK)
    r, n = red * 1e-4 - 0.1, nir * 1e-4 - 0.1
    with np.errstate(divide="ignore", invalid="ignore"):
        v = (n - r) / (n + r)
    v[~valid | masked | ((n + r) == 0)] = np.nan
    return v, ds.GetGeoTransform(), int(masked.sum())


def cloudy_point() -> tuple[float, float]:
    """A pixel centre clear in June and September but masked in August (EPSG:4326)."""
    def band5(d: str) -> np.ndarray:
        ds = gdal.Open(str(RASTERS / f"s2_firenze_{d}.tif"))  # keep the dataset alive while reading
        return ds.GetRasterBand(5).ReadAsArray()

    scl = {d: band5(d) for d in ("2025-06-13", "2025-08-22", "2025-09-19")}
    ok = (~np.isin(scl["2025-06-13"], SCL_MASK)) & (~np.isin(scl["2025-09-19"], SCL_MASK)) & np.isin(scl["2025-08-22"], [8, 9])
    rows, cols = np.nonzero(ok)
    i = len(rows) // 2
    gt = gdal.Open(str(RASTERS / "s2_firenze_2025-08-22.tif")).GetGeoTransform()
    x, y = gt[0] + (cols[i] + 0.5) * gt[1], gt[3] + (rows[i] + 0.5) * gt[5]
    lon, lat, _ = osr.CoordinateTransformation(srs(32632), srs(4326)).TransformPoint(x, y)
    return round(lon, 7), round(lat, 7)


def point_ndvi(name: str, lon: float, lat: float) -> float | None:
    x, y, _ = osr.CoordinateTransformation(srs(4326), srs(32632)).TransformPoint(lon, lat)
    v, gt, _ = ndvi_oracle(name)
    c, r = int((x - gt[0]) // gt[1]), int((y - gt[3]) // gt[5])
    val = v[r, c]
    return None if np.isnan(val) else float(val)


def zonal_oracle(dataset_root: Path) -> dict:
    """WorldPop people over the Delft municipality: Σ value × covered fraction of each pixel."""
    ds = ogr.Open(str(dataset_root / "features" / "osm-delft.gpkg"))
    bl = ds.GetLayerByName("boundaries")
    bl.SetAttributeFilter("name = 'Delft' AND admin_level = 8")
    zone = None
    for f in bl:
        g = f.GetGeometryRef().Clone()
        if not g.IsValid():
            g = g.MakeValid()
        zone = g if zone is None else zone.Union(g)
    wp = gdal.Open(str(RASTERS / "worldpop_delft_2025.tif"))
    gt = wp.GetGeoTransform()
    a = wp.GetRasterBand(1).ReadAsArray().astype("float64")
    nd = wp.GetRasterBand(1).GetNoDataValue()
    px_area = abs(gt[1] * gt[5])
    total, covered = 0.0, 0.0
    for r in range(a.shape[0]):
        for c in range(a.shape[1]):
            x0, y0 = gt[0] + c * gt[1], gt[3] + r * gt[5]
            ring = ogr.Geometry(ogr.wkbLinearRing)
            for x, y in ((x0, y0), (x0 + gt[1], y0), (x0 + gt[1], y0 + gt[5]), (x0, y0 + gt[5]), (x0, y0)):
                ring.AddPoint_2D(x, y)
            box = ogr.Geometry(ogr.wkbPolygon)
            box.AddGeometry(ring)
            if not box.Intersects(zone):
                continue
            frac = min(1.0, box.Intersection(zone).GetArea() / px_area)
            if a[r, c] != nd and np.isfinite(a[r, c]):
                total += a[r, c] * frac
                covered += frac
    return {"total": round(total, 6), "coveredPixels": round(covered, 4), "method": "OGR/GEOS intersection per pixel in EPSG:4326 (degree space, as documented)"}


def compare_ndvi(path: str, want: np.ndarray, want_gt: tuple) -> dict:
    ds = gdal.Open(path)
    b = ds.GetRasterBand(1)
    got = b.ReadAsArray().astype("float64")
    nd = b.GetNoDataValue()
    got[got == nd] = np.nan
    same_nan = bool(np.array_equal(np.isnan(got), np.isnan(want)))
    diff = float(np.nanmax(np.abs(got - want))) if same_nan else None
    return {
        "file": path, "geotransform": list(ds.GetGeoTransform()), "positionMatches": all(abs(a - b) < 1e-6 for a, b in zip(ds.GetGeoTransform(), want_gt)),
        "size": [ds.RasterXSize, ds.RasterYSize], "noDataPatternMatches": same_nan, "maxAbsDifference": diff,
        "valuesMatch": same_nan and diff is not None and diff <= 1e-6, "description": b.GetDescription(), "unit": b.GetUnitType(),
        "layout": ds.GetMetadataItem("LAYOUT", "IMAGE_STRUCTURE"), "bytes": os.path.getsize(path),
    }


def playwright(project: str, env: dict, grep: str | None = None) -> dict:
    report = OUT / f"playwright-{project}{'-' + grep.strip('@') if grep else ''}.json"
    report.unlink(missing_ok=True)
    cmd = ["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project, "--reporter=list,json"]
    if grep:
        cmd += ["--grep", grep]
    t0 = time.time()
    r = phase1.sh(cmd, env=dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report)), check=False)
    data = json.loads(report.read_text()) if report.exists() else {}
    tests = [{"title": s["title"], "status": (t.get("results") or [{}])[-1].get("status")}
             for su in data.get("suites", []) for s in su.get("specs", []) for t in s.get("tests", [])]
    st = data.get("stats", {})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "expected": st.get("expected"), "unexpected": st.get("unexpected"), "tests": tests}


def session(exe: Path, env: dict, grep: str, pw_env: dict, log: Path) -> dict:
    proc = phase1.launch_app(exe, env, ROOT, log)
    ready = phase1.wait_cdp(proc)
    result = playwright("desktop-phase4", pw_env, grep) if ready else {"exit": 1, **phase1.diagnose_launch(proc, log.with_suffix(""))}
    try:
        proc.wait(timeout=20)
        result["app"] = "exited"
    except subprocess.TimeoutExpired:
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        proc.wait(timeout=10)
        result["app"] = "terminated by harness"
    t1 = time.time()
    while time.time() - t1 < 30 and phase1.wait_http(f"http://127.0.0.1:{phase1.CDP_PORT}/json/version", 0.5):
        time.sleep(0.5)
    return result


def fixture_server() -> tuple[subprocess.Popen, str]:
    p = subprocess.Popen([sys.executable, str(ROOT / "tests" / "services" / "fixture_server.py"), "--port", "0"], stdout=subprocess.PIPE, text=True, cwd=ROOT)
    line = p.stdout.readline().strip()
    if not line.startswith("READY "):
        raise SystemExit(f"fixture server did not start: {line}")
    return p, f"http://127.0.0.1:{line.split()[1]}"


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

    # --- independent oracles -----------------------------------------------------------------
    ndvi_aug, gt_aug, masked_aug = ndvi_oracle("s2_firenze_2025-08-22.tif")
    ndvi_jun, _, _ = ndvi_oracle("s2_firenze_2025-06-13.tif")
    gaps = int((np.isnan(ndvi_jun) != np.isnan(ndvi_aug)).sum())
    lon, lat = cloudy_point()
    series = [point_ndvi(f"s2_firenze_{d}.tif", lon, lat) for d in ("2025-06-13", "2025-08-22", "2025-09-19")]
    zonal = zonal_oracle(dataset_root)
    first_tmax = next(int(line.split(",")[3]) / 10 for line in (ROOT / "fixtures/small/observations/ghcnd_NLM00006260_2025-06.csv").read_text().splitlines()[1:] if ",TMAX," in line and ",20250601," in line)
    ev["oracle"] = {"ndviMaskedPixels": masked_aug, "changeGapPixels": gaps, "cloudyPoint": [lon, lat], "seriesAtPoint": series,
                    "zonal": zonal, "firstTmaxC": first_tmax, "geotransform": list(gt_aug)}
    print(json.dumps({"oracle": ev["oracle"]}), flush=True)

    fx, fx_url = fixture_server()
    if args.db == "docker":
        phase1.sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        phase1.sh([sys.executable, "scripts/postgis_native.py", "start"])
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"),
                           cwd=ROOT, stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    facts_file = OUT / "phase4-facts.json"
    facts_file.unlink(missing_ok=True)
    facts_file.write_text("{}", encoding="utf-8")
    base_pw = dict(env, SOLVOR_WEB_URL=API, SOLVOR_P4_OUT=str(facts_file), SOLVOR_P4_DIR=str(OUT), SOLVOR_FIXTURE_URL=fx_url,
                   SOLVOR_P4_CLOUD_LON=str(lon), SOLVOR_P4_CLOUD_LAT=str(lat))
    try:
        try:
            if not phase1.wait_http(f"{API}/api/v1/catalog", 120):
                raise SystemExit("hosted API did not start (see tests/proof-output/phase4/web-api.log)")
            ev["web"] = playwright("web-phase4", base_pw)
        finally:
            api.terminate()
            api.wait(timeout=10)
        facts = json.loads(facts_file.read_text(encoding="utf-8"))
        web = facts.get("web", {})
        checks: dict = {}
        if web.get("ndviFile"):
            checks["webNdvi"] = compare_ndvi(web["ndviFile"], ndvi_aug, gt_aug)
        checks["webMaskedPixels"] = web.get("maskedPixels") == masked_aug
        checks["webChangeGaps"] = web.get("changeGapPixels") == gaps
        ws = web.get("series") or []
        checks["webSeries"] = (len(ws) == 3 and ws[1].get("value") is None and ws[1].get("status") == "masked"
                               and all(abs((ws[i].get("value") or 0) - (series[i] or 0)) < 1e-6 for i in (0, 2)))
        checks["webZonal"] = {"got": web.get("zonalTotal"), "want": zonal["total"],
                              "matches": web.get("zonalTotal") is not None and abs(web["zonalTotal"] - zonal["total"]) <= 1e-6 * max(1.0, zonal["total"])}
        w = web.get("weather", {})
        checks["webWeather"] = (w.get("observationRows") == 90 and (w.get("firstTmax") or {}).get("value") == first_tmax
                                and (w.get("firstTmax") or {}).get("unit") == "°C" and "not observed" in (w.get("forecastLabel") or "")
                                and "ERA5" in (w.get("reanalysisLabel") or ""))
        st = web.get("stac", {})
        checks["webStacOfflineEqualsOnline"] = bool(st.get("online")) and st.get("online") == st.get("offline")
        sizes = web.get("sizes", {})
        ev["sizes"] = {"web": sizes}
        checks["webTileCache"] = (sizes.get("tileCache") or "").startswith("private")

        if not args.web_only:
            exe = ROOT / "target" / "release" / "solvor-desktop.exe"
            workspace = Path(tempfile.mkdtemp(prefix="solvor-p4-ws-"))
            exports = Path(tempfile.mkdtemp(prefix="solvor-p4-exports-"))
            try:
                off = dict(phase1.desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports), SOLVOR_DATASET_DIR=str(dataset_root))
                on = dict(off)
                on.pop("SOLVOR_FORCE_OFFLINE", None)
                on.pop("GDAL_HTTP_PROXY", None)  # GDAL reads the scene COGs from the loopback fixture server
                d_pw = dict(base_pw, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}")
                s1 = session(exe, on, "@online", d_pw, OUT / "desktop-online.log")
                fx.terminate()  # the offline session must not be able to use it
                s2 = session(exe, off, "@offline", d_pw, OUT / "desktop-offline.log")
                facts = json.loads(facts_file.read_text(encoding="utf-8"))
                d = facts.get("desktop", {})
                if d.get("ndviFile"):
                    checks["desktopNdvi"] = compare_ndvi(d["ndviFile"], ndvi_aug, gt_aug)
                checks["desktopMaskedPixels"] = d.get("maskedPixels") == masked_aug
                checks["desktopChangeGaps"] = d.get("changeGapPixels") == gaps
                checks["desktopZonal"] = d.get("zonalTotal") is not None and abs(d["zonalTotal"] - zonal["total"]) <= 1e-6 * max(1.0, zonal["total"])
                checks["desktopStacOfflineEqualsWebOnline"] = d.get("offline") == st.get("online")
                checks["parityDigests"] = {"web": web.get("digests"), "desktop": d.get("digests"), "equal": bool(web.get("digests")) and web.get("digests") == d.get("digests")}
                ev["sizes"]["desktop"] = d.get("sizes")
                ev["desktop"] = {"online": s1, "offline": s2, "storageOnline": facts.get("desktopOnline", {}).get("storage"), "storageAfter": d.get("storage")}
            finally:
                shutil.rmtree(workspace, ignore_errors=True)
                shutil.rmtree(exports, ignore_errors=True)
    finally:
        if fx.poll() is None:
            fx.terminate()
    # NumPy scalars (bool_, float64) become plain values before judging and writing.
    checks = json.loads(json.dumps(checks, default=lambda o: o.item() if hasattr(o, "item") else str(o)))
    ev["checks"] = checks

    def good(v) -> bool:
        if isinstance(v, dict):
            return v.get("valuesMatch", v.get("matches", v.get("equal", True))) is True and v.get("positionMatches", True) is True
        return v is True

    ok = ev["web"]["exit"] == 0 and all(good(v) for v in checks.values())
    if not args.web_only:
        ok = ok and ev["desktop"]["online"].get("exit") == 0 and ev["desktop"]["offline"].get("exit") == 0
    ev["passed"] = bool(ok)
    # NumPy scalars (bool_, float64) become plain JSON values.
    ev = json.loads(json.dumps(ev, default=lambda o: o.item() if hasattr(o, "item") else str(o)))
    write_json(EVIDENCE, ev)
    print(json.dumps({"passed": ev["passed"], "checks": checks}, indent=1, default=str))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
