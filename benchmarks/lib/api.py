"""Server and engine benchmarks through the public HTTP API, with the example data set.

Starts its own `solvor-web-api` (release build) on a private port with a temporary file store, so
start-up time and memory belong to this run only. Measures:
- start-up: process start to the first answered request; memory idle, at peak and after the load;
- latency (warm, after warm-up runs) of every major operation: catalog, feature query, elevation,
  place search and reverse lookup, directions, stop optimisation, elevation profile, map tiles,
  styling summaries, print preview and export (PNG, PDF), imports (CSV, KML, GeoPackage, zipped
  Shapefile) and analysis jobs (vector, raster, network and population tools);
- throughput: map tile and feature-query requests per second at 1, 4 and 16 concurrent clients.

Database: PostgreSQL with PostGIS. On Windows the bundled server (scripts/postgis_native.py) is
started if needed; elsewhere set SOLVOR_BENCH_DATABASE_URL (default: the development database
postgres://solvor:solvor-dev@127.0.0.1:54329/solvor).
"""
from __future__ import annotations

import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import requests

from .common import EXE, ROOT, WINDOWS, log, native_env, process_memory, summary, target_triple

PORT = int(os.environ.get("SOLVOR_BENCH_PORT", "8797"))
BASE = f"http://127.0.0.1:{PORT}"
DB = os.environ.get("SOLVOR_BENCH_DATABASE_URL", "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor")
FIX = ROOT / "fixtures" / "small"
# Delft: the example data set's area. Points and boxes are fixed, so every machine does the same work.
CENTRE = (4.3571, 52.0116)
HALL = (4.3585, 52.0116)
STATION = (4.3563, 52.0067)


def dataset_root() -> Path:
    p = ROOT / ".build" / "datasets" / "solvor-delft"
    return p / (p / "current").read_text(encoding="utf-8").strip()


class Server:
    """A private solvor-web-api process with its own config and file store."""

    def __init__(self) -> None:
        self.dir = Path(tempfile.mkdtemp(prefix="solvor-bench-api-"))
        self.proc: subprocess.Popen | None = None
        self.startup_ms: float | None = None

    def start(self) -> None:
        exe = ROOT / "target" / "release" / f"solvor-web-api{EXE}"
        if not exe.exists():
            raise SystemExit(f"build the server first: {exe} (pixi run python scripts/solvor.py cargo build --release -p solvor-web-api)")
        if WINDOWS and "54329" in DB:
            subprocess.run([sys.executable, str(ROOT / "scripts" / "postgis_native.py"), "start"], check=True, capture_output=True)
        cfg = self.dir / "config"
        cfg.mkdir()
        web = ROOT / "apps" / "web" / "dist"
        (cfg / "development.toml").write_text(
            'environment = "development"\n[api]\n'
            f'bind = "127.0.0.1:{PORT}"\npublic_base_url = "{BASE}"\nsecure_cookies = false\n'
            f'[storage]\nobject_store = "file://{(self.dir / "objects").as_posix()}"\ndatabase_url_env = "SOLVOR_DATABASE_URL"\n'
            f'[data]\ndataset_dir = "{dataset_root().as_posix()}"\n'
            + (f'[web]\nstatic_dir = "{web.as_posix()}"\n' if (web / "index.html").exists() else "")
            + '[services]\nallow_private_hosts = true\n', encoding="utf-8")
        env = native_env()
        env.update(SOLVOR_DATABASE_URL=DB, SOLVOR_ENV="development", SOLVOR_CONFIG_DIR=str(cfg))
        worker = ROOT / "workers" / "routing" / "dist" / target_triple() / "bin" / f"solvor-routing-worker{EXE}"
        if worker.exists():
            env["SOLVOR_ROUTING_WORKER"] = str(worker)
        t0 = time.perf_counter()
        self.proc = subprocess.Popen([str(exe)], env=env, cwd=str(self.dir), stdout=open(self.dir / "api.log", "w"), stderr=subprocess.STDOUT)
        while time.perf_counter() - t0 < 120:
            if self.proc.poll() is not None:
                raise SystemExit(f"the server exited: {(self.dir / 'api.log').read_text(errors='replace')[-800:]}")
            try:
                if requests.get(f"{BASE}/api/v1/catalog", timeout=1).ok:
                    self.startup_ms = (time.perf_counter() - t0) * 1000
                    return
            except requests.RequestException:
                time.sleep(0.05)
        raise SystemExit("the server did not answer within 120 s")

    def memory(self) -> dict | None:
        return process_memory(self.proc.pid) if self.proc else None

    def stop(self) -> None:
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(20)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        shutil.rmtree(self.dir, ignore_errors=True)


