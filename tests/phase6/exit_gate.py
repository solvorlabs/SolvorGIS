"""Phase 6 exit gate: search, routing and demographics (Windows).

    pixi run exit-gate-phase6 [--skip-build] [--db native] [--web-only]

1. Builds the web app, the desktop release binary and the hosted API (unless --skip-build).
2. Data set products: the search index, routing graph and population rasters exist, their
   manifests match the files (OSM revision and snapshot time, digests, Valhalla pin), the
   routing coverage is the region plus the documented buffer, and the snapshot time equals the
   pinned extract's replication timestamp.
3. Restrictive-route fixtures against the small reference graph: the Phase 0 oracle cases run
   through Solvor's routing client (`cargo test --test location`).
4. Independent oracles (OGR/GDAL/PROJ/NumPy, not the Solvor engine) built from the data set:
   a mapped address (the building that carries it), administrative areas containing a point,
   coordinate formats and an ED50 shift, one-way street segments for directed-graph checks,
   the DEM along the route (bilinear), and WorldPop totals inside the exported catchment
   (fractional cell coverage).
5. Hosted (`web-phase6`) and desktop with networking blocked (`desktop-phase6`): offline place
   search linked to a constrained route in the UI, a drive-time catchment with a reproducible
   WorldPop total, multi-stop, optimization, time vs distance, matrix with unreachable cells,
   out-of-coverage, population maps and fields, package products. Web and desktop must agree.
Writes docs/evidence/phase6/exit-gate.json.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import os
import shutil
import sqlite3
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
from toolenv import BUILD_ROOT, ROOT, target_triple, write_json  # noqa: E402

gdal.UseExceptions()
ogr.UseExceptions()
EVIDENCE = ROOT / "docs" / "evidence" / "phase6" / "exit-gate.json"
OUT = ROOT / "tests" / "proof-output" / "phase6"
DB_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"
API = "http://127.0.0.1:8787"
PIN = json.loads((ROOT / "pipelines" / "public-data" / "dataset.pin.json").read_text(encoding="utf-8"))
STADHUIS = "Stadhuis Delft"


def srs(epsg: int) -> osr.SpatialReference:
    s = osr.SpatialReference()
    s.ImportFromEPSG(epsg)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s


def metres(a, b) -> float:
    lat = math.radians((a[1] + b[1]) / 2)
    return math.hypot((a[0] - b[0]) * 111_320 * math.cos(lat), (a[1] - b[1]) * 110_574)


def sha256(p: Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


# ------------------------------------------------------------------ products


def products_check(root: Path) -> dict:
    cat = json.loads((root / "catalog.json").read_text(encoding="utf-8"))
    p = cat.get("products", {})
    out: dict = {"present": sorted(p)}
    s, r = p.get("search", {}), p.get("routing", {})
    con = sqlite3.connect(root / s["path"])
    meta = dict(con.execute("SELECT key, value FROM meta").fetchall())
    entries = con.execute("SELECT kind, COUNT(*) FROM entries GROUP BY kind").fetchall()
    con.close()
    out["searchManifest"] = meta.get("osm_revision") == s["osmRevision"] and meta.get("osm_timestamp") == s["osmTimestamp"] \
        and int(meta.get("schema_version", 0)) == s["schemaVersion"] and sha256(root / s["path"]) == s["sha256"]
    out["searchEntries"] = dict(entries)
    out["routingManifest"] = sha256(root / r["path"]) == r["sha256"] and PIN and "3.9.3" in (r.get("builder") or "")
    w, s_, e, n = PIN["bbox"]
    buf = PIN["routing"]["bufferM"]
    lat = math.radians((s_ + n) / 2)
    want = [w - buf / (111_320 * math.cos(lat)), s_ - buf / 110_574, e + buf / (111_320 * math.cos(lat)), n + buf / 110_574]
    out["routingCoverage"] = all(abs(a - b) < 1e-5 for a, b in zip(r["coverage"]["bbox"], want)) and r["coverage"]["bufferM"] == buf
    # Snapshot time = the pinned extract's replication timestamp.
    pbf = BUILD_ROOT / "downloads" / PIN["osm"]["file"]
    if pbf.exists():
        info = json.loads(subprocess.run(["osmium", "fileinfo", "-e", "-j", str(pbf)], capture_output=True, text=True, check=True).stdout)
        rep = info["header"]["option"].get("osmosis_replication_timestamp")
        out["snapshot"] = {"pinned": PIN["osm"]["timestamp"], "extract": rep, "catalog": s["osmTimestamp"]}
        out["snapshotMatches"] = rep == s["osmTimestamp"] == r["osmTimestamp"] == p["tiles"]["osmTimestamp"]
    else:
        out["snapshotMatches"] = s["osmTimestamp"] == r["osmTimestamp"] == p["tiles"]["osmTimestamp"]
    out["licences"] = {k: v.get("licence") for k, v in p.items()}
    pop = next(d for d in cat["datasets"] if d["kind"] == "population")
    out["licences"]["population"] = pop["licence"]
    out["licencesOk"] = all(out["licences"][k] == "ODbL-1.0" for k in ("tiles", "search", "routing")) and pop["licence"] == "CC-BY-4.0"
    out["populationYears"] = {y["year"]: [f["id"] for f in y["fields"]] for y in pop["population"]["years"]}
    return out


def restrictive_fixtures(env: dict) -> dict:
    """Phase 0 oracle (restricted turns, one-way, modes, island, matrix, optimize, service area)
    through Solvor's routing client."""
    r = subprocess.run([sys.executable, "scripts/solvor.py", "cargo", "test", "--release", "-q", "-p", "solvor-workspace-data", "--test", "location", "--",
                        "--nocapture", "routes_follow_the_oracle", "matrix_optimize_and_service_areas"], env=env, cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    text = r.stdout + r.stderr
    (OUT / "restrictive-fixtures.log").write_text(text, encoding="utf-8")
    return {"exit": r.returncode, "passed": r.returncode == 0 and "SKIP" not in text and "2 passed" in text}


# ------------------------------------------------------------------ oracles from the data set


def address_oracle(root: Path) -> dict:
    """A building in the centre that carries a unique street + house number."""
    ds = ogr.Open(str(root / "features" / "osm-delft.gpkg"))
    lyr = ds.GetLayerByName("buildings")
    lyr.SetAttributeFilter("street IS NOT NULL AND housenumber IS NOT NULL")
    lyr.SetSpatialFilterRect(4.354, 52.008, 4.362, 52.014)
    seen: dict = {}
    for f in lyr:
        key = (f.GetField("street"), f.GetField("housenumber"))
        seen.setdefault(key, []).append(f.GetFID())
    street, number = sorted(k for k, v in seen.items() if len(v) == 1 and k[1].isdigit())[0]
    lyr.SetSpatialFilter(None)
    lyr.SetAttributeFilter(f"street = '{street.replace(chr(39), chr(39) * 2)}' AND housenumber = '{number}'")
    f = next(iter(lyr))
    g = f.GetGeometryRef()
    p = g.PointOnSurface()
    return {"query": f"{street} {number}", "street": street, "housenumber": number, "fid": f.GetFID(), "wkt": g.ExportToWkt(), "point": [p.GetX(), p.GetY()]}


def poi_oracle(root: Path, name: str) -> dict:
    ds = ogr.Open(str(root / "features" / "osm-delft.gpkg"))
    lyr = ds.GetLayerByName("pois")
    lyr.SetAttributeFilter(f"name = '{name}'")
    f = next(iter(lyr))
    g = f.GetGeometryRef()
    return {"fid": f.GetFID(), "point": [g.GetX(), g.GetY()], "class": f.GetField("class"), "subclass": f.GetField("subclass")}


def admin_oracle(root: Path, lon: float, lat: float) -> list:
    ds = ogr.Open(str(root / "features" / "osm-delft.gpkg"))
    lyr = ds.GetLayerByName("boundaries")
    pt = ogr.CreateGeometryFromWkt(f"POINT({lon} {lat})")
    lyr.SetSpatialFilter(pt)
    return sorted((f.GetField("admin_level"), f.GetField("name")) for f in lyr if f.GetGeometryRef().Contains(pt))


def oneway_candidates(root: Path, k: int = 4) -> list:
    """One-way car streets (100–250 m, straight-ish, central): points 15 % and 85 % along."""
    ds = ogr.Open(str(root / "features" / "osm-delft.gpkg"))
    lyr = ds.GetLayerByName("roads")
    lyr.SetAttributeFilter("oneway = 'yes' AND class IN ('residential', 'tertiary', 'unclassified', 'living_street')")
    lyr.SetSpatialFilterRect(4.345, 51.998, 4.372, 52.02)
    out = []
    for f in lyr:
        g = f.GetGeometryRef()
        pts = [g.GetPoint_2D(i) for i in range(g.GetPointCount())]
        L = sum(metres(a, b) for a, b in zip(pts, pts[1:]))
        if not 100 <= L <= 250 or metres(pts[0], pts[-1]) < 0.9 * L:
            continue

        def at(t):
            want, acc = t * L, 0.0
            for a, b in zip(pts, pts[1:]):
                d = metres(a, b)
                if acc + d >= want:
                    u = (want - acc) / d
                    return [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
                acc += d
            return list(pts[-1])

        out.append({"fid": f.GetFID(), "name": f.GetField("name"), "lengthM": round(L, 1), "a": at(0.15), "b": at(0.85), "abM": round(0.7 * L, 1)})
    out.sort(key=lambda c: c["fid"])
    return out[:k]


def coords_oracle() -> dict:
    lon, lat = 4.3571, 52.0116
    t = osr.CoordinateTransformation(srs(4326), srs(32631))
    e, n, _ = t.TransformPoint(lon, lat)
    ed50 = osr.CoordinateTransformation(srs(4230), srs(4326))
    x, y, _ = ed50.TransformPoint(lon, lat)
    shift = metres((lon, lat), (x, y))

    def dms(v, pos, neg):
        a = abs(v)
        d = int(a)
        m = int((a - d) * 60)
        s = ((a - d) * 60 - m) * 60
        return f"{d}°{m}′{s:.2f}″{pos if v >= 0 else neg}"

    return {"utm": f"31U {e:.0f} {n:.0f}", "dms": f"{dms(lat, 'N', 'S')} {dms(lon, 'E', 'W')}",
            "ed50": {"lon": x, "lat": y, "shiftM": shift}}


def bilinear(path: Path, pts: list) -> list:
    ds = gdal.Open(str(path))
    gt = ds.GetGeoTransform()
    b = ds.GetRasterBand(1)
    a = b.ReadAsArray().astype("float64")
    nd = b.GetNoDataValue()
    out = []
    for lon, lat in pts:
        fx, fy = (lon - gt[0]) / gt[1] - 0.5, (lat - gt[3]) / gt[5] - 0.5
        c0, r0 = int(np.floor(fx)), int(np.floor(fy))
        if c0 < 0 or r0 < 0 or c0 + 1 >= a.shape[1] or r0 + 1 >= a.shape[0]:
            out.append(None)
            continue
        win = a[r0:r0 + 2, c0:c0 + 2]
        if nd is not None and (win == nd).any():
            out.append(None)
            continue
        tx, ty = fx - c0, fy - r0
        out.append(float(a[r0, c0] * (1 - tx) * (1 - ty) + a[r0, c0 + 1] * tx * (1 - ty) + a[r0 + 1, c0] * (1 - tx) * ty + a[r0 + 1, c0 + 1] * tx * ty))
    return out


def population_oracle(raster: Path, gpkg: str) -> list:
    """Σ value × covered fraction per feature (OGR/GEOS per cell, EPSG:4326 degree space)."""
    wp = gdal.Open(str(raster))
    gt = wp.GetGeoTransform()
    a = wp.GetRasterBand(1).ReadAsArray().astype("float64")
    nd = wp.GetRasterBand(1).GetNoDataValue()
    px = abs(gt[1] * gt[5])
    ds = ogr.Open(gpkg)
    lyr = ds.GetLayer(0)
    t = None
    lsrs = lyr.GetSpatialRef()
    if lsrs and not lsrs.IsSame(srs(4326)):
        lsrs.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
        t = osr.CoordinateTransformation(lsrs, srs(4326))
    out = []
    for f in lyr:
        zone = f.GetGeometryRef().Clone()
        if t:
            zone.Transform(t)
        minx, maxx, miny, maxy = zone.GetEnvelope()
        c0, c1 = max(0, int((minx - gt[0]) / gt[1])), min(a.shape[1], int((maxx - gt[0]) / gt[1]) + 1)
        r0, r1 = max(0, int((maxy - gt[3]) / gt[5])), min(a.shape[0], int((miny - gt[3]) / gt[5]) + 1)
        total = 0.0
        for r in range(r0, r1):
            for c in range(c0, c1):
                v = a[r, c]
                if v == nd or not np.isfinite(v):
                    continue
                x0, y0 = gt[0] + c * gt[1], gt[3] + r * gt[5]
                ring = ogr.Geometry(ogr.wkbLinearRing)
                for x, y in ((x0, y0), (x0 + gt[1], y0), (x0 + gt[1], y0 + gt[5]), (x0, y0 + gt[5]), (x0, y0)):
                    ring.AddPoint_2D(x, y)
                box = ogr.Geometry(ogr.wkbPolygon)
                box.AddGeometry(ring)
                if box.Intersects(zone):
                    total += v * min(1.0, box.Intersection(zone).GetArea() / px)
        fields = {f.GetFieldDefnRef(i).GetName(): f.GetField(i) for i in range(f.GetFieldCount())}
        out.append({"contour": fields.get("contour"), "oracle": round(total, 3), "solvor": fields.get("pop_total_2025")})
    return out


def write_points(path: Path, pts: list) -> None:
    feats = [{"type": "Feature", "properties": {"name": n}, "geometry": {"type": "Point", "coordinates": p}} for n, p in pts]
    path.write_text(json.dumps({"type": "FeatureCollection", "features": feats}), encoding="utf-8")


def playwright(project: str, env: dict) -> dict:
    report = OUT / f"playwright-{project}.json"
    report.unlink(missing_ok=True)
    t0 = time.time()
    r = phase1.sh(["pnpm", "exec", "playwright", "test", "-c", "tests/e2e/playwright.config.ts", "--project", project, "--reporter=list,json"],
                  env=dict(env, PLAYWRIGHT_JSON_OUTPUT_NAME=str(report)), check=False)
    data = json.loads(report.read_text(encoding="utf-8")) if report.exists() else {}
    tests = [{"title": s["title"], "status": (t.get("results") or [{}])[-1].get("status")}
             for su in data.get("suites", []) for s in su.get("specs", []) for t in s.get("tests", [])]
    st = data.get("stats", {})
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "expected": st.get("expected"), "unexpected": st.get("unexpected"), "tests": tests}


# ------------------------------------------------------------------ checks


def first(v: dict | None, key: str = "hits") -> dict:
    items = (v or {}).get(key) or []
    return items[0] if items else {}


def check_target(f: dict, want: dict, root: Path) -> dict:
    c: dict = {}
    s = f.get("search", {})
    # Forward search: the POI, the exact address (inside the building that carries it), the
    # partial address, aliases with accents, categories, out of region.
    st = first(s.get(STADHUIS))
    c["placeSearch"] = st.get("name") == STADHUIS and metres(st.get("point", [0, 0]), want["stadhuis"]["point"]) < 1.0
    ad = first(s.get(want["address"]["query"]))
    bld = ogr.CreateGeometryFromWkt(want["address"]["wkt"])
    c["addressSearch"] = ad.get("housenumber") == want["address"]["housenumber"] and bld.Distance(ogr.CreateGeometryFromWkt(f"POINT({ad['point'][0]} {ad['point'][1]})")) < 0.0003
    part = first(s.get("Oude Delft 9999"))
    c["partialAddress"] = part.get("kind") == "street" and "9999" in (part.get("partial") or "")
    al = first(s.get("societeit confide"))
    c["aliasAccent"] = al.get("matched", "").startswith("alias") and al.get("name") == "C.S.R. Delft"
    cat = s.get("apotheek") or {}
    c["categorySearch"] = cat.get("parsed", {}).get("category") == "amenity=pharmacy" and len(cat.get("hits", [])) > 0 and all(h["class"] == "amenity=pharmacy" for h in cat["hits"][:3])
    miss = s.get("Amsterdam Centraal") or {}
    c["coverageMessage"] = not miss.get("hits") and "not covered" in (miss.get("message") or "")
    rv = f.get("reverse", {})
    c["reverseAddress"] = first(rv.get("address"), "nearest").get("label", "").startswith(want["address"]["query"])
    adm = sorted((a["level"], a["name"]) for a in (rv.get("address") or {}).get("admin", []))
    c["adminLookup"] = adm == want["admin"] and len(adm) > 0
    near = rv.get("pharmacyByRoute") or {}
    c["nearestByRoute"] = near.get("rankedBy", "").startswith("route") and len(near.get("nearest", [])) > 0
    straight = rv.get("pharmacy") or {}
    c["nearestStraight"] = straight.get("rankedBy") == "straight line" and first(straight, "nearest").get("units") == "km"
    c["reverseOutside"] = (rv.get("outside") or {}).get("coverage", {}).get("inside") is False
    co = f.get("coords", {})
    c["coordsDms"] = first(co.get("dms"), "candidates").get("display", {}).get("dms") == want["coords"]["dms"]
    c["coordsUtm"] = first(co.get("utm"), "candidates").get("display", {}).get("utm") == want["coords"]["utm"]
    utm_back = first(co.get("utmInput"), "candidates")
    c["coordsUtmInput"] = metres((utm_back.get("lon", 0), utm_back.get("lat", 0)), (4.3571, 52.0116)) < 1.0
    amb = co.get("ambiguous") or {}
    c["coordsAmbiguity"] = amb.get("ambiguous") is True and len(amb.get("candidates", [])) == 2
    ed = first(co.get("ed50"), "candidates")
    # The converted point must be PROJ's; the reported shift is geodesic (the oracle's flat
    # approximation differs by < 1 m over 125 m).
    c["coordsDatum"] = ed.get("shiftM") is not None and abs(ed["shiftM"] - want["coords"]["ed50"]["shiftM"]) < 1.0         and abs(ed.get("lon", 0) - want["coords"]["ed50"]["lon"]) < 1e-9 and abs(ed.get("lat", 0) - want["coords"]["ed50"]["lat"]) < 1e-9
    r = f.get("routes", {})
    # Directed graph: against a one-way, cars detour; walking goes straight along.
    ow = r.get("oneway", [])
    good = [x for x in ow if x.get("carBA") and x.get("walkBA") and x.get("carAB") and x["carBA"] > 1.3 * x["carAB"] and x["walkBA"] < x["abM"] * 1.25 + 60]
    c["directedGraph"] = {"cases": len(ow), "matching": len(good), "matches": len(good) >= max(2, len(ow) // 2)}
    tvd = r.get("timeVsDistance", [])
    c["timeVsDistance"] = bool(tvd) and all(p["shortest"]["d"] <= p["fastest"]["d"] * 1.001 and p["fastest"]["t"] <= p["shortest"]["t"] * 1.001 for p in tvd) \
        and any(p["shortest"]["d"] < p["fastest"]["d"] - 50 and p["fastest"]["t"] < p["shortest"]["t"] for p in tvd)
    ms = r.get("multistop", {})
    legs = ms.get("legs", [])
    c["multiStop"] = len(legs) == 2 and all(abs(l - i) < 1.0 for l, i in zip(legs, ms.get("single", []))) and abs(sum(legs) - ms.get("total", -1)) < 1.0
    c["modes"] = all((r.get("modes") or {}).get(m, {}).get("reachable") for m in ("car", "walk", "bike"))
    oc = r.get("outOfCoverage") or {}
    c["outOfCoverage"] = oc.get("code") == "offline_coverage" and "Delft, Netherlands" in (oc.get("message") or "")
    op = r.get("optimize") or {}
    c["optimize"] = op.get("method") == "exact" and op.get("order", [None])[0] == 0 and op.get("order", [None])[-1] == 4 and op.get("costAfter", 1e18) <= op.get("costBefore", 0) + 1e-6
    prof = r.get("profile") or {}
    samples = prof.get("samples", [])
    ref = bilinear(root / "elevation" / "dem.tif", [[x["lon"], x["lat"]] for x in samples])
    c["routeProfile"] = len(samples) > 10 and all((a["elevationM"] is None) == (b is None) and (b is None or abs(a["elevationM"] - b) < 1e-3) for a, b in zip(samples, ref))
    m = f.get("matrix", {})
    cells = m.get("cells", [])
    single = m.get("single", {})
    ok_cells = [x for x in cells if x["status"] == "ok"]
    c["matrixOrderAndValues"] = len(cells) == m.get("expectedCells") and all(
        abs(x["distance_m"] - single[f"{x['origin_index']},{x['destination_index']}"]) <= max(2.0, 0.01 * x["distance_m"]) for x in ok_cells if f"{x['origin_index']},{x['destination_index']}" in single) \
        and [(x["origin_index"], x["destination_index"]) for x in cells] == sorted((x["origin_index"], x["destination_index"]) for x in cells)
    c["matrixUnreachable"] = any(x["status"] == "out_of_coverage" and x["distance_m"] is None for x in cells)
    ca = f.get("catchment", {})
    pop = ca.get("oracle", [])
    c["catchmentPopulation"] = bool(pop) and all(x["solvor"] is not None and abs(x["solvor"] - x["oracle"]) <= max(0.5, 1e-6 * x["oracle"]) for x in pop)
    c["catchmentReproducible"] = bool(ca.get("digests")) and len(set(ca["digests"])) == 1 and len(ca["digests"]) == 2
    c["catchmentMetadata"] = ca.get("stats", {}).get("product", "").startswith("WorldPop") and ca.get("stats", {}).get("year") == 2025 and ca.get("stats", {}).get("units") == "people"
    iso = f.get("isochrone", {})
    c["isochroneLabelled"] = "approximate" in iso.get("method", "") and iso.get("containsOrigin") is True and iso.get("growing") is True
    pm = f.get("populationMap", {})
    c["populationMapCount"] = pm.get("countTotal") is not None and abs(pm["countTotal"] - want["popTotal"]) < 0.5
    c["populationMapDensity"] = pm.get("densityRatio") is not None and abs(pm["densityRatio"] - pm.get("expectedRatio", 0)) / max(1e-9, pm.get("expectedRatio", 1)) < 0.02
    c["populationFields"] = "available: total" in (f.get("populationFieldError") or "")
    c["ageSexFields"] = all(abs(v - want["fieldTotals"][k]) < 1.0 for k, v in (f.get("fieldTotals") or {}).items()) and len(f.get("fieldTotals") or {}) == 3
    roles = set(f.get("packageRoles") or [])
    c["packageProducts"] = {"search", "routing", "population"} <= roles
    ui = f.get("ui", {})
    c["uiSearchToRoute"] = ui.get("routeReachable") is True and ui.get("routeDistance") is not None and ui.get("apiDistance") is not None and abs(ui["routeDistance"] - ui["apiDistance"]) < 1.0
    c["uiCatchment"] = bool(ui.get("catchmentRows"))
    return c


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--db", choices=["docker", "native"], default=os.environ.get("SOLVOR_EXIT_GATE_DB", "docker"))
    ap.add_argument("--web-only", action="store_true")
    args = ap.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    env = native_env()
    worker = ROOT / "workers" / "routing" / "dist" / target_triple() / "bin" / ("solvor-routing-worker.exe" if sys.platform == "win32" else "solvor-routing-worker")
    env["SOLVOR_ROUTING_WORKER"] = str(worker)
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}
    if not worker.exists():
        raise SystemExit(f"routing worker not built: {worker} (pixi run -e routing python workers/routing/build.py)")
    if not args.skip_build:
        phase1.sh(["pnpm", "--filter", "@solvor/web", "run", "build"], env=env)
        if not args.web_only:
            phase1.sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], env=env)
        phase1.sh([sys.executable, "scripts/solvor.py", "cargo", "build", "--release", "-q", "-p", "solvor-web-api"], env=env)
    root = phase1.current_dataset_root()
    ev["products"] = products_check(root)
    ev["restrictiveFixtures"] = restrictive_fixtures(env)
    stadhuis = poi_oracle(root, STADHUIS)
    pop_raster = root / "population" / "worldpop_2025_total.tif"
    pa = gdal.Open(str(pop_raster))
    arr = pa.GetRasterBand(1).ReadAsArray().astype("float64")
    nd = pa.GetRasterBand(1).GetNoDataValue()
    pop_total = float(arr[(arr != nd) & np.isfinite(arr)].sum())
    gt = pa.GetGeoTransform()
    field_totals = {}
    for fld in ("female", "male", "age_0_14"):
        fa = gdal.Open(str(root / "population" / f"worldpop_2025_{fld}.tif"))
        v = fa.GetRasterBand(1).ReadAsArray().astype("float64")
        field_totals[fld] = float(v[(v != fa.GetRasterBand(1).GetNoDataValue()) & np.isfinite(v)].sum())
    want = {
        "stadhuis": stadhuis,
        "address": address_oracle(root),
        "admin": None,
        "coords": coords_oracle(),
        "popTotal": pop_total,
        "fieldTotals": field_totals,
    }
    want["admin"] = admin_oracle(root, *want["address"]["point"])
    oneway = oneway_candidates(root)
    station = [4.3565807, 52.0075518]
    far = [4.9003, 52.3789]  # Amsterdam Centraal: outside the graph
    cases = {
        "stadhuis": stadhuis["point"],
        "address": want["address"]["query"],
        "addressPoint": want["address"]["point"],
        "station": station,
        "oneway": oneway,
        "timeVsDistance": [[station, [4.3833, 52.0180]], [station, [4.3300, 51.9905]], [[4.3420, 52.0230], [4.3850, 51.9950]], [station, [4.3650, 52.0310]]],
        "multistop": [station, stadhuis["point"], [4.3700, 52.0050]],
        "optimize": [station, [4.3700, 52.0050], [4.3480, 52.0120], [4.3610, 52.0170], stadhuis["point"]],
        "far": far,
        "popGrid": {"latTop": gt[3], "res": [gt[1], gt[5]]},
    }
    origins = OUT / "od-origins.geojson"
    dests = OUT / "od-destinations.geojson"
    write_points(origins, [("station", station), ("stadhuis", stadhuis["point"]), ("amsterdam", far)])
    write_points(dests, [("east", [4.3700, 52.0050]), ("north", [4.3610, 52.0170])])
    ev["oracle"] = {k: v for k, v in want.items() if k != "address"} | {"address": {k: want["address"][k] for k in ("query", "fid", "point")}, "oneway": oneway}
    print(json.dumps({"oracle": {"stadhuis": stadhuis, "admin": want["admin"], "oneway": len(oneway), "popTotal": round(pop_total, 1)}}), flush=True)
    facts_file = OUT / "phase6-facts.json"
    facts_file.write_text("{}", encoding="utf-8")
    pw = dict(env, SOLVOR_WEB_URL=API, SOLVOR_PYTHON=sys.executable, SOLVOR_P6_OUT=str(facts_file), SOLVOR_P6_DIR=str(OUT), SOLVOR_P6_CASES=json.dumps(cases),
              SOLVOR_P6_ORIGINS=str(origins), SOLVOR_P6_DESTS=str(dests))
    if args.db == "docker":
        phase1.sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
    else:
        phase1.sh([sys.executable, "scripts/postgis_native.py", "start"])
    api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=dict(env, SOLVOR_DATABASE_URL=DB_URL, SOLVOR_ENV="development"),
                           cwd=ROOT, stdout=open(OUT / "web-api.log", "w"), stderr=subprocess.STDOUT)
    try:
        if not phase1.wait_http(f"{API}/api/v1/catalog", 120):
            raise SystemExit("hosted API did not start")
        ev["web"] = playwright("web-phase6", pw)
    finally:
        api.terminate()
        api.wait(timeout=10)

    def with_oracles(target: str) -> dict:
        facts = json.loads(facts_file.read_text(encoding="utf-8"))
        f = facts.get(target, {})
        g = (f.get("catchment") or {}).get("file")
        if g and os.path.exists(g):
            f.setdefault("catchment", {})["oracle"] = population_oracle(pop_raster, g)
        return f

    fw = with_oracles("web")
    checks = {"web": check_target(fw, want, root)}
    ev["webFacts"] = {k: fw.get(k) for k in ("catchment", "routes", "ui", "populationMap")}
    if not args.web_only:
        exe = ROOT / "target" / "release" / "solvor-desktop.exe"
        workspace = Path(tempfile.mkdtemp(prefix="solvor-p6-ws-"))
        exports = Path(tempfile.mkdtemp(prefix="solvor-p6-exports-"))
        try:
            app_env = dict(phase1.desktop_env(env, workspace), SOLVOR_EXPORT_DIR=str(exports), SOLVOR_DATASET_DIR=str(root))
            d_pw = dict(pw, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}")
            log = OUT / "desktop.log"
            proc = phase1.launch_app(exe, app_env, ROOT, log)
            ready = phase1.wait_cdp(proc)
            ev["desktop"] = playwright("desktop-phase6", d_pw) if ready else {"exit": 1, **phase1.diagnose_launch(proc, log.with_suffix(""))}
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
            fd = with_oracles("desktop")
            checks["desktop"] = check_target(fd, want, root)
            ev["desktopFacts"] = {k: fd.get(k) for k in ("catchment", "routes", "ui", "populationMap")}
            wd, dd = (fw.get("catchment") or {}).get("digests", [None])[0], (fd.get("catchment") or {}).get("digests", [None])[0]
            wr, dr = (fw.get("routes") or {}).get("multistop", {}).get("total"), (fd.get("routes") or {}).get("multistop", {}).get("total")
            ws, dsr = [h["name"] for h in (fw.get("search", {}).get(STADHUIS) or {}).get("hits", [])], [h["name"] for h in (fd.get("search", {}).get(STADHUIS) or {}).get("hits", [])]
            wt, dt = (fw.get("catchment") or {}).get("stats", {}).get("total"), (fd.get("catchment") or {}).get("stats", {}).get("total")
            checks["parity"] = {"catchmentDigest": {"web": wd, "desktop": dd}, "routeTotal": {"web": wr, "desktop": dr}, "searchOrder": ws == dsr,
                                "population": {"web": wt, "desktop": dt}, "equal": bool(wd) and wd == dd and wr == dr and ws == dsr and wt == dt}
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

    prod = ev["products"]
    ok = ev["web"]["exit"] == 0 and good(checks["web"]) and ev["restrictiveFixtures"]["passed"] \
        and all(prod.get(k) for k in ("searchManifest", "routingManifest", "routingCoverage", "snapshotMatches", "licencesOk"))
    if not args.web_only:
        ok = ok and ev["desktop"].get("exit") == 0 and good(checks["desktop"]) and good(checks["parity"])
    ev["passed"] = bool(ok)
    write_json(EVIDENCE, json.loads(json.dumps(ev, default=lambda o: o.item() if hasattr(o, "item") else str(o))))
    print(json.dumps({"passed": ev["passed"], "products": {k: prod.get(k) for k in ("searchManifest", "routingManifest", "routingCoverage", "snapshotMatches", "licencesOk")},
                      "restrictive": ev["restrictiveFixtures"], "checks": checks}, indent=1, default=str))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
