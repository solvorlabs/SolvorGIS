"""Core gate: hosted web + desktop (network blocked) workflow tests and parity.

    pixi run python tests/gates/core/gate.py [--skip-build]

1. Builds the web app and the desktop release binary (unless --skip-build).
2. Starts PostGIS (docker compose) and the hosted API serving the built web app + data set.
   `--db native` uses scripts/postgis_native.py instead (Windows runners cannot run Linux images).
3. Runs the Playwright `web` project (MAP-01..03, OUT-04, save/reopen, narrow shared map).
4. Launches the desktop app twice with a fresh workspace, WebView2 remote debugging and the
   network blocked (dead proxy + DNS failure + GDAL proxy): session 1 edits and closes the app,
   session 2 reopens the project and captures parity queries.
5. Compares desktop (local adapter) and hosted (API) results for identical queries.
Writes .build/evidence/core/gate.json.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

import numpy as np
from osgeo import gdal

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, write_json  # noqa: E402

gdal.UseExceptions()
EVIDENCE = ROOT / ".build" / "evidence" / "core" / "gate.json"
OUT = ROOT / "tests" / "proof-output" / "core"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
CDP_PORT = 9333
PARITY_CASES = [
    {"datasetLogicalId": "osm.buildings", "predicate": "intersects",
     "geometry": {"type": "Polygon", "coordinates": [[[4.3560, 52.0100], [4.3610, 52.0100], [4.3610, 52.0130], [4.3560, 52.0130], [4.3560, 52.0100]]]}},
    {"datasetLogicalId": "osm.buildings", "predicate": "within",
     "geometry": {"type": "Polygon", "coordinates": [[[4.3560, 52.0100], [4.3610, 52.0100], [4.3610, 52.0130], [4.3560, 52.0130], [4.3560, 52.0100]]]}},
    {"datasetLogicalId": "osm.pois", "predicate": "dwithin", "distanceM": 150,
     "geometry": {"type": "Point", "coordinates": [4.3584, 52.0118]}},
    {"datasetLogicalId": "osm.roads", "predicate": "intersects",
     "geometry": {"type": "LineString", "coordinates": [[4.350, 52.005], [4.365, 52.015]]}},
]


def sh(cmd, env=None, check=True, **kw):
    exe = shutil.which(cmd[0], path=(env or os.environ).get("PATH")) or cmd[0]
    print("+", " ".join(str(c) for c in cmd), flush=True)
    return subprocess.run([exe, *cmd[1:]], env=env, cwd=ROOT, check=check, **kw)


def wait_http(url: str, timeout: float) -> bool:
    t0 = time.time()
    while time.time() - t0 < timeout:
        try:
            with urllib.request.urlopen(url, timeout=2) as r:
                if r.status < 500:
                    return True
        except Exception:
            time.sleep(0.5)
    return False


def expected_elevation(dataset_root: Path, lon: float, lat: float) -> float:
    """Independent bilinear sample (numpy) of the DEM at a point, for the desktop UI check."""
    ds = gdal.Open(str(dataset_root / "elevation" / "dem.tif"))
    gt = ds.GetGeoTransform()
    a = ds.GetRasterBand(1).ReadAsArray().astype("float64")
    px = (lon - gt[0]) / gt[1] - 0.5
    py = (lat - gt[3]) / gt[5] - 0.5
    x0, y0 = int(np.floor(px)), int(np.floor(py))
    fx, fy = px - x0, py - y0
    v = (a[y0, x0] * (1 - fx) + a[y0, x0 + 1] * fx) * (1 - fy) + (a[y0 + 1, x0] * (1 - fx) + a[y0 + 1, x0 + 1] * fx) * fy
    return round(float(v), 2)


def playwright(project: str, env: dict, grep: str | None = None) -> dict:
    report = OUT / f"playwright-{project}{'-' + grep.strip('@') if grep else ''}.json"
    e = dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report))
    cmd = ["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project,
           "--reporter=list,json"]
    if grep:
        cmd += ["--grep", grep]
    t0 = time.time()
    r = sh(cmd, env=e, check=False)
    data = json.loads(report.read_text()) if report.exists() else {}
    stats = data.get("stats", {})
    tests = []
    for suite in data.get("suites", []):
        for spec in suite.get("specs", []):
            for t in spec.get("tests", []):
                res = (t.get("results") or [{}])[-1]
                tests.append({"title": spec["title"], "status": res.get("status"), "ms": res.get("duration")})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "expected": stats.get("expected"),
            "unexpected": stats.get("unexpected"), "tests": tests}


def desktop_env(base: dict, workspace: Path) -> dict:
    env = dict(base)
    env["SOLVOR_WORKSPACE_DIR"] = str(workspace)
    env["SOLVOR_FORCE_OFFLINE"] = "1"
    env["SOLVOR_NO_TOUR"] = "1"  # the automatic product tour would cover the UI under test
    env["SOLVOR_TEST_SESSION"] = "1"  # stored basemaps only: gate sessions never load online maps
    env["GDAL_HTTP_PROXY"] = "127.0.0.1:9"
    env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = (
        f"--remote-debugging-port={CDP_PORT} --proxy-server=http://127.0.0.1:9 --proxy-bypass-list=<-loopback> "
        '--host-resolver-rules="MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE *.localhost"')
    return env


CDP_WAIT_S = 180  # a cold CI runner starts WebView2 slowly the first time


def launch_app(exe: Path, env: dict, cwd: Path, log: Path) -> subprocess.Popen:
    """Start the desktop app with its stdout/stderr captured to `log`."""
    log.parent.mkdir(parents=True, exist_ok=True)
    proc = subprocess.Popen([str(exe)], env=env, cwd=cwd, stdout=open(log, "w"), stderr=subprocess.STDOUT)
    # Keep the WebView2 variable for the diagnostics (to show what the app was given).
    proc.solvor_env = {k: v for k, v in env.items() if k.startswith("WEBVIEW2_")}  # type: ignore[attr-defined]
    return proc


def wait_cdp(proc: subprocess.Popen, timeout: float = CDP_WAIT_S) -> bool:
    t0 = time.time()
    while time.time() - t0 < timeout:
        if proc.poll() is not None:
            return False
        if wait_http(f"http://127.0.0.1:{CDP_PORT}/json/version", 2):
            return True
    return False


def diagnose_launch(proc: subprocess.Popen, prefix: Path) -> dict:
    """Why the WebView2 debugging endpoint did not come up: exit code, WebView2 processes and
    their command lines, and a screenshot of the desktop (CDP screenshots need the endpoint)."""
    info: dict = {"error": "CDP endpoint not reachable", "app_exit_code": proc.poll(), "app_log": prefix.with_suffix(".log").name}
    ps = (
        "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'msedgewebview2|solvor' } | "
        "ForEach-Object { \"$($_.ProcessId) $($_.Name) $($_.CommandLine)\" }; "
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; "
        "$b = [System.Windows.Forms.SystemInformation]::VirtualScreen; "
        "$img = New-Object System.Drawing.Bitmap $b.Width, $b.Height; "
        "$g = [System.Drawing.Graphics]::FromImage($img); $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $img.Size); "
        f"$img.Save('{prefix.with_suffix('.png')}')"
    )
    r = subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True, text=True, timeout=60)
    info["processes"] = [line[:400] for line in r.stdout.splitlines() if line.strip()][:20]
    if r.stderr.strip():
        info["diagnostic_errors"] = r.stderr.strip()[:500]
    # Why the endpoint is missing: did the WebView2 browser process get the debugging flag, what
    # does it listen on, and do Edge/WebView2 policies (which can forbid remote debugging) apply?
    ps2 = (
        "$b = Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -notmatch '--type=' -and $_.CommandLine -match 'solvor-desktop' }; "
        "foreach ($p in $b) { \"browser $($p.ProcessId) debugflag=$($p.CommandLine -match 'remote-debugging-port') "
        "args=$(($p.CommandLine -split ' ' | Where-Object { $_ -match 'remote-debugging|proxy|host-resolver' }) -join ' ')\" }; "
        "$ids = (Get-Process msedgewebview2,solvor-desktop -ErrorAction SilentlyContinue).Id; "
        "Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $ids -contains $_.OwningProcess } | "
        "ForEach-Object { \"listen $($_.LocalAddress):$($_.LocalPort) pid=$($_.OwningProcess)\" }; "
        r"foreach ($k in 'HKLM:\SOFTWARE\Policies\Microsoft\Edge','HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2',"
        r"'HKCU:\SOFTWARE\Policies\Microsoft\Edge','HKLM:\SOFTWARE\WOW6432Node\Policies\Microsoft\Edge') { "
        "if (Test-Path $k) { $v = Get-ItemProperty $k | Select-Object * -ExcludeProperty PS*; \"policy $k $($v | ConvertTo-Json -Compress)\" } }; "
        "\"env WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS\""
    )
    try:
        r2 = subprocess.run(["powershell", "-NoProfile", "-Command", ps2], capture_output=True, text=True, timeout=60, env=dict(os.environ, **{k: v for k, v in getattr(proc, "solvor_env", {}).items()}))
        info["webview_debugging"] = [line[:600] for line in r2.stdout.splitlines() if line.strip()][:30]
        if r2.stderr.strip():
            info["webview_debugging_errors"] = r2.stderr.strip()[:500]
    except subprocess.TimeoutExpired:
        info["webview_debugging"] = ["timed out"]
    try:
        tail = prefix.with_suffix(".log").read_text(encoding="utf-8", errors="replace").splitlines()[-40:]
    except OSError:
        tail = []
    info["app_log_tail"] = tail
    # Also in the job log, so CI failures can be read without downloading artifacts.
    print("=== desktop launch diagnostics ===", flush=True)
    print(json.dumps(info, indent=1), flush=True)
    return info


def run_desktop_session(exe: Path, env: dict, grep: str, pw_env: dict, cwd: Path = ROOT) -> dict:
    t0 = time.time()
    prefix = OUT / f"desktop-{grep.strip('@')}"
    proc = launch_app(exe, env, cwd, prefix.with_suffix(".log"))
    ready = wait_cdp(proc)
    startup = round(time.time() - t0, 2)
    result = playwright("desktop", pw_env, grep) if ready else {"exit": 1, **diagnose_launch(proc, prefix)}
    try:
        proc.wait(timeout=20)
        closed = "exited"
    except subprocess.TimeoutExpired:
        # Kill the whole tree (WebView2 browser/renderer processes are children of the app).
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        proc.wait(timeout=10)
        closed = "terminated by harness"
    # Wait until the debugging endpoint is gone so the next session cannot attach to this one.
    t1 = time.time()
    while time.time() - t1 < 30 and wait_http(f"http://127.0.0.1:{CDP_PORT}/json/version", 0.5):
        time.sleep(0.5)
    result.update({"cdp_ready_seconds": startup, "app": closed})
    return result


def current_dataset_root() -> Path:
    p = ROOT / ".build" / "datasets" / "solvor-delft"
    return p / (p / "current").read_text().strip()


def feature_store(dataset_root: Path) -> str:
    """GDAL path of the data set's feature GeoPackage, as its catalog names it. Hosted data sets
    keep it in a seekable zip (features/osm-<region>.gpkg.zip), installer copies as a plain file."""
    cat = json.loads((dataset_root / "catalog.json").read_text(encoding="utf-8"))
    rel = next(d["features"]["path"] for d in cat["datasets"] if d.get("features", {}).get("path"))
    path = dataset_root / rel
    return f"/vsizip/{path.as_posix()}/{path.stem}" if path.suffix == ".zip" else str(path)


def desktop_playwright_env(pw_env: dict, dataset_root: Path, parity_out: Path | None) -> dict:
    """Environment for the Playwright `desktop` project (CDP endpoint, independent expectations)."""
    z = expected_elevation(dataset_root, 4.3571, 52.0116)
    e = dict(pw_env, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{CDP_PORT}",
             SOLVOR_EXPECTED=json.dumps({"elevation": {"lngLat": [4.3571, 52.0116], "m": z}}))
    if parity_out is not None:
        e.update(SOLVOR_PARITY_OUT=str(parity_out), SOLVOR_PARITY_CASES=json.dumps(PARITY_CASES))
    return e


def run_offline_workflow(exe: Path, app_env: dict, pw_env: dict, dataset_root: Path,
                         parity_out: Path | None = None, cwd: Path = ROOT) -> dict:
    """Two desktop sessions on a fresh workspace with the network blocked: edit + close, relaunch + reopen."""
    workspace = Path(tempfile.mkdtemp(prefix="solvor-desktop-ws-"))
    d_pw = desktop_playwright_env(pw_env, dataset_root, parity_out)
    try:
        s1 = run_desktop_session(exe, desktop_env(app_env, workspace), "@session1", d_pw, cwd)
        s2 = run_desktop_session(exe, desktop_env(app_env, workspace), "@session2", d_pw, cwd)
    finally:
        shutil.rmtree(workspace, ignore_errors=True)
    return {"session1": s1, "session2": s2, "expected_elevation_m": json.loads(d_pw["SOLVOR_EXPECTED"])["elevation"]["m"],
            "passed": s1.get("exit") == 0 and s2.get("exit") == 0}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--desktop-only", action="store_true", help="skip the web project (debugging)")
    ap.add_argument("--db", choices=["docker", "native"], default=os.environ.get("SOLVOR_GATE_DB", "docker"),
                    help="PostGIS from docker compose (default) or scripts/postgis_native.py (Windows CI)")
    args = ap.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    env = native_env()
    evidence: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}

    if not args.skip_build:
        sh(["pnpm", "--filter", "@solvor/web", "run", "build"], env=env)
        sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
        sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)

    dataset_root = current_dataset_root()

    # --- hosted stack -------------------------------------------------------
    if args.db == "docker":
        sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        sh([sys.executable, "scripts/postgis_native.py", "start"])
    api_env = dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development")
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=api_env, cwd=ROOT,
                           stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    try:
        if not wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start (see tests/proof-output/core/web-api.log)")
        pw_env = dict(env, SOLVOR_WEB_URL=API)
        evidence["web"] = {"exit": 0, "skipped": True} if args.desktop_only else playwright("web", pw_env)

        # --- desktop, network blocked, two sessions -------------------------
        exe = ROOT / "target" / "release" / "solvor-desktop.exe"
        parity_out = OUT / "desktop-parity.json"
        parity_out.unlink(missing_ok=True)
        wf = run_offline_workflow(exe, env, pw_env, dataset_root, parity_out)
        evidence["desktop_expected_elevation_m"] = wf["expected_elevation_m"]
        evidence["desktop_session1"] = wf["session1"]
        evidence["desktop_session2"] = wf["session2"]
        evidence["desktop_workspace"] = "fresh temporary directory per run"

        # --- hosted vs desktop parity ----------------------------------------
        import requests

        s = requests.Session()
        creds = {"email": f"parity-{int(time.time())}@solvor.test", "password": os.urandom(12).hex()}
        s.post(f"{API}/api/v1/auth/register", json=creds, headers={"X-Solvor-Request": "1"}).raise_for_status()
        parity = []
        desktop = json.loads(parity_out.read_text()) if parity_out.exists() else {"queries": [], "elevation": []}
        for i, q in enumerate(PARITY_CASES):
            hosted = s.post(f"{API}/api/v1/query", json=q, headers={"X-Solvor-Request": "1"}).json()["ids"]
            local = desktop["queries"][i]["ids"] if i < len(desktop["queries"]) else None
            parity.append({"case": f"{q['datasetLogicalId']} {q['predicate']}", "hosted": len(hosted),
                           "desktop": None if local is None else len(local), "identical": local == hosted})
        he = s.post(f"{API}/api/v1/elevation", json={"points": [[4.3571, 52.0116], [4.33, 52.03]]},
                    headers={"X-Solvor-Request": "1"}).json()["samples"]
        parity.append({"case": "elevation samples", "hosted": [x["elevationM"] for x in he], "desktop": desktop["elevation"],
                       "identical": [x["elevationM"] for x in he] == desktop["elevation"]})
        evidence["parity"] = parity
    finally:
        api.terminate()
        api.wait(timeout=10)

    ok = (evidence["web"]["exit"] == 0 and evidence["desktop_session1"].get("exit") == 0
          and evidence["desktop_session2"].get("exit") == 0 and all(p["identical"] for p in evidence["parity"]))
    evidence["passed"] = ok
    write_json(EVIDENCE, evidence)
    print(json.dumps({k: v for k, v in evidence.items() if k in ("passed", "parity")}, indent=1))
    for k in ("web", "desktop_session1", "desktop_session2"):
        print(k, evidence[k].get("expected"), "passed,", evidence[k].get("unexpected"), "failed", evidence[k].get("app", ""))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
