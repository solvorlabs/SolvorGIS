"""Build the Phase 0 fixture set from pinned public sources and synthetic oracles.

Usage (repository root):
    pixi run python pipelines/public-data/build_fixtures.py [--only NAME ...] [--offline]

Small, redistributable fixtures are written to fixtures/small/ and committed.
Large upstream payloads are written to fixtures/large/data/ (git-ignored) and
listed in the signed fixtures/large/manifest.json; `pixi run fixture-sync`
fetches and verifies them. Every fixture records its source, licence,
original metadata and expected values in fixtures/manifest.json.
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import gzip
import io
import json
import math
import sys
import zipfile
from pathlib import Path

import numpy as np
import requests
from osgeo import gdal, ogr, osr

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import ROOT, sha256_file, write_json  # noqa: E402

gdal.UseExceptions()
ogr.UseExceptions()
osr.UseExceptions()

SMALL = ROOT / "fixtures" / "small"
LARGE = ROOT / "fixtures" / "large" / "data"
META = ROOT / "fixtures" / "manifest.json"
UA = {"User-Agent": "SolvorFixtureBuilder/0.1 (+https://github.com/solvor-gis)"}
TODAY = dt.date.today().isoformat()

# Study areas -----------------------------------------------------------------
DELFT_BBOX = (4.350, 52.003, 4.366, 52.014)  # OSM, vectors, Overture, population
FIRENZE_IMG_BBOX = (11.235, 43.760, 11.270, 43.780)  # two-date optical clip
FIRENZE_DEM_BBOX = (11.250, 43.780, 11.350, 43.840)  # hilly DEM for terrain/hydrology
FIRENZE_PMTILES_BBOX = (11.221, 43.752, 11.288, 43.796)  # extent of firenze.pmtiles (shell proof)

# Pinned upstream payloads (large, fetched by fixture-sync) ----------------------
LARGE_SOURCES = {
    "firenze.pmtiles": {
        "url": "https://pmtiles.io/protomaps(vector)ODbL_firenze.pmtiles",
        "kind": "vector-tiles",
        "source": "Protomaps Firenze basemap extract",
        "redistribution": "ODbL-1.0 (OpenStreetMap derived)",
        "attribution": {"text": "© OpenStreetMap contributors, Protomaps", "licence": "ODbL-1.0",
                        "url": "https://www.openstreetmap.org/copyright"},
    },
    "Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif": {
        "url": "https://copernicus-dem-30m.s3.amazonaws.com/Copernicus_DSM_COG_10_N43_00_E011_00_DEM/"
               "Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif",
        "kind": "raster-dem-cog",
        "source": "Copernicus DEM GLO-30 (AWS open data)",
        "redistribution": "Copernicus DEM GLO-30 licence: free redistribution with attribution",
        "attribution": {"text": "© DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided "
                                "under COPERNICUS by the European Union and ESA",
                        "licence": "Copernicus-DEM-GLO-30",
                        "url": "https://spacedata.copernicus.eu/collections/copernicus-digital-elevation-model"},
    },
    "T31UET_20250404T104641_B01.jp2": {
        "url": "https://storage.googleapis.com/gcp-public-data-sentinel-2/tiles/31/U/ET/"
               "S2C_MSIL1C_20250404T104641_N0511_R051_T31UET_20250404T143109.SAFE/GRANULE/"
               "L1C_T31UET_A003024_20250404T104824/IMG_DATA/T31UET_20250404T104641_B01.jp2",
        "kind": "raster-jpeg2000",
        "source": "Sentinel-2 L1C (Google Cloud public dataset), band B01 60 m",
        "redistribution": "Copernicus Sentinel data terms: free use and redistribution with attribution",
        "attribution": {"text": "Contains modified Copernicus Sentinel data 2025",
                        "licence": "Copernicus-Sentinel-Data-Terms"},
    },
    "nld_pop_2025_CN_100m_R2025A_v1.tif": {
        "url": "https://data.worldpop.org/GIS/Population/Global_2015_2030/R2025A/2025/NLD/v1/100m/"
               "constrained/nld_pop_2025_CN_100m_R2025A_v1.tif",
        "kind": "raster-population",
        "source": "WorldPop Global2 R2025A constrained 100 m, Netherlands 2025",
        "redistribution": "CC-BY-4.0",
        "attribution": {"text": "WorldPop (www.worldpop.org), University of Southampton", "licence": "CC-BY-4.0",
                        "url": "https://www.worldpop.org"},
    },
    "NLM00006260.csv.gz": {
        "url": "https://www.ncei.noaa.gov/pub/data/ghcn/daily/by_station/NLM00006260.csv.gz",
        "kind": "observations",
        "source": "NOAA NCEI GHCN-Daily, station NLM00006260 (De Bilt)",
        "redistribution": "Public domain (US Government work); cite NOAA NCEI",
        "attribution": {"text": "NOAA National Centers for Environmental Information, GHCN-Daily",
                        "licence": "Public-Domain-US-Gov"},
    },
    "nl_nsgi_rdtrans2018.tif": {
        "url": "https://cdn.proj.org/nl_nsgi_rdtrans2018.tif",
        "kind": "crs-grid",
        "source": "PROJ-data grid nl_nsgi_rdtrans2018 (RDNAPTRANS2018 horizontal)",
        "redistribution": "Public domain (NSGI) via PROJ-data",
        "attribution": {"text": "Nederlandse Samenwerking Geodetische Infrastructuur (NSGI)",
                        "licence": "Public-Domain"},
    },
}

CC0_SOLVOR = {"text": "Solvor GIS test fixture", "licence": "CC0-1.0"}
OSM_ATTR = {"text": "© OpenStreetMap contributors", "licence": "ODbL-1.0",
            "url": "https://www.openstreetmap.org/copyright"}
COP_S2_ATTR = {"text": "Contains modified Copernicus Sentinel data 2025",
               "licence": "Copernicus-Sentinel-Data-Terms"}

ENTRIES: dict[str, dict] = {}


def record(path: Path, **fields) -> None:
    rel = path.relative_to(ROOT / "fixtures").as_posix()
    ENTRIES[rel] = {"path": rel, **fields}


def fetch(url: str, dest: Path, timeout: int = 600) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists() and dest.stat().st_size > 0:
        return dest
    print(f"  fetch {url}", flush=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    with requests.get(url, headers=UA, stream=True, timeout=timeout) as r:
        r.raise_for_status()
        with open(tmp, "wb") as f:
            for chunk in r.iter_content(1 << 20):
                f.write(chunk)
    tmp.replace(dest)
    return dest


# ---------------------------------------------------------------------------
# Large upstream payloads
# ---------------------------------------------------------------------------
def build_large() -> None:
    for name, meta in LARGE_SOURCES.items():
        fetch(meta["url"], LARGE / name)


# ---------------------------------------------------------------------------
# OSM extract and synthetic routing graph
# ---------------------------------------------------------------------------
def build_osm() -> None:
    import subprocess

    out_dir = SMALL / "osm"
    out_dir.mkdir(parents=True, exist_ok=True)
    xml = ROOT / "fixtures" / "large" / "data" / "delft-overpass.osm"
    w, s, e, n = DELFT_BBOX
    if not xml.exists():
        fetch(f"https://overpass-api.de/api/map?bbox={w},{s},{e},{n}", xml)
    pbf = out_dir / "delft.osm.pbf"
    subprocess.run(["osmium", "cat", "--overwrite", "-o", str(pbf), str(xml)], check=True)
    info = json.loads(subprocess.check_output(["osmium", "fileinfo", "-e", "-j", str(pbf)], text=True))
    data = info["data"]
    record(pbf, bytes=0, sha256="", kind="osm-pbf", source="OpenStreetMap via Overpass API /map",
           sourceUrl=f"https://overpass-api.de/api/map?bbox={w},{s},{e},{n}", retrieved=TODAY,
           redistribution="ODbL-1.0", attribution=OSM_ATTR,
           originalMetadata={"bbox": list(DELFT_BBOX), "timestamp_last": data["timestamp"]["last"]},
           expected={"nodes": data["count"]["nodes"], "ways": data["count"]["ways"],
                     "relations": data["count"]["relations"]})
    build_synthetic_graph(out_dir)


# Synthetic network laid out in metres around an Atlantic origin so it can never
# be confused with real data. Each component isolates one routing rule.
SYN_ORIGIN = (-30.0, 40.0)
SYN_NODES = {
    # component 1: shortest vs fastest
    "A": (0, 0), "B": (1000, 0), "C": (0, 600), "D": (1000, 600),
    # component 2: one-way and pedestrian contraflow
    "E": (0, 2000), "F": (800, 2000), "G": (0, 2500), "H": (800, 2500),
    # component 3: turn restriction
    "J": (0, 4000), "K": (800, 4000), "L": (800, 4500), "M": (0, 4600),
    # component 4: mode permissions
    "P": (2000, 0), "Q": (2600, 0), "R": (2000, 500), "S": (2600, 500),
    # component 5: unreachable island
    "U": (4000, 4000), "V": (4200, 4000),
}
SYN_WAYS = [
    # id, nodes, tags
    (101, ["A", "B"], {"highway": "residential", "maxspeed": "30"}),
    (102, ["A", "C"], {"highway": "primary", "maxspeed": "100"}),
    (103, ["C", "D"], {"highway": "primary", "maxspeed": "100"}),
    (104, ["D", "B"], {"highway": "primary", "maxspeed": "100"}),
    (201, ["E", "F"], {"highway": "residential", "maxspeed": "30", "oneway": "yes"}),
    (202, ["E", "G"], {"highway": "residential", "maxspeed": "30"}),
    (203, ["G", "H"], {"highway": "residential", "maxspeed": "30"}),
    (204, ["H", "F"], {"highway": "residential", "maxspeed": "30"}),
    (301, ["J", "K"], {"highway": "primary", "maxspeed": "100"}),
    (302, ["K", "L"], {"highway": "primary", "maxspeed": "100"}),
    (303, ["J", "M"], {"highway": "residential", "maxspeed": "30"}),
    (304, ["M", "L"], {"highway": "residential", "maxspeed": "30"}),
    (401, ["P", "Q"], {"highway": "footway", "bicycle": "no"}),
    (402, ["P", "R"], {"highway": "residential", "maxspeed": "30"}),
    (403, ["R", "S"], {"highway": "residential", "maxspeed": "30"}),
    (404, ["S", "Q"], {"highway": "cycleway", "foot": "no"}),
    (501, ["U", "V"], {"highway": "residential", "maxspeed": "30"}),
]
SYN_RESTRICTIONS = [
    # J->K then left onto K->L is forbidden for cars
    (9001, {"type": "restriction", "restriction": "no_left_turn"}, 301, "K", 302),
]


def syn_lonlat(xy: tuple[float, float]) -> tuple[float, float]:
    lon0, lat0 = SYN_ORIGIN
    lat = lat0 + xy[1] / 111_132.0
    lon = lon0 + xy[0] / (111_320.0 * math.cos(math.radians(lat0)))
    return round(lon, 7), round(lat, 7)


def build_synthetic_graph(out_dir: Path) -> None:
    ids = {name: i + 1 for i, name in enumerate(SYN_NODES)}
    ts = "2026-01-01T00:00:00Z"
    lines = ['<?xml version="1.0" encoding="UTF-8"?>',
             '<osm version="0.6" generator="solvor-fixture-builder">']
    for name, xy in SYN_NODES.items():
        lon, lat = syn_lonlat(xy)
        lines.append(f'  <node id="{ids[name]}" version="1" timestamp="{ts}" lat="{lat}" lon="{lon}">'
                     f'<tag k="name" v="{name}"/></node>')
    for wid, nodes, tags in SYN_WAYS:
        lines.append(f'  <way id="{wid}" version="1" timestamp="{ts}">')
        lines += [f'    <nd ref="{ids[n]}"/>' for n in nodes]
        lines += [f'    <tag k="{k}" v="{v}"/>' for k, v in tags.items()]
        lines.append(f'    <tag k="name" v="way {wid}"/>')
        lines.append("  </way>")
    for rid, tags, from_way, via, to_way in SYN_RESTRICTIONS:
        lines.append(f'  <relation id="{rid}" version="1" timestamp="{ts}">')
        lines.append(f'    <member type="way" ref="{from_way}" role="from"/>')
        lines.append(f'    <member type="node" ref="{ids[via]}" role="via"/>')
        lines.append(f'    <member type="way" ref="{to_way}" role="to"/>')
        lines += [f'    <tag k="{k}" v="{v}"/>' for k, v in tags.items()]
        lines.append("  </relation>")
    lines.append("</osm>")
    path = out_dir / "synthetic-restrictions.osm"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    expected = synthetic_oracle()
    exp_path = out_dir / "synthetic-restrictions.expected.json"
    write_json(exp_path, expected)
    record(path, bytes=0, sha256="", kind="osm-xml-synthetic", source="Solvor synthetic routing oracle",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
           originalMetadata={"origin_lonlat": list(SYN_ORIGIN), "layout": "metres east/north of origin"},
           expected={"oracle": "synthetic-restrictions.expected.json"})
    record(exp_path, bytes=0, sha256="", kind="oracle", source="independent Dijkstra in build_fixtures.py",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR)


def synthetic_oracle() -> dict:
    """Independent Dijkstra over the synthetic network (no Valhalla code involved)."""
    import heapq

    def length(a: str, b: str) -> float:
        (x1, y1), (x2, y2) = SYN_NODES[a], SYN_NODES[b]
        return math.hypot(x2 - x1, y2 - y1)

    def allowed(tags: dict, mode: str) -> bool:
        hw = tags["highway"]
        if mode == "auto":
            return hw in ("residential", "primary")
        if mode == "pedestrian":
            return tags.get("foot") != "no" and hw in ("residential", "primary", "footway", "cycleway")
        if mode == "bicycle":
            return tags.get("bicycle") != "no" and hw in ("residential", "primary", "cycleway", "footway")
        raise ValueError(mode)

    # directed edges: (from, to, way_id, length_m, speed_kmh)
    edges = []
    for wid, nodes, tags in SYN_WAYS:
        for a, b in zip(nodes, nodes[1:]):
            speed = float(tags.get("maxspeed", 5))
            edges.append((a, b, wid, length(a, b), speed, tags, True))
            edges.append((b, a, wid, length(a, b), speed, tags, tags.get("oneway") != "yes"))

    banned = {(fw, via, tw) for _, _, fw, via, tw in SYN_RESTRICTIONS}

    def route(src: str, dst: str, mode: str, metric: str):
        # state = (node, incoming way) so turn restrictions can be honoured
        start = (src, None)
        best = {start: 0.0}
        prev: dict = {}
        pq = [(0.0, src, None)]
        while pq:
            cost, node, inway = heapq.heappop(pq)
            if cost > best.get((node, inway), math.inf):
                continue
            if node == dst:
                path, st = [node], (node, inway)
                while st in prev:
                    st = prev[st]
                    path.append(st[0])
                path.reverse()
                dist = sum(length(a, b) for a, b in zip(path, path[1:]))
                return {"nodes": path, "distance_m": round(dist, 1)}
            for a, b, wid, ln, speed, tags, forward_ok in edges:
                if a != node or not allowed(tags, mode):
                    continue
                if mode == "auto" and not forward_ok:
                    continue
                if mode == "auto" and inway is not None and (inway, node, wid) in banned:
                    continue
                if wid == inway:  # no U-turn back along the same way
                    pass
                step = ln if metric == "distance" else ln / (speed / 3.6)
                nc = cost + step
                st = (b, wid)
                if nc < best.get(st, math.inf):
                    best[st] = nc
                    prev[st] = (node, inway)
                    heapq.heappush(pq, (nc, b, wid))
        return None

    cases = {
        "fastest_A_B_auto": ("A", "B", "auto", "time"),
        "shortest_A_B_auto": ("A", "B", "auto", "distance"),
        "oneway_E_F_auto": ("E", "F", "auto", "time"),
        "oneway_F_E_auto": ("F", "E", "auto", "time"),
        "oneway_F_E_pedestrian": ("F", "E", "pedestrian", "distance"),
        "turn_J_L_auto": ("J", "L", "auto", "time"),
        "turn_J_L_pedestrian": ("J", "L", "pedestrian", "distance"),
        "mode_P_Q_pedestrian": ("P", "Q", "pedestrian", "distance"),
        "mode_P_Q_bicycle": ("P", "Q", "bicycle", "distance"),
        "island_A_U_auto": ("A", "U", "auto", "time"),
    }
    out = {"origin_lonlat": list(SYN_ORIGIN),
           "nodes": {k: list(syn_lonlat(v)) for k, v in SYN_NODES.items()},
           "routes": {}}
    for key, (a, b, mode, metric) in cases.items():
        out["routes"][key] = {"from": a, "to": b, "mode": mode, "metric": metric,
                              "result": route(a, b, mode, metric)}
    # Matrix: sources A,E ; targets B,F (auto, time metric distances)
    out["matrix_auto"] = {
        "sources": ["A", "E"], "targets": ["B", "F"],
        "distance_m": [[(r or {}).get("distance_m") for r in (route(s, t, "auto", "time") for t in ["B", "F"])]
                       for s in ["A", "E"]],
    }
    # Optimized route A,{B,C},D with fixed endpoints; expected order by brute force on oracle times
    import itertools

    def ttime(a, b):
        r = route(a, b, "auto", "time")
        return sum(length(x, y) / (speed_of(x, y) / 3.6) for x, y in zip(r["nodes"], r["nodes"][1:]))

    def speed_of(a, b):
        for wid, nodes, tags in SYN_WAYS:
            if (a, b) in zip(nodes, nodes[1:]) or (b, a) in zip(nodes, nodes[1:]):
                return float(tags.get("maxspeed", 5))
        raise KeyError((a, b))

    best_order = min(itertools.permutations(["B", "C"]),
                     key=lambda p: ttime("A", p[0]) + ttime(p[0], p[1]) + ttime(p[1], "D"))
    out["optimized_auto"] = {"input": ["A", "B", "C", "D"], "expected": ["A", *best_order, "D"]}
    out["isochrone_auto"] = {
        "center": "A",
        "time_minutes_0_5": {"inside": ["C"], "outside": ["D", "B"]},
        "distance_km_0_8": {"inside": ["C"], "outside": ["D", "B"]},
    }
    out["coverage"] = {"outside_lonlat": [SYN_ORIGIN[0] + 1.0, SYN_ORIGIN[1] + 1.0]}
    return out


# ---------------------------------------------------------------------------
# Vector fixtures
# ---------------------------------------------------------------------------
GEOMETRY_CASES = [
    # fid, name, wkt, expected validity, note
    (1, "valid_square", "POLYGON((4.351 52.004,4.353 52.004,4.353 52.006,4.351 52.006,4.351 52.004))", True,
     "simple valid polygon"),
    (2, "bowtie", "POLYGON((4.354 52.004,4.356 52.006,4.356 52.004,4.354 52.006,4.354 52.004))", False,
     "self-intersection at (4.355 52.005)"),
    (3, "with_hole", "POLYGON((4.357 52.004,4.361 52.004,4.361 52.008,4.357 52.008,4.357 52.004),"
     "(4.358 52.005,4.360 52.005,4.360 52.007,4.358 52.007,4.358 52.005))", True, "polygon with interior ring"),
    (4, "hole_outside_shell", "POLYGON((4.362 52.004,4.363 52.004,4.363 52.005,4.362 52.005,4.362 52.004),"
     "(4.364 52.004,4.365 52.004,4.365 52.005,4.364 52.005,4.364 52.004))", False, "interior ring outside shell"),
    (5, "multipart", "MULTIPOLYGON(((4.351 52.010,4.352 52.010,4.352 52.011,4.351 52.011,4.351 52.010)),"
     "((4.353 52.010,4.354 52.010,4.354 52.011,4.353 52.011,4.353 52.010)))", True, "two disjoint parts"),
    (6, "empty", "POLYGON EMPTY", True, "empty geometry"),
    (7, "null_geometry", None, None, "feature without geometry"),
    (8, "spike", "POLYGON((4.355 52.010,4.357 52.010,4.357 52.012,4.3565 52.012,4.3565 52.0135,"
     "4.3565 52.012,4.355 52.012,4.355 52.010))", False, "zero-width spike (self-touching ring)"),
    (9, "antimeridian", "POLYGON((179.5 -17,-179.5 -17,-179.5 -16,179.5 -16,179.5 -17))", True,
     "crosses the antimeridian when interpreted on the sphere; planar bbox spans 359 degrees"),
    (10, "high_latitude", "POLYGON((15 78,16 78,16 78.5,15 78.5,15 78))", True, "Svalbard, high latitude"),
    (11, "fid_collision_a", "POINT(4.358 52.012)", True, "shares source id 'X-1' with fid 12"),
    (12, "fid_collision_b", "POINT(4.359 52.012)", True, "shares source id 'X-1' with fid 11"),
    (13, "line_self_cross", "LINESTRING(4.360 52.010,4.362 52.012,4.362 52.010,4.360 52.012)", True,
     "self-crossing line is valid but not simple"),
]


def build_vectors() -> None:
    out_dir = SMALL / "vector"
    out_dir.mkdir(parents=True, exist_ok=True)
    # GeoJSON (EPSG:4326)
    feats, expected = [], {}
    for fid, name, wkt, valid, note in GEOMETRY_CASES:
        geom = None
        if wkt is not None:
            g = ogr.CreateGeometryFromWkt(wkt)
            geom = json.loads(g.ExportToJson()) if not g.IsEmpty() else {"type": "Polygon", "coordinates": []}
            area = None
            if not g.IsEmpty() and g.GetGeometryType() in (ogr.wkbPolygon, ogr.wkbMultiPolygon):
                area = round(g.Area(), 12)
            expected[str(fid)] = {"name": name, "is_valid": valid, "planar_area_deg2": area,
                                  "is_simple": bool(g.IsSimple()) if not g.IsEmpty() else True}
        else:
            expected[str(fid)] = {"name": name, "is_valid": None}
        src_id = "X-1" if name.startswith("fid_collision") else f"case-{fid}"
        feats.append({"type": "Feature", "id": fid,
                      "properties": {"fid": fid, "name": name, "source_id": src_id, "note": note},
                      "geometry": geom})
    gj = out_dir / "geometry_cases.geojson"
    gj.write_text(json.dumps({"type": "FeatureCollection", "features": feats}, indent=1) + "\n", encoding="utf-8")
    record(gj, bytes=0, sha256="", kind="vector-geojson", source="Solvor-authored geometry cases",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
           expected={"feature_count": len(feats),
                     "invalid_fids": [str(c[0]) for c in GEOMETRY_CASES if c[3] is False],
                     "per_feature": expected})

    # Projected CRS case: same geometries reprojected to RD New (EPSG:28992) in a GeoPackage
    gpkg = out_dir / "geometry_cases_rd.gpkg"
    gpkg.unlink(missing_ok=True)
    gdal.VectorTranslate(str(gpkg), str(gj), format="GPKG", dstSRS="EPSG:28992",
                         SQLStatement="SELECT * FROM geometry_cases WHERE fid NOT IN (9, 10)",
                         SQLDialect="SQLITE", layerName="geometry_cases_rd")
    ds = ogr.Open(str(gpkg))
    lyr = ds.GetLayer(0)
    f1 = next(f for f in lyr if f.GetField("name") == "valid_square")
    env = f1.GetGeometryRef().GetEnvelope()
    record(gpkg, bytes=0, sha256="", kind="vector-gpkg-projected", source="geometry_cases.geojson reprojected",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
           expected={"crs": "EPSG:28992", "feature_count": lyr.GetFeatureCount(),
                     "valid_square_envelope_rd": [round(v, 2) for v in env]})
    ds = None

    # Delft roads/buildings GeoPackage from the OSM extract
    pbf = SMALL / "osm" / "delft.osm.pbf"
    delft = out_dir / "delft.gpkg"
    delft.unlink(missing_ok=True)
    gdal.VectorTranslate(str(delft), str(pbf), format="GPKG", layerName="roads",
                         SQLStatement="SELECT osm_id, name, highway, geometry FROM lines WHERE highway IS NOT NULL",
                         SQLDialect="SQLITE", dstSRS="EPSG:4326", geometryType="LINESTRING")
    gdal.VectorTranslate(str(delft), str(pbf), format="GPKG", accessMode="update", layerName="buildings",
                         SQLStatement="SELECT osm_way_id, name, building, geometry FROM multipolygons "
                                      "WHERE building IS NOT NULL",
                         SQLDialect="SQLITE", dstSRS="EPSG:4326", geometryType="MULTIPOLYGON")
    ds = ogr.Open(str(delft))
    counts = {ds.GetLayer(i).GetName(): ds.GetLayer(i).GetFeatureCount() for i in range(ds.GetLayerCount())}
    ds = None
    record(delft, bytes=0, sha256="", kind="vector-gpkg", source="delft.osm.pbf converted with GDAL OSM driver",
           redistribution="ODbL-1.0", attribution=OSM_ATTR, expected={"layer_feature_counts": counts})

    # Vector tiles (PMTiles/MVT) built by GDAL from the Delft GeoPackage
    tiles = SMALL / "tiles"
    tiles.mkdir(parents=True, exist_ok=True)
    pm = tiles / "delft.pmtiles"
    pm.unlink(missing_ok=True)
    gdal.VectorTranslate(str(pm), str(delft), format="PMTiles", dstSRS="EPSG:3857",
                         datasetCreationOptions=["MINZOOM=12", "MAXZOOM=16", "NAME=delft"])
    record(pm, bytes=0, sha256="", kind="vector-tiles-pmtiles", source="delft.gpkg via GDAL PMTiles driver",
           redistribution="ODbL-1.0", attribution=OSM_ATTR, expected={"minzoom": 12, "maxzoom": 16})

    # Zipped Shapefile (real upstream file, Natural Earth public domain)
    ne = out_dir / "ne_110m_admin_0_countries.zip"
    fetch("https://naciscdn.org/naturalearth/110m/cultural/ne_110m_admin_0_countries.zip", ne)
    ds = ogr.Open(f"/vsizip/{ne.as_posix()}/ne_110m_admin_0_countries.shp")
    lyr = ds.GetLayer(0)
    nfeat = lyr.GetFeatureCount()
    fiji = [f for f in lyr if f.GetField("ADMIN") == "Fiji"]
    fiji_env = fiji[0].GetGeometryRef().GetEnvelope() if fiji else None
    record(ne, bytes=0, sha256="", kind="vector-shapefile-zip", source="Natural Earth 1:110m Admin 0 countries",
           sourceUrl="https://naciscdn.org/naturalearth/110m/cultural/ne_110m_admin_0_countries.zip",
           retrieved=TODAY, redistribution="Public domain (Natural Earth)",
           attribution={"text": "Made with Natural Earth", "licence": "Public-Domain",
                        "url": "https://www.naturalearthdata.com"},
           expected={"feature_count": nfeat, "fiji_envelope": fiji_env,
                     "encoding": ds.GetLayer(0).GetMetadataItem("SOURCE_ENCODING", "SHAPEFILE")})
    ds = None

    # KML and KMZ (Solvor-authored)
    kml = """<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2">