def session() -> tuple[requests.Session, str, dict]:
    s = requests.Session()
    s.headers["X-Solvor-Request"] = "1"
    creds = {"email": f"bench-{os.getpid()}-{int(time.time())}@example.test", "password": "a long benchmark password 1"}
    s.post(f"{BASE}/api/v1/auth/register", json=creds, timeout=30).raise_for_status()
    doc = json.loads((ROOT / "packages" / "contracts" / "examples" / "project.example.json").read_text(encoding="utf-8"))
    cat = s.get(f"{BASE}/api/v1/catalog", timeout=30).json()
    doc["dataSet"] = {"id": cat["id"], "version": cat["version"]}
    pid = s.post(f"{BASE}/api/v1/projects", json={"document": doc}, timeout=30).json()["id"]
    return s, pid, cat


def measure(name: str, fn, runs: int, warmup: int = 2) -> dict:
    """Warm latency of one operation; an error is recorded instead of a timing."""
    ms: list[float] = []
    try:
        for i in range(warmup + runs):
            t = time.perf_counter()
            r = fn()
            dt = (time.perf_counter() - t) * 1000
            if isinstance(r, requests.Response) and not r.ok:
                return {"error": f"HTTP {r.status_code}: {r.text[:200]}"}
            if i >= warmup:
                ms.append(dt)
    except Exception as e:  # noqa: BLE001 (a benchmark records failures and goes on)
        return {"error": str(e)[:300]}
    log(f"  {name:34} p50 {summary(ms)['p50']:>9} ms")
    return summary(ms)


def job(s: requests.Session, pid: str, spec: dict, timeout: float = 600) -> float:
    """Submit one analysis job and wait until it succeeds; return the wall time in ms."""
    t = time.perf_counter()
    r = s.post(f"{BASE}/api/v1/projects/{pid}/jobs", json={"steps": [{"spec": spec}]}, timeout=60)
    if not r.ok:
        raise RuntimeError(f"submit HTTP {r.status_code}: {r.text[:200]}")
    body = r.json()
    jid = (body.get("jobs") or [body])[0].get("id")
    while time.perf_counter() - t < timeout:
        j = s.get(f"{BASE}/api/v1/jobs/{jid}", timeout=30).json()
        state = j.get("state")
        if state == "succeeded":
            return (time.perf_counter() - t) * 1000
        if state in ("failed", "cancelled"):
            raise RuntimeError(f"job {state}: {json.dumps(j.get('error') or j)[:200]}")
        time.sleep(0.05)
    raise RuntimeError("job timed out")


def import_file(s: requests.Session, pid: str, path: Path) -> float:
    t = time.perf_counter()
    with open(path, "rb") as f:
        up = s.post(f"{BASE}/api/v1/uploads", files=[("files", (path.name, f, "application/octet-stream"))], timeout=300)
    up.raise_for_status()
    u = up.json()
    rep = u.get("report") or {}
    items = (rep.get("layers") or []) + (rep.get("rasters") or [])
    key = items[0]["key"] if items else ""
    r = s.post(f"{BASE}/api/v1/projects/{pid}/datasets/import", json={"uploadId": u["uploadId"], "key": key}, timeout=600)
    if not r.ok:
        raise RuntimeError(f"import HTTP {r.status_code}: {r.text[:200]}")
    return (time.perf_counter() - t) * 1000


def tile_ranges(cat: dict, s: requests.Session, n: int) -> list[tuple[str, str]]:
    """Byte ranges of real tiles inside the map PMTiles archive (as the map client fetches them)."""
    path = f"/data/{cat['id']}/{cat['version']}/osm-delft.pmtiles"
    size = next(f["bytes"] for f in cat["files"] if f["path"] == "osm-delft.pmtiles")
    rnd = random.Random(42)
    out = []
    for _ in range(n):
        start = rnd.randrange(16384, size - 65536)
        out.append((path, f"bytes={start}-{start + rnd.choice([4096, 16384, 32768]) - 1}"))
    return out


