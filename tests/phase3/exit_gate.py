"""Phase 3 exit gate: vector analysis and the job backbone (Windows).

    pixi run exit-gate-phase3 [--skip-build] [--db native]

1. Builds the web app, the desktop release binary and the hosted API (unless --skip-build).
2. Independent oracle (Python OGR/GEOS, not the Solvor engine): the clipped road buffer
   (primary/secondary/tertiary roads, 25 m in UTM 31N, clipped to the Delft municipality) and
   the boundary join (every clipped piece lies in Delft).
3. Hosted: the Playwright `web-phase3` project builds the chain in the Analyze panel, runs a
   batch, answers a choice prompt, replays a recipe, and cancels and retries a country-scale
   trial while panning the map. The harness samples the staging directory during the run
   (peak scratch) and checks it is empty for the trial afterwards.
4. Desktop, two launches with networking blocked (`desktop-phase3`): the same chain from the UI,
   the trial cancelled and retried, a job left running at close; after relaunch it is failed
   (`interrupted`, retryable) and its retry runs.
5. Compares web and desktop with the oracle (count exact, area within 0.1 %) and with each other
   (output digests of every chain step).
Writes docs/evidence/phase3/exit-gate.json.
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
import threading
import time
from pathlib import Path

from osgeo import gdal, ogr, osr

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "scripts"))
_spec = importlib.util.spec_from_file_location("phase1_exit_gate", HERE.parent / "phase1" / "exit_gate.py")
phase1 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(phase1)
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, write_json  # noqa: E402

gdal.UseExceptions()
EVIDENCE = ROOT / "docs" / "evidence" / "phase3" / "exit-gate.json"
OUT = ROOT / "tests" / "proof-output" / "phase3"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
HOSTED_STAGING = ROOT / ".build" / "dev-objects" / "staging"
AREA_TOLERANCE = 1e-3
ROAD_FILTER = "class IN ('primary', 'secondary', 'tertiary')"


def utm31() -> osr.SpatialReference:
    s = osr.SpatialReference()
    s.ImportFromEPSG(32631)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s


def wgs84() -> osr.SpatialReference:
    s = osr.SpatialReference()
    s.ImportFromEPSG(4326)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s


def polygonal(g: ogr.Geometry) -> ogr.Geometry | None:
    """Polygon parts of a GEOS result (drops lines/points from edge contacts)."""
    if g is None or g.IsEmpty():
        return None
    name = g.GetGeometryName()
    if name in ("POLYGON", "MULTIPOLYGON"):
        return g
    parts = [g.GetGeometryRef(i).Clone() for i in range(g.GetGeometryCount())]
    polys = [p for p in parts if p.GetGeometryName() in ("POLYGON", "MULTIPOLYGON")]
    if not polys:
        return None
    m = ogr.Geometry(ogr.wkbMultiPolygon)
    for p in polys:
        if p.GetGeometryName() == "POLYGON":
            m.AddGeometry(p)
        else:
            for i in range(p.GetGeometryCount()):
                m.AddGeometry(p.GetGeometryRef(i).Clone())
    return m


def oracle(dataset_root: Path) -> dict:
    """Expected clipped road buffer: count and area (m², UTM 31N), with plain OGR/GEOS."""
    ds = ogr.Open(str(dataset_root / "features" / "osm-delft.gpkg"))
    to_utm = osr.CoordinateTransformation(wgs84(), utm31())
    to_geo = osr.CoordinateTransformation(utm31(), wgs84())
    bl = ds.GetLayerByName("boundaries")
    bl.SetAttributeFilter("name = 'Delft' AND admin_level = 8")
    delft = None
    for f in bl:
        g = f.GetGeometryRef().Clone()
        g.Transform(to_utm)
        delft = g if delft is None else delft.Union(g)
    assert delft is not None, "no Delft municipality in the data set"
    if not delft.IsValid():
        delft = delft.MakeValid()
    roads = ds.GetLayerByName("roads")
    roads.SetAttributeFilter(ROAD_FILTER)
    buffers = 0
    count, area = 0, 0.0
    for f in roads:
        g = f.GetGeometryRef().Clone()
        g.Transform(to_utm)
        b = g.Buffer(25.0, 8)
        # The engine writes buffers in the input CRS (EPSG:4326) and clips in UTM again.
        b.Transform(to_geo)
        b.Transform(to_utm)
        buffers += 1
        piece = polygonal(b.Intersection(delft)) if b.Intersects(delft) else None
        if piece is not None and piece.GetArea() > 0:
            count += 1
            area += piece.GetArea()
    return {"buffers": buffers, "clipped": count, "clippedAreaM2": round(area, 1), "method": "OGR/GEOS in Python, EPSG:32631, 8 segments per quarter circle"}


def measure(path: str) -> dict:
    """Count, area (UTM 31N) and join values of an output file (GeoJSON or GeoPackage)."""
    ds = ogr.Open(path)
    lyr = ds.GetLayer(0)
    src = lyr.GetSpatialRef() or wgs84()
    src.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    t = osr.CoordinateTransformation(src, utm31())
    n, area, names = 0, 0.0, {}
    idx = lyr.GetLayerDefn().GetFieldIndex("j_name")
    for f in lyr:
        g = f.GetGeometryRef().Clone()
        g.Transform(t)
        n += 1
        area += g.GetArea()
        if idx >= 0:
            v = f.GetField(idx)
            names[v] = names.get(v, 0) + 1
    return {"features": n, "areaM2": round(area, 1), "joinedNames": names}


class ScratchSampler:
    """Peak size of a staging tree while a test runs."""

    def __init__(self, root: Path):
        self.root, self.peak, self.stop = root, 0, False
        self.t = threading.Thread(target=self.loop, daemon=True)
        self.t.start()

    def loop(self):
        while not self.stop:
            try:
                size = sum(f.stat().st_size for f in self.root.rglob("*") if f.is_file())
                self.peak = max(self.peak, size)
            except OSError:
                pass
            time.sleep(0.5)

    def done(self) -> int:
        self.stop = True
        self.t.join(timeout=5)
        return self.peak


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
    result = playwright("desktop-phase3", pw_env, grep) if ready else {"exit": 1, **phase1.diagnose_launch(proc, log.with_suffix(""))}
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


def compare(name: str, got: dict, want: dict) -> dict:
    rel = abs(got["areaM2"] - want["clippedAreaM2"]) / want["clippedAreaM2"]
    return {"target": name, "features": got["features"], "expected": want["clipped"], "countMatches": got["features"] == want["clipped"],
            "areaM2": got["areaM2"], "expectedAreaM2": want["clippedAreaM2"], "relativeAreaError": round(rel, 7), "areaWithinTolerance": rel <= AREA_TOLERANCE}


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
        phase1.sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
        phase1.sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)
    dataset_root = phase1.current_dataset_root()
    ev["oracle"] = want = oracle(dataset_root)
    print(json.dumps({"oracle": want}), flush=True)

    if args.db == "docker":
        phase1.sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        phase1.sh([sys.executable, "scripts/postgis_native.py", "start"])
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"),
                           cwd=ROOT, stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    facts_file = OUT / "phase3-facts.json"
    facts_file.unlink(missing_ok=True)
    try:
        if not phase1.wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start (see tests/proof-output/phase3/web-api.log)")
        pw_env = dict(env, SOLVOR_WEB_URL=API, SOLVOR_P3_OUT=str(facts_file), SOLVOR_P3_DIR=str(OUT))
        sampler = ScratchSampler(HOSTED_STAGING)
        ev["web"] = playwright("web-phase3", pw_env)
        peak = sampler.done()
        facts = json.loads(facts_file.read_text()) if facts_file.exists() else {}
        trial = facts.get("trialJob")
        left = HOSTED_STAGING / trial if trial else None
        left_bytes = sum(f.stat().st_size for f in left.rglob("*") if f.is_file()) if left and left.exists() else 0
        ev["hosted_scratch"] = {"peakBytes": peak, "budgetBytes": 4096 << 20, "withinBudget": peak <= 4096 << 20,
                                "trialStagingLeft": left_bytes > 0, "trialStagingBytesLeft": left_bytes}
    finally:
        api.terminate()
        api.wait(timeout=10)

    web = facts.get("web", {})
    checks = []
    if web.get("clipFile"):
        checks.append(compare("web clip", measure(web["clipFile"]), want))
        join = measure(web["joinFile"])
        checks.append(compare("web join", join, want))
        ev["web_join_names"] = join["joinedNames"]
    ev["web_trial"] = facts.get("webTrial")

    if not args.web_only:
        exe = ROOT / "target" / "release" / "solvor-desktop.exe"
        workspace = Path(tempfile.mkdtemp(prefix="solvor-p3-ws-"))
        exports = Path(tempfile.mkdtemp(prefix="solvor-p3-exports-"))
        try:
            # The repository build of the data set (a release folder may hold an older bundled copy).
            app_env = dict(phase1.desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports), SOLVOR_DATASET_DIR=str(dataset_root))
            d_pw = dict(pw_env, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}")
            sampler = ScratchSampler(workspace / "scratch" / "jobs")
            s1 = session(exe, app_env, "@analysis", d_pw, OUT / "desktop-analysis.log")
            s2 = session(exe, app_env, "@resume", d_pw, OUT / "desktop-resume.log")
            dpeak = sampler.done()
            facts = json.loads(facts_file.read_text()) if facts_file.exists() else {}
            d = facts.get("desktop", {})
            if d.get("clipFile"):
                checks.append(compare("desktop clip", measure(d["clipFile"]), want))
                checks.append(compare("desktop join", measure(d["joinFile"]), want))
            staging = workspace / "scratch" / "jobs"
            left = [str(p.relative_to(staging)) for p in staging.rglob("*") if p.is_file()] if staging.exists() else []
            # Workers are contained by a kill-on-close job object: none may outlive the app.
            orphan_list: list[str] = []
            for _ in range(30):  # processes of the app that just exited may take a moment to go
                out = subprocess.run(["powershell", "-NoProfile", "-Command",
                                      "Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'solvor*' -and $_.CommandLine -match 'analysis-worker' } | "
                                      "ForEach-Object { \"$($_.ProcessId) $($_.Name) $($_.CommandLine)\" }"],
                                     capture_output=True, text=True).stdout
                orphan_list = [line.strip()[:300] for line in out.splitlines() if line.strip()]
                if not orphan_list:
                    break
                time.sleep(0.5)
            orphans = len(orphan_list)
            ev["desktop"] = {
                "analysis": s1, "resume": s2, "trial": facts.get("desktopTrial"), "resumeFacts": facts.get("resume"),
                "scratch": {"peakBytes": dpeak, "withinBudget": dpeak <= 4096 << 20, "stagingFilesLeft": left},
                "orphanWorkers": orphans,
                "orphanProcesses": orphan_list,
                "digestsMatchWeb": [a.get("digest") for a in d.get("chain", [])] == [a.get("digest") for a in web.get("chain", [])],
                "webDigests": [a.get("digest") for a in web.get("chain", [])],
                "desktopDigests": [a.get("digest") for a in d.get("chain", [])],
            }
        finally:
            shutil.rmtree(workspace, ignore_errors=True)
            shutil.rmtree(exports, ignore_errors=True)
    ev["checks"] = checks
    ok = (ev["web"]["exit"] == 0 and checks and all(c["countMatches"] and c["areaWithinTolerance"] for c in checks)
          and ev["hosted_scratch"]["withinBudget"] and not ev["hosted_scratch"]["trialStagingLeft"])
    if not args.web_only:
        dsk = ev["desktop"]
        ok = (ok and dsk["analysis"].get("exit") == 0 and dsk["resume"].get("exit") == 0 and dsk["digestsMatchWeb"]
              and dsk["scratch"]["withinBudget"] and dsk["orphanWorkers"] == 0)
    ev["passed"] = bool(ok)
    write_json(EVIDENCE, ev)
    print(json.dumps({"passed": ev["passed"], "checks": checks}, indent=1))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