<Document><name>Delft places</name>
<Placemark><name>Oude Kerk</name><Point><coordinates>4.3553,52.0127,0</coordinates></Point></Placemark>
<Placemark><name>Nieuwe Kerk</name><Point><coordinates>4.3608,52.0122,0</coordinates></Point></Placemark>
<Placemark><name>Walk</name><LineString><coordinates>4.3553,52.0127,0 4.3580,52.0119,0 4.3608,52.0122,0</coordinates></LineString></Placemark>
<Placemark><name>Markt</name><Polygon><outerBoundaryIs><LinearRing><coordinates>4.3585,52.0114,0 4.3602,52.0114,0 4.3602,52.0122,0 4.3585,52.0122,0 4.3585,52.0114,0</coordinates></LinearRing></outerBoundaryIs></Polygon></Placemark>
</Document></kml>
"""
    kml_path = out_dir / "places.kml"
    kml_path.write_text(kml, encoding="utf-8")
    kmz_path = out_dir / "places.kmz"
    with zipfile.ZipFile(kmz_path, "w", zipfile.ZIP_DEFLATED) as z:
        info = zipfile.ZipInfo("doc.kml", date_time=(2026, 1, 1, 0, 0, 0))
        z.writestr(info, kml)
    for p, kind in ((kml_path, "vector-kml"), (kmz_path, "vector-kmz")):
        record(p, bytes=0, sha256="", kind=kind, source="Solvor-authored", redistribution="CC0-1.0 (Solvor-authored)",
               attribution=CC0_SOLVOR, expected={"feature_count": 4, "geometry_types": ["Point", "Point",
                                                 "LineString", "Polygon"],
                                                 "oude_kerk_lonlat": [4.3553, 52.0127]})

    # Overture buildings GeoParquet (real Overture encoding)
    import subprocess

    pq = out_dir / "overture_buildings_delft.parquet"
    if not pq.exists():
        w, s, e, n = DELFT_BBOX
        subprocess.run(["overturemaps", "download", f"--bbox={w},{s},{e},{n}", "-f", "geoparquet",
                        "-t", "building", "-o", str(pq)], check=True)
    import pyarrow.parquet as papq

    md = papq.read_metadata(pq)
    geo = json.loads(md.metadata[b"geo"]) if b"geo" in (md.metadata or {}) else {}
    tbl = papq.read_table(pq, columns=["id", "height"])
    heights = [h for h in tbl.column("height").to_pylist() if h is not None]
    record(pq, bytes=0, sha256="", kind="vector-geoparquet", source="Overture Maps buildings theme",
           sourceUrl="s3://overturemaps-us-west-2/release/ (via overturemaps CLI 2.1.1)", retrieved=TODAY,
           redistribution="ODbL-1.0 (Overture buildings incorporate OpenStreetMap)",
           attribution={"text": "© OpenStreetMap contributors, Overture Maps Foundation", "licence": "ODbL-1.0",
                        "url": "https://docs.overturemaps.org/attribution/"},
           originalMetadata={"geo": geo, "num_rows": md.num_rows, "num_row_groups": md.num_row_groups},
           expected={"num_rows": md.num_rows, "with_height": len(heights),
                     "max_height_m": max(heights) if heights else None})


def build_tables() -> None:
    import openpyxl

    out_dir = SMALL / "table"
    out_dir.mkdir(parents=True, exist_ok=True)
    rows = [
        ("Oude Kerk", 52.0127, 4.3553, "52°00'45.7\"N", "4°21'19.1\"E"),
        ("Nieuwe Kerk", 52.0122, 4.3608, "52°00'43.9\"N", "4°21'38.9\"E"),
        ("TU Delft Aula", 51.9990, 4.3787, "51°59'56.4\"N", "4°22'43.3\"E"),
        ("Delft station", 52.0067, 4.3563, "52°00'24.1\"N", "4°21'22.7\"E"),
        ("Bad row", None, 4.36, "", ""),
    ]
    xlsx = out_dir / "coordinates.xlsx"
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "places"
    ws.append(["name", "latitude", "longitude", "lat_dms", "lon_dms"])
    for r in rows:
        ws.append(list(r))
    wb.properties.created = dt.datetime(2026, 1, 1)
    wb.properties.modified = dt.datetime(2026, 1, 1)
    wb.save(xlsx)
    csv_path = out_dir / "coordinates.csv"
    with open(csv_path, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["name", "latitude", "longitude", "lat_dms", "lon_dms"])
        for r in rows:
            w.writerow(["" if v is None else v for v in r])
    for p, kind in ((xlsx, "table-xlsx"), (csv_path, "table-csv")):
        record(p, bytes=0, sha256="", kind=kind, source="Solvor-authored coordinate workbook",
               redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
               expected={"rows": 5, "valid_coordinate_rows": 4, "invalid_rows": [5],
                         "columns": {"x": "longitude", "y": "latitude"}, "crs": "EPSG:4326"})

    # GHCN-Daily subset (June 2025, De Bilt)
    src = LARGE / "NLM00006260.csv.gz"
    obs_dir = SMALL / "observations"
    obs_dir.mkdir(parents=True, exist_ok=True)
    out = obs_dir / "ghcnd_NLM00006260_2025-06.csv"
    kept = []
    with gzip.open(src, "rt", encoding="utf-8") as f:
        for row in csv.reader(f):
            if row and row[1].startswith("202506") and row[2] in ("TMAX", "TMIN", "PRCP"):
                kept.append(row)
    with open(out, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["station", "date", "element", "value", "mflag", "qflag", "sflag", "obs_time"])
        w.writerows(kept)
    tmax = [int(r[3]) / 10 for r in kept if r[2] == "TMAX" and not r[5]]
    record(out, bytes=0, sha256="", kind="observations-csv", source="GHCN-Daily NLM00006260 subset",
           sourceUrl=LARGE_SOURCES["NLM00006260.csv.gz"]["url"], retrieved=TODAY,
           redistribution="Public domain (US Government work)",
           attribution=LARGE_SOURCES["NLM00006260.csv.gz"]["attribution"],
           originalMetadata={"units": {"TMAX": "tenths of degC", "TMIN": "tenths of degC", "PRCP": "tenths of mm"},
                             "time_basis": "local observation day"},
           expected={"rows": len(kept), "tmax_max_c": max(tmax) if tmax else None,
                     "tmax_min_c": min(tmax) if tmax else None})


# ---------------------------------------------------------------------------
# Raster fixtures
# ---------------------------------------------------------------------------
S2_SCENES = [
    # Earth Search sentinel-2-c1-l2a items over Firenze (tile 32TPP), cloud cover < 1 %
    ("S2A_T32TPP_20250613T101730_L2A", "2025-06-13"),
    ("S2C_T32TPP_20250919T101514_L2A", "2025-09-19"),
]
S2_BANDS = [("blue", "B02"), ("green", "B03"), ("red", "B04"), ("nir", "B08"), ("scl", "SCL")]


def _stac_item(item_id: str) -> dict:
    url = f"https://earth-search.aws.element84.com/v1/collections/sentinel-2-c1-l2a/items/{item_id}"
    r = requests.get(url, headers=UA, timeout=60)
    r.raise_for_status()
    return r.json()


def build_rasters() -> None:
    out_dir = SMALL / "raster"
    out_dir.mkdir(parents=True, exist_ok=True)
    gdal.SetConfigOption("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR")
    gdal.SetConfigOption("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif,.TIF")
    w, s, e, n = FIRENZE_IMG_BBOX
    for item_id, date in S2_SCENES:
        item = _stac_item(item_id)
        dst = out_dir / f"s2_firenze_{date}.tif"
        vrts = []
        for key, band in S2_BANDS:
            href = item["assets"][key]["href"]
            vrts.append(gdal.Warp("", f"/vsicurl/{href}", format="VRT", outputBounds=(w, s, e, n),
                                  outputBoundsSRS="EPSG:4326", xRes=10, yRes=10, targetAlignedPixels=True,
                                  resampleAlg="near"))
        stack = gdal.BuildVRT("", vrts, separate=True)
        for i, (_key, band) in enumerate(S2_BANDS, start=1):
            stack.GetRasterBand(i).SetDescription(band)
        dst.unlink(missing_ok=True)
        Path(str(dst) + ".aux.xml").unlink(missing_ok=True)
        gdal.Translate(str(dst), stack, format="COG", outputType=gdal.GDT_UInt16,
                       creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=2", "BLOCKSIZE=256", "OVERVIEWS=AUTO"])
        ds = gdal.Open(str(dst))
        arr = ds.ReadAsArray()
        red, nir = arr[2].astype("float64"), arr[3].astype("float64")
        ndvi = (nir - red) / np.where((nir + red) == 0, np.nan, nir + red)
        props = item["properties"]
        record(dst, bytes=0, sha256="", kind="raster-optical-cog", source=f"Earth Search {item_id}",
               sourceUrl=item["links"][0]["href"] if item.get("links") else None, retrieved=TODAY,
               redistribution="Copernicus Sentinel data terms", attribution=COP_S2_ATTR,
               originalMetadata={"datetime": props["datetime"], "eo:cloud_cover": props.get("eo:cloud_cover"),
                                 "proj:code": props.get("proj:code") or props.get("proj:epsg"),
                                 "processing:baseline": props.get("s2:processing_baseline"),
                                 "boa_offset_applied": props.get("earthsearch:boa_offset_applied"),
                                 "bands": [b for _, b in S2_BANDS], "scale": 0.0001, "offset": -0.1},
               expected={"size": [ds.RasterXSize, ds.RasterYSize], "bands": ds.RasterCount,
                         "geotransform": list(ds.GetGeoTransform()),
                         "epsg": int(osr.SpatialReference(ds.GetProjection()).GetAuthorityCode(None)),
                         "pixel_100_100": [int(v) for v in arr[:, 100, 100]],
                         "mean_ndvi_dn": round(float(np.nanmean(ndvi)), 4)})
        ds = None

    # True-colour (TCI) clips over the PMTiles extent: offline twins of the public TCI COGs
    # that the desktop shell proof reads with HTTP ranges when online.
    w, s, e, n = FIRENZE_PMTILES_BBOX
    for item_id, date in S2_SCENES:
        item = _stac_item(item_id)
        href = item["assets"]["visual"]["href"]
        dst = out_dir / f"s2_firenze_{date}_tci.tif"
        dst.unlink(missing_ok=True)
        gdal.Warp(str(dst), f"/vsicurl/{href}", format="COG", outputBounds=(w, s, e, n),
                  outputBoundsSRS="EPSG:4326", targetAlignedPixels=True, xRes=10, yRes=10,
                  creationOptions=["COMPRESS=DEFLATE", "BLOCKSIZE=256", "OVERVIEWS=AUTO"])
        ds = gdal.Open(str(dst))
        record(dst, bytes=0, sha256="", kind="raster-optical-tci-cog", source=f"Earth Search {item_id} visual (TCI)",
               sourceUrl=href, retrieved=TODAY, redistribution="Copernicus Sentinel data terms",
               attribution=COP_S2_ATTR,
               originalMetadata={"datetime": item["properties"]["datetime"], "asset": "visual"},
               expected={"size": [ds.RasterXSize, ds.RasterYSize], "bands": ds.RasterCount,
                         "geotransform": list(ds.GetGeoTransform())})
        ds = None

    # DEM clip (hilly area north of Firenze) from the pinned Copernicus tile
    dem_src = LARGE / "Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"
    dem = out_dir / "dem_firenze_fiesole.tif"
    w, s, e, n = FIRENZE_DEM_BBOX
    dem.unlink(missing_ok=True)
    gdal.Translate(str(dem), str(dem_src), projWin=(w, n, e, s), format="COG",
                   creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=3", "BLOCKSIZE=256"])
    ds = gdal.Open(str(dem))
    a = ds.ReadAsArray()
    record(dem, bytes=0, sha256="", kind="raster-dem", source="Copernicus DEM GLO-30 tile N43 E011 clip",
           sourceUrl=LARGE_SOURCES["Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"]["url"], retrieved=TODAY,
           redistribution=LARGE_SOURCES["Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"]["redistribution"],
           attribution=LARGE_SOURCES["Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"]["attribution"],
           originalMetadata={"vertical_datum": "EGM2008", "units": "metre", "crs": "EPSG:4326"},
           expected={"size": [ds.RasterXSize, ds.RasterYSize], "min_m": round(float(a.min()), 2),
                     "max_m": round(float(a.max()), 2), "geotransform": list(ds.GetGeoTransform())})
    ds = None

    # WorldPop population clip (Delft)
    pop_src = LARGE / "nld_pop_2025_CN_100m_R2025A_v1.tif"
    pop = out_dir / "worldpop_delft_2025.tif"
    w, s, e, n = (4.33, 51.99, 4.39, 52.03)
    pop.unlink(missing_ok=True)
    gdal.Translate(str(pop), str(pop_src), projWin=(w, n, e, s), format="GTiff",
                   creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=3", "TILED=YES"])
    ds = gdal.Open(str(pop))
    b = ds.GetRasterBand(1)
    a = b.ReadAsArray().astype("float64")
    nd = b.GetNoDataValue()
    valid = a[a != nd] if nd is not None else a
    record(pop, bytes=0, sha256="", kind="raster-population", source="WorldPop NLD 2025 constrained clip",
           sourceUrl=LARGE_SOURCES["nld_pop_2025_CN_100m_R2025A_v1.tif"]["url"], retrieved=TODAY,
           redistribution="CC-BY-4.0", attribution=LARGE_SOURCES["nld_pop_2025_CN_100m_R2025A_v1.tif"]["attribution"],
           originalMetadata={"units": "people per cell", "year": 2025, "nodata": nd},
           expected={"size": [ds.RasterXSize, ds.RasterYSize], "sum_people": round(float(valid.sum()), 1),
                     "valid_cells": int(valid.size)})
    ds = None

    build_synthetic_rasters(out_dir)


def build_synthetic_rasters(out_dir: Path) -> None:
    """Analytic DEM and NoData/scale-offset rasters with hand-checkable answers."""
    drv = gdal.GetDriverByName("GTiff")
    srs = osr.SpatialReference()
    srs.ImportFromEPSG(32632)
    # V-shaped valley draining south: a 21x21 AOI of 10 m cells (rows run north -> south)
    # inside a 1-cell ring of real elevations (23x23 grid). Side slopes (10 m per column) are
    # much steeper than the floor gradient (0.1 m per row), so D8 steepest descent is
    # horizontal toward the floor (E or W) and the floor drains S. The ring exists because
    # r.watershed treats region-boundary cells as draining out of the region: analysis
    # regions are buffered and outputs evaluated on the inner AOI (decision 0005).
    n_aoi, ring = 21, 1
    n = n_aoi + 2 * ring
    rr, cc = np.mgrid[0:n, 0:n]
    ci, ri = cc - ring, rr - ring  # AOI coordinates
    z = 100.0 + 10.0 * np.abs(ci - 10) + 0.1 * (n_aoi - 1 - ri)
    path = out_dir / "synthetic_valley_dem.tif"
    path.unlink(missing_ok=True)
    ds = drv.Create(str(path), n, n, 1, gdal.GDT_Float32, options=["COMPRESS=DEFLATE"])
    ds.SetGeoTransform((600000.0 - 10.0 * ring, 10.0, 0.0, 4850210.0 + 10.0 * ring, 0.0, -10.0))
    ds.SetProjection(srs.ExportToWkt())
    ds.GetRasterBand(1).WriteArray(z.astype("float32"))
    ds.GetRasterBand(1).SetNoDataValue(-9999)
    ds = None
    # Oracle on the AOI (hand-checkable). GRASS D8 codes: 1=NE 2=N 3=NW 4=W 5=SW 6=S 7=SE 8=E.
    # AOI columns < 10 flow E (8), columns > 10 flow W (4), the floor (column 10) flows S (6).
    # Accumulation on the floor at AOI row r is 21*(r+1); the AOI outlet (row 20, col 10)
    # collects all 441 AOI cells and the basin delineated there is the whole AOI.
    record(path, bytes=0, sha256="", kind="raster-dem-synthetic", source="Solvor analytic valley DEM",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
           originalMetadata={"formula": "z = 100 + 10*|col-10| + 0.1*(20-row) in AOI coordinates",
                             "cell_size_m": 10, "crs": "EPSG:32632", "grid": "23x23 = 21x21 AOI + 1-cell ring"},
           expected={"aoi_offset_cells": ring, "aoi_size": [n_aoi, n_aoi],
                     "d8_codes": {"west_of_floor": 8, "east_of_floor": 4, "floor": 6},
                     "outlet_cell_row_col": [20, 10], "outlet_xy": [600105.0, 4850005.0],
                     "accumulation_floor_row_r": "21*(r+1)", "accumulation_outlet": n_aoi * n_aoi,
                     "basin_cells_at_outlet": n_aoi * n_aoi, "basin_area_m2": n_aoi * n_aoi * 100.0,
                     "stream_threshold_cells": 30, "stream_x": 600105.0,
                     "stream_length_m_range": [180.0, 210.0],
                     "slope_off_floor_deg": round(math.degrees(math.atan(10 / 10)), 4)})

    # NoData + scale/offset raster
    p2 = out_dir / "nodata_scale_offset.tif"
    p2.unlink(missing_ok=True)
    ds = drv.Create(str(p2), 4, 3, 1, gdal.GDT_Int16)
    ds.SetGeoTransform((4.35, 0.001, 0.0, 52.01, 0.0, -0.001))
    s4326 = osr.SpatialReference()
    s4326.ImportFromEPSG(4326)
    ds.SetProjection(s4326.ExportToWkt())
    band = ds.GetRasterBand(1)
    band.WriteArray(np.array([[0, 100, 200, -32768], [300, -32768, 500, 600], [700, 800, 900, 1000]],
                             dtype="int16"))
    band.SetNoDataValue(-32768)
    band.SetScale(0.01)
    band.SetOffset(-1.0)
    ds = None
    record(p2, bytes=0, sha256="", kind="raster-nodata", source="Solvor-authored",
           redistribution="CC0-1.0 (Solvor-authored)", attribution=CC0_SOLVOR,
           expected={"nodata_cells": 2, "scaled_values_row0": [-1.0, 0.0, 1.0, None], "scale": 0.01,
                     "offset": -1.0})


def build_fonts() -> None:
    out = SMALL / "fonts" / "NotoSans-Regular.ttf"
    fetch("https://github.com/notofonts/notofonts.github.io/raw/main/fonts/NotoSans/hinted/ttf/"
          "NotoSans-Regular.ttf", out)
    record(out, bytes=0, sha256="", kind="font", source="Noto Sans (notofonts)",
           sourceUrl="https://github.com/notofonts/notofonts.github.io", retrieved=TODAY,
           redistribution="OFL-1.1", attribution={"text": "Noto Sans, Copyright The Noto Project Authors",
                                                  "licence": "OFL-1.1"})


# ---------------------------------------------------------------------------

# ---------------------------------------------------------------------------
# Earth-observation fixtures with real quality masks (Phase 4)
# ---------------------------------------------------------------------------
# A partly cloudy Sentinel-2 date over the same Firenze clip: SCL has cloud shadow (3) and
# medium/high-probability cloud (8, 9) over about 9 % of the clip, so cloud masks are tested
# on real data (the June/September scenes are cloud-free there).
S2_CLOUDY = ("S2A_T32TPP_20250822T101635_L2A", "2025-08-22")
# Landsat 9 Collection 2 Level-2 over Firenze from Microsoft Planetary Computer (anonymous SAS
# token). Bands: SR_B4, SR_B5, ST_B10, QA_PIXEL as stored (no scale in the GeoTIFF; the
# Collection 2 scale/offset is in the MTL metadata, recorded below).
LANDSAT_ITEM = "LC09_L2SP_192030_20250913_02_T1"
LANDSAT_BANDS = [("red", "SR_B4"), ("nir08", "SR_B5"), ("lwir11", "ST_B10"), ("qa_pixel", "QA_PIXEL")]
PC_STAC = "https://planetarycomputer.microsoft.com/api/stac/v1"


def build_eo() -> None:
    out_dir = SMALL / "raster"
    out_dir.mkdir(parents=True, exist_ok=True)
    gdal.SetConfigOption("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR")
    gdal.SetConfigOption("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif,.TIF")
    w, s, e, n = FIRENZE_IMG_BBOX
    item_id, date = S2_CLOUDY
    item = _stac_item(item_id)
    dst = out_dir / f"s2_firenze_{date}.tif"
    vrts = [gdal.Warp("", f"/vsicurl/{item['assets'][key]['href']}", format="VRT", outputBounds=(w, s, e, n),
                      outputBoundsSRS="EPSG:4326", xRes=10, yRes=10, targetAlignedPixels=True, resampleAlg="near")
            for key, _ in S2_BANDS]
    stack = gdal.BuildVRT("", vrts, separate=True)
    for i, (_key, band) in enumerate(S2_BANDS, start=1):
        stack.GetRasterBand(i).SetDescription(band)
    dst.unlink(missing_ok=True)
    gdal.Translate(str(dst), stack, format="COG", outputType=gdal.GDT_UInt16,
                   creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=2", "BLOCKSIZE=256", "OVERVIEWS=AUTO"])
    # Scale (0.0001), offset (-0.1) and NoData (0) come from the Earth Search COGs.
    ds = gdal.Open(str(dst))
    scl = ds.GetRasterBand(5).ReadAsArray()
    props = item["properties"]
    record(dst, bytes=0, sha256="", kind="raster-optical-cog", source=f"Earth Search {item_id}",
           sourceUrl=f"https://earth-search.aws.element84.com/v1/collections/sentinel-2-c1-l2a/items/{item_id}",
           retrieved=TODAY, redistribution="Copernicus Sentinel data terms", attribution=COP_S2_ATTR,
           originalMetadata={"datetime": props["datetime"], "eo:cloud_cover": props.get("eo:cloud_cover"),
                             "processing:baseline": props.get("s2:processing_baseline"),
                             "bands": [b for _, b in S2_BANDS], "scale": 0.0001, "offset": -0.1},
           expected={"size": [ds.RasterXSize, ds.RasterYSize], "geotransform": list(ds.GetGeoTransform()),
                     "scl_masked_default": int(np.isin(scl, [0, 1, 3, 8, 9, 10]).sum()),
                     "scl_counts": {str(k): int(v) for k, v in zip(*np.unique(scl, return_counts=True))}})
    ds = None

    # Landsat 9 C2 L2 clip.
    tok = requests.get("https://planetarycomputer.microsoft.com/api/sas/v1/token/landsat-c2-l2", headers=UA, timeout=60).json()["token"]
    r = requests.get(f"{PC_STAC}/collections/landsat-c2-l2/items/{LANDSAT_ITEM}", headers=UA, timeout=60)
    r.raise_for_status()
    item = r.json()
    w, s, e, n = FIRENZE_PMTILES_BBOX
    vrts = [gdal.Warp("", f"/vsicurl/{item['assets'][key]['href']}?{tok}", format="VRT", outputBounds=(w, s, e, n),
                      outputBoundsSRS="EPSG:4326", xRes=30, yRes=30, targetAlignedPixels=True, resampleAlg="near")
            for key, _ in LANDSAT_BANDS]
    stack = gdal.BuildVRT("", vrts, separate=True)
    for i, (_key, band) in enumerate(LANDSAT_BANDS, start=1):
        stack.GetRasterBand(i).SetDescription(band)
    dst = out_dir / f"{LANDSAT_ITEM}_firenze.tif"
    dst.unlink(missing_ok=True)
    gdal.Translate(str(dst), stack, format="COG", outputType=gdal.GDT_UInt16,
                   creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=2", "BLOCKSIZE=256", "OVERVIEWS=AUTO"])
    ds = gdal.Open(str(dst))
    a = ds.ReadAsArray().astype("int64")
    qa = a[3]
    cloudy = ((qa >> 1) & 1) | ((qa >> 2) & 1) | ((qa >> 3) & 1) | ((qa >> 4) & 1)
    st = a[2]
    valid = (st != 0) & (cloudy == 0) & ((qa & 1) == 0)
    k = st[valid] * 0.00341802 + 149.0
    props = item["properties"]
    record(dst, bytes=0, sha256="", kind="raster-thermal-cog", source=f"Microsoft Planetary Computer {LANDSAT_ITEM}",
           sourceUrl=f"{PC_STAC}/collections/landsat-c2-l2/items/{LANDSAT_ITEM}", retrieved=TODAY,
           redistribution="USGS Landsat data are in the public domain",
           attribution={"text": "Landsat 9 Collection 2 Level-2 courtesy of the U.S. Geological Survey", "licence": "public-domain"},
           originalMetadata={"datetime": props["datetime"], "eo:cloud_cover": props.get("eo:cloud_cover"),
                             "platform": props.get("platform"), "bands": [b for _, b in LANDSAT_BANDS],
                             "sr_scale": 0.0000275, "sr_offset": -0.2, "st_scale": 0.00341802, "st_offset": 149.0,
                             "st_unit": "kelvin", "qa_masked_bits": [0, 1, 2, 3, 4]},
           expected={"size": [ds.RasterXSize, ds.RasterYSize], "geotransform": list(ds.GetGeoTransform()),
                     "qa_cloud_pixels": int(cloudy.sum()), "valid_st_pixels": int(valid.sum()),
                     "st_mean_k": round(float(k.mean()), 3) if k.size else None})
    ds = None

STEPS = {"large": build_large, "osm": build_osm, "vectors": build_vectors, "tables": build_tables,
         "rasters": build_rasters, "fonts": build_fonts, "eo": build_eo}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", nargs="*", choices=list(STEPS))
    args = ap.parse_args()
    if META.exists():
        ENTRIES.update({f["path"]: f for f in json.loads(META.read_text())["fixtures"]})
    for name in args.only or list(STEPS):
        print(f"[{name}]", flush=True)
        STEPS[name]()
    # finalize sizes/hashes for small fixtures
    for rel, entry in ENTRIES.items():
        p = ROOT / "fixtures" / rel
        entry["bytes"] = p.stat().st_size
        entry["sha256"] = sha256_file(p)
        entry = {k: v for k, v in entry.items() if v is not None}
        ENTRIES[rel] = entry
    write_json(META, {"schemaVersion": 1, "generatedBy": "pipelines/public-data/build_fixtures.py",
                      "fixtures": [ENTRIES[k] for k in sorted(ENTRIES)]})
    print(f"recorded {len(ENTRIES)} fixtures")


if __name__ == "__main__":
    main()