def throughput(fn_list, seconds: float, clients: int) -> dict:
    """Requests per second with `clients` threads cycling through the given request functions."""
    lat: list[float] = []
    errors = 0
    stop = time.perf_counter() + seconds
    lock = threading.Lock()

    def worker(k: int) -> None:
        nonlocal errors
        s = requests.Session()
        i = k
        while time.perf_counter() < stop:
            t = time.perf_counter()
            try:
                ok = fn_list[i % len(fn_list)](s).ok
            except requests.RequestException:
                ok = False
            dt = (time.perf_counter() - t) * 1000
            with lock:
                lat.append(dt)
                errors += 0 if ok else 1
            i += clients
    ts = [threading.Thread(target=worker, args=(k,)) for k in range(clients)]
    t0 = time.perf_counter()
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    wall = time.perf_counter() - t0
    st = summary(lat)
    return {"clients": clients, "requestsPerSecond": round(len(lat) / wall, 1), "p50ms": st.get("p50"), "p95ms": st.get("p95"), "errors": errors}


def run(quick: bool = False) -> dict:
    runs = 8 if quick else 25
    srv = Server()
    log("[api] starting a private server")
    srv.start()
    out: dict = {"server": {"startupMs": round(srv.startup_ms or 0, 1), "memoryIdle": srv.memory()}}
    try:
        s, pid, cat = session()
        P = f"{BASE}/api/v1/projects/{pid}"
        box = {"type": "Polygon", "coordinates": [[[4.352, 52.008], [4.364, 52.008], [4.364, 52.015], [4.352, 52.015], [4.352, 52.008]]]}
        lat = {}
        log("[api] latency")
        lat["catalog"] = measure("catalog", lambda: s.get(f"{BASE}/api/v1/catalog", timeout=60), runs)
        lat["queryBuildingsInBox"] = measure("query: buildings in a box", lambda: s.post(f"{BASE}/api/v1/query", json={"datasetLogicalId": "osm.buildings", "geometry": box, "predicate": "intersects"}, timeout=60), runs)
        lat["queryPoisInBox"] = measure("query: places of interest in a box", lambda: s.post(f"{BASE}/api/v1/query", json={"datasetLogicalId": "osm.pois", "geometry": box, "predicate": "intersects"}, timeout=60), runs)
        lat["elevationPoints"] = measure("elevation: 2 points", lambda: s.post(f"{BASE}/api/v1/elevation", json={"points": [list(CENTRE), [4.33, 52.03]]}, timeout=60), runs)
        lat["searchPlace"] = measure("search: 'Stadhuis'", lambda: s.get(f"{P}/location/search", params={"q": "Stadhuis", "limit": 10}, timeout=60), runs)
        lat["searchAddress"] = measure("search: an address", lambda: s.get(f"{P}/location/search", params={"q": "Oude Delft 1", "limit": 10}, timeout=60), runs)
        lat["reverse"] = measure("reverse lookup", lambda: s.get(f"{P}/location/reverse", params={"lon": HALL[0], "lat": HALL[1]}, timeout=60), runs)
        route = {"stops": [{"lon": STATION[0], "lat": STATION[1]}, {"lon": HALL[0], "lat": HALL[1]}]}
        for mode in ("car", "bike", "walk"):
            lat[f"route_{mode}"] = measure(f"directions ({mode})", lambda m=mode: s.post(f"{P}/routing/route", json={**route, "mode": m}, timeout=120), runs)
        stops = [{"lon": x, "lat": y} for x, y in [(4.3563, 52.0067), (4.3585, 52.0116), (4.3700, 52.0130), (4.3480, 52.0150), (4.3650, 52.0050), (4.3520, 52.0090)]]
        lat["optimizeSixStops"] = measure("optimise 6 stops", lambda: s.post(f"{P}/routing/optimize", json={"stops": stops, "mode": "car"}, timeout=120), runs)
        lat["elevationProfile"] = measure("elevation profile (2 km line)", lambda: s.post(f"{P}/elevation/profile", json={"line": [[4.34, 52.00], [4.37, 52.015]], "intervalM": 10, "source": "public:copernicus.elevation"}, timeout=120), runs)
        ranges = tile_ranges(cat, s, 64)
        idx = {"i": 0}

        def tile():
            p, rg = ranges[idx["i"] % len(ranges)]
            idx["i"] += 1
            return s.get(f"{BASE}{p}", headers={"Range": rg}, timeout=30)
        lat["mapTileRangeRead"] = measure("map tile (PMTiles range read)", tile, max(runs, 40))
        lat["terrainTile"] = measure("terrain tile (PNG, z14)", lambda: s.get(f"{P}/elevation/terrain/public:copernicus.elevation/14/8390/5407.png", timeout=60), runs)
        lat["styleSummary"] = measure("style summary (buildings by class)", lambda: s.post(f"{P}/cartography/summary", json={"source": {"kind": "public", "logicalId": "osm.buildings"}, "field": "class", "filter": []}, timeout=120), runs)
        doc = s.get(P, timeout=30).json().get("document")
        lid = (doc or {}).get("layouts", [{}])[0].get("id", "layout1")
        export_runs = max(3, runs // 5)
        lat["printPreview"] = measure("print preview", lambda: s.post(f"{P}/layouts/{lid}/preview", json={"dpi": 48, "document": doc, "basemap": None}, timeout=300), export_runs, 1)
        lat["printExportPng150"] = measure("print export: PNG 150 dpi", lambda: s.post(f"{P}/layouts/{lid}/export", json={"format": "png", "dpi": 150, "document": doc}, timeout=300), export_runs, 1)
        lat["printExportPdf"] = measure("print export: PDF", lambda: s.post(f"{P}/layouts/{lid}/export", json={"format": "pdf", "dpi": 300, "document": doc}, timeout=300), export_runs, 1)
        out["latencyMs"] = lat

        log("[api] imports")
        imp = {}
        for label, f in (("csv5Rows", FIX / "table" / "coordinates.csv"), ("kmlPlaces", FIX / "vector" / "places.kml"),
                         ("geopackage2MiB", FIX / "vector" / "delft.gpkg"), ("shapefileZip210KiB", FIX / "vector" / "ne_110m_admin_0_countries.zip")):
            imp[label] = measure(f"import {f.name}", lambda f=f: import_file(s, pid, f), max(3, runs // 5), 1)
        out["importMs"] = imp

        log("[api] analysis jobs (submit to finished)")
        pub = lambda lid_: {"kind": "public", "logicalId": lid_}  # noqa: E731
        specs = {
            "buffer_roads25m": {"tool": "buffer", "input": pub("osm.roads"), "distanceM": 25},
            "centroid_buildings": {"tool": "centroid", "input": pub("osm.buildings"), "options": {"invalid": "repair"}},
            "clip_roadsToBoundaries": {"tool": "clip", "input": pub("osm.roads"), "clip": pub("osm.boundaries")},
            "dbscan_pois": {"tool": "dbscan", "input": pub("osm.pois"), "epsM": 50, "minPoints": 5},
            "kde_pois": {"tool": "kde", "input": pub("osm.pois"), "bandwidthM": 300, "cellM": 25},
            "slope_dem": {"tool": "slope", "input": pub("copernicus.elevation"), "options": {"resampling": "bilinear"}},
            "contours_dem": {"tool": "contours", "input": pub("copernicus.elevation"), "interval": 2},
            "hillshade_dem": {"tool": "hillshade", "input": pub("copernicus.elevation"), "options": {"resampling": "bilinear"}},
            # Not timed: fillSinks / flowDirection / flowAccumulation fail on the example DEM ("a conditioned cell has no
            # downslope neighbour"); the engine suite times the hydrology kernels on synthetic terrain instead.
            "serviceArea_10min": {"tool": "serviceArea", "origin": list(HALL), "mode": "car", "contours": [5, 10]},
            "isochrone_10min": {"tool": "isochrone", "origin": list(HALL), "mode": "car", "contours": [5, 10]},
            "population_boundaries": {"tool": "population", "zones": pub("osm.boundaries")},
        }
        out["jobsMs"] = {k: measure(k, lambda sp=sp: job(s, pid, sp), max(3, runs // 5), 1) for k, sp in specs.items()}

        log("[api] throughput")
        mem_before = srv.memory()
        tiles = [lambda ss, p=p, rg=rg: ss.get(f"{BASE}{p}", headers={"Range": rg}, timeout=30) for p, rg in ranges]
        cookies = s.cookies.get_dict()
        q = [lambda ss: ss.post(f"{BASE}/api/v1/query", json={"datasetLogicalId": "osm.pois", "geometry": box, "predicate": "intersects"},
                                 headers={"X-Solvor-Request": "1"}, cookies=cookies, timeout=60)]
        secs = 4 if quick else 10
        out["throughput"] = {
            "mapTiles": [throughput(tiles, secs, c) for c in (1, 4, 16)],
            "featureQuery": [throughput(q, secs, c) for c in (1, 4, 16)],
        }
        out["server"]["memoryBeforeLoad"] = mem_before
        out["server"]["memoryAfterAll"] = srv.memory()
    finally:
        srv.stop()
    return out
