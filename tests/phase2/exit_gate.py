"""Phase 2 exit gate: own data, services, editing and offline packages (Windows).

    pixi run exit-gate-phase2 [--skip-build] [--db native]

1. Builds the web app, the desktop release binary and the hosted API (unless --skip-build).
2. Writes the import samples (tests/phase2/samples.py) and starts PostGIS, the services fixture
   server, the hosted API, and a throttling HTTP proxy in front of the API (so a package download
   lasts long enough to be interrupted).
3. API sweep against the hosted API: imports one real sample per allowed driver, adds every
   service type, and checks that an unsupported format, service and CRS each answer with a
   readable message (and a next step where one exists) — then that the CRS case recovers.
4. Runs the Playwright `web-phase2` project (ING, EDIT, OUT-05 in the UI). It builds the project
   package and records the link and the working-copy facts.
5. Desktop, four launches on a fresh workspace:
     @pkg-start      download the package by link through the proxy, pause, resume, close mid-download
     @pkg-resume     relaunch, resume (HTTP Range) and install
     @offline-edit   network blocked: edit / undo / redo / export the working copy
     @offline-reload network blocked: edits persisted, public source still pinned
   The harness checks that partial files remained after the interruption, that the proxy saw
   ranged requests after relaunch, and reads the exported GeoPackage back with GDAL.
Writes docs/evidence/phase2/exit-gate.json.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import importlib.util

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "scripts"))
sys.path.insert(0, str(HERE))
_spec = importlib.util.spec_from_file_location("phase1_exit_gate", HERE.parent / "phase1" / "exit_gate.py")
phase1 = importlib.util.module_from_spec(_spec)  # Phase 1 helpers (process, CDP and network-block setup)
_spec.loader.exec_module(phase1)
CDP_PORT, desktop_env, sh, wait_http = phase1.CDP_PORT, phase1.desktop_env, phase1.sh, phase1.wait_http
from nativeenv import native_env  # noqa: E402
from osgeo import ogr  # noqa: E402
from samples import build as build_samples  # noqa: E402
from toolenv import ROOT, write_json  # noqa: E402

EVIDENCE = ROOT / "docs" / "evidence" / "phase2" / "exit-gate.json"
OUT = ROOT / "tests" / "proof-output" / "phase2"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
FX_PORT = 8791
PROXY_PORT = 8788
PROXY_RATE = 3 << 20  # bytes per second
H = {"X-Solvor-Request": "1"}


# --- throttling proxy ---------------------------------------------------------------------------
class Proxy:
    """Forwards GETs to the hosted API at a fixed rate and logs each request (Range, status, bytes)."""

    def __init__(self, port: int, upstream: str, rate: int):
        self.log: list[dict] = []
        up = urllib.parse.urlparse(upstream)
        proxy = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def do_GET(self):
                entry = {"t": round(time.time(), 2), "path": self.path.split("?")[0][-90:], "range": self.headers.get("Range"),
                         "status": None, "bytes": 0, "aborted": False}
                proxy.log.append(entry)
                conn = http.client.HTTPConnection(up.hostname, up.port, timeout=60)
                fwd = {k: v for k, v in self.headers.items() if k.lower() in ("range", "accept", "if-none-match", "user-agent")}
                conn.request("GET", self.path, headers=fwd)
                r = conn.getresponse()
                entry["status"] = r.status
                self.send_response(r.status)
                for k, v in r.getheaders():
                    if k.lower() in ("content-type", "content-length", "content-range", "accept-ranges", "etag", "cache-control"):
                        self.send_header(k, v)
                self.end_headers()
                t0 = time.time()
                try:
                    while chunk := r.read(64 << 10):
                        self.wfile.write(chunk)
                        entry["bytes"] += len(chunk)
                        ahead = entry["bytes"] / rate - (time.time() - t0)
                        if ahead > 0:
                            time.sleep(ahead)
                except (ConnectionError, OSError):
                    entry["aborted"] = True
                finally:
                    conn.close()

        class Server(ThreadingHTTPServer):
            daemon_threads = True

            def handle_error(self, request, client_address):
                pass  # a client that goes away mid-transfer (the interruption under test) is expected

        self.server = Server(("127.0.0.1", port), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()


# --- API sweep ----------------------------------------------------------------------------------
def readable(body: dict) -> bool:
    """A sentence for people: a code, a message without internals."""
    m = str(body.get("message", ""))
    return bool(body.get("code")) and len(m) > 15 and not any(x in m for x in ("panicked", "backtrace", "{\"", "src\\", "src/"))


def api_sweep(samples: dict, fx: str) -> dict:
    import requests

    s = requests.Session()
    s.headers.update(H)
    creds = {"email": f"phase2-gate-{int(time.time())}@solvor.test", "password": os.urandom(12).hex()}
    s.post(f"{API}/api/v1/auth/register", json=creds).raise_for_status()
    doc = json.loads((ROOT / "packages" / "contracts" / "examples" / "project.example.json").read_text(encoding="utf-8"))
    pid = s.post(f"{API}/api/v1/projects", json={"document": doc}).json()["id"]
    res: dict = {"drivers": [], "services": [], "failures": []}

    def upload(path: str):
        with open(path, "rb") as f:
            return s.post(f"{API}/api/v1/uploads", files=[("files", (Path(path).name, f, "application/octet-stream"))], timeout=300)

    for name, sm in samples.items():
        t0 = time.time()
        up = upload(sm["path"])
        row: dict = {"sample": name, "file": Path(sm["path"]).name, "driver": sm["driver"], "bytes": Path(sm["path"]).stat().st_size}
        if sm["expect"] == "unsupported":
            body = up.json()
            row.update(status=up.status_code, code=body.get("code"), message=body.get("message"),
                       passed=up.status_code >= 400 and readable(body))
            res["failures"].append(row)
            continue
        up.raise_for_status()
        rep = up.json()["report"]
        items = rep["layers"] + rep["rasters"]
        if not items:
            row.update(passed=False, error="nothing found")
            res["drivers"].append(row)
            continue
        it = items[0]
        row["probe_driver"] = it["driver"]
        row["probe_crs"] = (it.get("crs") or {}).get("epsg")
        imp = s.post(f"{API}/api/v1/projects/{pid}/datasets/import", json={"uploadId": up.json()["uploadId"], "key": it["key"]}, timeout=600)
        if sm["expect"] == "needs_crs":
            body = imp.json()
            first = {"status": imp.status_code, "code": body.get("code"), "message": body.get("message"), "action": body.get("action")}
            imp = s.post(f"{API}/api/v1/projects/{pid}/datasets/import",
                         json={"uploadId": up.json()["uploadId"], "key": it["key"], "crs": sm["crs"]}, timeout=600)
            row.update(first_attempt=first, recovered_with=sm["crs"], recovered=imp.ok,
                       passed=first["status"] == 422 and first["code"] == "invalid_crs" and bool(first["action"]) and imp.ok)
            res["failures"].append(row)
            continue
        body = imp.json()
        if imp.ok:
            d = body["dataset"]
            row.update(kind=d["kind"], features=d.get("featureCount"), imported=body.get("imported"), read=body.get("read"),
                       epsg=d.get("epsg"), raster=(d.get("raster") or {}).get("bytes"))
        row.update(status=imp.status_code, seconds=round(time.time() - t0, 2), passed=imp.ok and (row.get("features") or row.get("raster") or 0) > 0)
        if not imp.ok:
            row["error"] = body
        res["drivers"].append(row)

    def svc(label: str, body: dict, expect_ok: bool, check=None):
        r = s.post(f"{API}/api/v1/projects/{pid}/services", json=body, timeout=300)
        b = r.json()
        row = {"case": label, "status": r.status_code}
        if r.ok:
            row["features"] = (b.get("dataset") or {}).get("featureCount")
            row["live"] = "source" in b
        else:
            row.update(code=b.get("code"), message=b.get("message"), action=b.get("action"))
        ok = r.ok if expect_ok else (not r.ok and readable(b))
        if ok and check:
            ok = check(b)
        row["passed"] = bool(ok)
        (res["services"] if expect_ok else res["failures"]).append(row)
        return b

    svc("WMS live layer (Web Mercator)", {"kind": "wms", "url": f"{fx}/wms", "layer": "dem"}, True)
    svc("WFS snapshot (GeoJSON, paged)", {"kind": "wfs", "url": f"{fx}/wfs", "typeName": "solvor:points"}, True,
        lambda b: b["dataset"]["featureCount"] == 2500)
    svc("WFS lat/lon axis order", {"kind": "wfs", "url": f"{fx}/wfs", "typeName": "solvor:latlon"}, True,
        lambda b: b["dataset"]["bbox"][0] > 4 and b["dataset"]["bbox"][1] > 51)
    svc("OGC API Features snapshot", {"kind": "ogcapi", "url": f"{fx}/ogcapi", "collection": "points"}, True,
        lambda b: b["dataset"]["featureCount"] == 2500)
    caps = s.post(f"{API}/api/v1/services/capabilities", json={"kind": "rest", "url": f"{fx}/rest/stations"}).json()
    svc("REST/JSON feed snapshot", {"kind": "rest", "url": f"{fx}/rest/stations", "mapping": caps.get("mapping")}, True)
    svc("STAC search snapshot (Firenze, 2025)", {"kind": "stac", "url": f"{fx}/stac",
        "query": {"bbox": [11.2, 43.7, 11.4, 43.9], "datetime": "2025-01-01T00:00:00Z/2025-12-31T23:59:59Z"}}, True,
        lambda b: b["dataset"]["featureCount"] == 2)
    svc("XYZ raster tiles", {"kind": "xyz", "url": f"{fx}/xyz/{{z}}/{{x}}/{{y}}.png"}, True)
    svc("PMTiles archive", {"kind": "pmtiles", "url": f"{fx}/files/delft.pmtiles"}, True)
    svc("Unsupported CRS: WMS layer without Web Mercator", {"kind": "wms", "url": f"{fx}/wms", "layer": "rd_only"}, False,
        lambda b: b.get("code") == "invalid_crs")
    svc("Unsupported service: REST feed addressed as WFS", {"kind": "wfs", "url": f"{fx}/rest/stations", "typeName": "x"}, False)
    svc("Unsupported service: WFS without GeoJSON output", {"kind": "wfs", "url": f"{fx}/wfs-gml", "typeName": "solvor:points"}, False)
    svc("Unavailable service: REST endpoint answering 500", {"kind": "rest", "url": f"{fx}/rest/broken"}, False,
        lambda b: b.get("code") == "upstream_unavailable")
    svc("Not tiles: XYZ endpoint answering HTML", {"kind": "xyz", "url": f"{fx}/xyz-bad/{{z}}/{{x}}/{{y}}.png"}, False)
    res["passed"] = all(r["passed"] for k in ("drivers", "services", "failures") for r in res[k])
    return res


# --- runners --------------------------------------------------------------------------------------
def playwright(project: str, env: dict, grep: str | None = None) -> dict:
    report = OUT / f"playwright-{project}{'-' + grep.strip('@') if grep else ''}.json"
    report.unlink(missing_ok=True)
    e = dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report))
    cmd = ["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project, "--reporter=list,json"]
    if grep:
        cmd += ["--grep", grep]
    t0 = time.time()
    r = sh(cmd, env=e, check=False)
    data = json.loads(report.read_text()) if report.exists() else {}
    tests = []
    for suite in data.get("suites", []):
        for spec in suite.get("specs", []):
            for t in spec.get("tests", []):
                res = (t.get("results") or [{}])[-1]
                tests.append({"title": spec["title"], "status": res.get("status"), "ms": res.get("duration")})
    stats = data.get("stats", {})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "expected": stats.get("expected"),
            "unexpected": stats.get("unexpected"), "tests": tests}


def online_desktop_env(base: dict, workspace: Path) -> dict:
    """Like the offline environment, but the app process may reach loopback (the package server)."""
    env = desktop_env(base, workspace)
    env.pop("SOLVOR_FORCE_OFFLINE", None)
    return env


def session(exe: Path, env: dict, grep: str, pw_env: dict) -> dict:
    t0 = time.time()
    prefix = OUT / f"desktop-{grep.strip('@')}"
    proc = phase1.launch_app(exe, env, ROOT, prefix.with_suffix(".log"))
    ready = phase1.wait_cdp(proc)
    result = playwright("desktop-phase2", pw_env, grep) if ready else {"exit": 1, **phase1.diagnose_launch(proc, prefix)}
    try:
        proc.wait(timeout=20)
        result["app"] = "exited"
    except subprocess.TimeoutExpired:
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        proc.wait(timeout=10)
        result["app"] = "terminated by harness"
    t1 = time.time()
    while time.time() - t1 < 30 and wait_http(f"http://127.0.0.1:{CDP_PORT}/json/version", 0.5):
        time.sleep(0.5)
    result["seconds_total"] = round(time.time() - t0, 1)
    return result


def gpkg_names(path: str, layer_hint: str | None = None) -> dict:
    ds = ogr.Open(path)
    if ds is None:
        return {"error": f"could not open {path}"}
    lyr = ds.GetLayer(0)
    counts = {}
    for name in ("Phase 2 edit", "Offline edit"):
        lyr.SetAttributeFilter(f"name = '{name}'")
        counts[name] = lyr.GetFeatureCount()
    lyr.SetAttributeFilter(None)
    return {"layer": lyr.GetName(), "features": lyr.GetFeatureCount(), "named": counts}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--db", choices=["docker", "native"], default=os.environ.get("SOLVOR_EXIT_GATE_DB", "docker"))
    ap.add_argument("--web-only", action="store_true", help="skip the desktop launches (debugging)")
    args = ap.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    env = native_env()
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}

    if not args.skip_build:
        sh(["pnpm", "--filter", "@solvor/web", "run", "build"], env=env)
        sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
        sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)

    samples = build_samples(OUT / "samples")
    if args.db == "docker":
        sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        sh([sys.executable, "scripts/postgis_native.py", "start"])
    fx_url = f"http://127.0.0.1:{FX_PORT}"
    fx = subprocess.Popen([sys.executable, "tests/services/fixture_server.py", "--port", str(FX_PORT)], env=env, cwd=ROOT,
                          stdout=open(OUT / "fixture-server.log", "w"), stderr=subprocess.STDOUT)
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")],
                           env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"), cwd=ROOT,
                           stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    proxy = Proxy(PROXY_PORT, API, PROXY_RATE)
    try:
        if not wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start (see tests/proof-output/phase2/web-api.log)")
        if not wait_http(f"{fx_url}/rest/stations", 30):
            raise SystemExit("fixture server did not start")

        # --- API sweep -------------------------------------------------------------------------
        ev["api"] = api_sweep(samples, fx_url)
        print(json.dumps({"api_passed": ev["api"]["passed"]}), flush=True)

        # --- hosted web UI -----------------------------------------------------------------------
        p2_out = OUT / "web-phase2.json"
        p2_out.unlink(missing_ok=True)
        pw_env = dict(env, SOLVOR_WEB_URL=API, SOLVOR_FIXTURE_URL=fx_url, SOLVOR_P2_SAMPLES=str(OUT / "samples"), SOLVOR_P2_OUT=str(p2_out))
        ev["web"] = playwright("web-phase2", pw_env)
        facts = json.loads(p2_out.read_text()) if p2_out.exists() else {}
        ev["web_facts"] = {k: v for k, v in facts.items() if k != "webExport"}
        if facts.get("webExport"):
            ev["web_export"] = gpkg_names(facts["webExport"])

        # --- desktop: package download, interruption, resume, offline editing -------------------
        if not args.web_only and facts.get("packageLink"):
            exe = ROOT / "target" / "release" / "solvor-desktop.exe"
            workspace = Path(tempfile.mkdtemp(prefix="solvor-p2-ws-"))
            exports = Path(tempfile.mkdtemp(prefix="solvor-p2-exports-"))
            state = OUT / "desktop-phase2-state.json"
            state.unlink(missing_ok=True)
            link = facts["packageLink"].replace(API, f"http://127.0.0.1:{PROXY_PORT}")
            d_pw = dict(pw_env, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{CDP_PORT}", SOLVOR_P2_LINK=link, SOLVOR_P2_STATE=str(state),
                        SOLVOR_P2_EXPECT=json.dumps({k: facts.get(k) for k in ("workingCopy", "editedName", "pinnedRevision")}))
            try:
                d: dict = {"package_link_via_proxy": link, "proxy_rate_bytes_per_s": PROXY_RATE}
                on = dict(online_desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports))
                off = dict(desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports))
                d_on = dict(d_pw, SOLVOR_P2_ALLOW=fx_url)  # online: the project's live WMS layer may be requested
                d["pkg_start"] = session(exe, on, "@pkg-start", d_on)
                parts = [p for p in workspace.rglob("*.part")]
                d["after_interruption"] = {"partial_files": len(parts), "partial_bytes": sum(p.stat().st_size for p in parts)}
                mark = len(proxy.log)
                d["pkg_resume"] = session(exe, on, "@pkg-resume", d_on)
                after = proxy.log[mark:]
                d["resume_requests"] = {"ranged": sum(1 for e in after if e["range"] and e["status"] == 206),
                                        "full": sum(1 for e in after if not e["range"] and e["status"] == 200 and "/files/" in e["path"]),
                                        "bytes_after_relaunch": sum(e["bytes"] for e in after)}
                d["offline_edit"] = session(exe, off, "@offline-edit", d_pw)
                d["offline_reload"] = session(exe, off, "@offline-reload", d_pw)
                st = json.loads(state.read_text()) if state.exists() else {}
                d["state"] = {k: v for k, v in st.items() if k != "offlineExport"}
                files = sorted(exports.glob("*.gpkg"))
                d["desktop_export"] = gpkg_names(str(files[-1])) if files else {"error": "no export written"}
                d["passed"] = (all(d[k].get("exit") == 0 for k in ("pkg_start", "pkg_resume", "offline_edit", "offline_reload"))
                               and d["after_interruption"]["partial_files"] > 0 and d["resume_requests"]["ranged"] > 0
                               and d["desktop_export"].get("named") == {"Phase 2 edit": 1, "Offline edit": 1})
                ev["desktop"] = d
            finally:
                shutil.rmtree(workspace, ignore_errors=True)
                shutil.rmtree(exports, ignore_errors=True)
        ev["proxy_requests"] = len(proxy.log)
    finally:
        proxy.close()
        api.terminate()
        fx.terminate()
        api.wait(timeout=10)
        fx.wait(timeout=10)

    ok = (ev["api"]["passed"] and ev["web"]["exit"] == 0
          and ev.get("web_export", {}).get("named", {}).get("Phase 2 edit") == 1
          and (args.web_only or ev.get("desktop", {}).get("passed", False)))
    ev["passed"] = bool(ok)
    write_json(EVIDENCE, ev)
    print(json.dumps({"passed": ok, "api": ev["api"]["passed"], "web": [ev["web"].get("expected"), ev["web"].get("unexpected")],
                      "desktop": ev.get("desktop", {}).get("passed")}, indent=1))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
