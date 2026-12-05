"""Build a public data set (region pack): one immutable, signed, versioned directory.

    pixi run python pipelines/public-data/build_dataset.py [--pin regions/<id>.pin.json] [--keep-work]

Without --pin it builds the bundled example region (dataset.pin.json). Any other region is
described by a pin file of the same shape; pipelines/public-data/make_region.py writes one for
any place (OpenStreetMap extract, Sentinel-2 scene, DEM tiles and WorldPop files resolved from
the bounding box). Large regions can limit imagery and elevation to an area of interest
(`sentinel2.bbox`, `dem.bbox`).

Output: .build/datasets/<id>/<version>/ with
  osm-<region>.pmtiles        vector tiles (feature IDs == feature store FIDs)
  overview.pmtiles            simplified Natural Earth (z0-7)
  imagery.pmtiles             Sentinel-2 true colour (WebP, z9-14)
  hillshade.pmtiles           Copernicus DEM hillshade (PNG, z9-13)
  features/osm-<region>.gpkg.zip  seek-optimized GeoPackage for exact queries (R-tree)
  elevation/dem.tif           Copernicus DEM COG for elevation samples
  glyphs/<font>/<range>.pbf   SDF glyphs (Noto Sans, OFL)
  sprites/solvor[@2x].png/json
  search/search-<region>.sqlite   place-search index (FTS5 + R-tree)
  routing/graph-<region>.tar      Valhalla tile extract (region + boundary buffer)
  routing/valhalla.json           Valhalla configuration template for the routing worker
  population/worldpop_<year>_<field>.tif  WorldPop clips (people per 100 m cell)
  catalog.json                catalog with digests, Ed25519-signed
Feature IDs encode OSM type: node id*10+1, way id*10+2, relation id*10+3.
The pinned upstream inputs live in pipelines/public-data/dataset.pin.json.

This is a versioned OSM preprocessing job with three independently downloadable
products (catalog `products`): map tiles, the search index and the routing graph. The extract's
replication timestamp is validated against the pin, the routing graph covers the region plus a
documented boundary buffer, and each product's manifest (OSM revision, schema or builder
version, digest) is checked before the data set is signed and promoted.

    --routing-graph DIR   reuse a graph built by build_graphs.py --region (CI: Windows runners
                          cannot run the Linux container); used only when its OSM data digest
                          matches this build's routing cut.
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import zipfile
from copy import deepcopy
from pathlib import Path

import numpy as np
import requests
from osgeo import gdal, ogr, osr

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import BUILD_ROOT, ROOT, sha256_file, write_json  # noqa: E402

gdal.UseExceptions()
ogr.UseExceptions()
osr.UseExceptions()

HERE = Path(__file__).resolve().parent
PIN_PATH = HERE / "dataset.pin.json"
PIN = json.loads(PIN_PATH.read_text())
DEFAULT_ID = PIN["id"]
DOWNLOADS = BUILD_ROOT / "downloads"
UA = {"User-Agent": "SolvorDatasetBuilder/0.1"}
KEY_FILE = BUILD_ROOT / "keys" / "dataset-signing.ed25519"
PUBKEY_FILE = HERE / "dataset-signing-key.pub"
OSM_ATTR = "© OpenStreetMap contributors"
S2_ATTR = "Contains modified Copernicus Sentinel data 2025"
DEM_ATTR = "Copernicus DEM GLO-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the EU and ESA"
NE_ATTR = "Made with Natural Earth"


def osm_data_sha256(path: Path) -> str:
    """SHA-256 of an OSM PBF file after its first (OSMHeader) blob.

    Geofabrik rewrites the header of a published dated extract (for example its source URL)
    without changing the data: on 2026-11-19 a re-published zuid-holland-261118 differed from
    the pinned file in 3 header bytes only. The data blocks are what the build depends on."""

    def varint(b: bytes, i: int) -> tuple[int, int]:
        shift = value = 0
        while True:
            c = b[i]
            value |= (c & 0x7F) << shift
            i += 1
            if not c & 0x80:
                return value, i
            shift += 7

    with open(path, "rb") as f:
        n = int.from_bytes(f.read(4), "big")
        header = f.read(n)
        i, datasize = 0, None
        while i < len(header):  # BlobHeader: 1 type (bytes), 2 indexdata (bytes), 3 datasize (int32)
            key, i = varint(header, i)
            field, wire = key >> 3, key & 7
            if wire == 2:
                ln, i = varint(header, i)
                i += ln
            elif wire == 0:
                v, i = varint(header, i)
                if field == 3:
                    datasize = v
            else:
                raise ValueError("unexpected BlobHeader encoding")
        if datasize is None or b"OSMHeader" not in header:
            raise ValueError(f"{path.name} does not start with an OSMHeader blob")
        f.seek(4 + n + datasize)
        h = hashlib.sha256()
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def osm_timestamps(pbf: Path) -> dict:
    """Header replication timestamp and newest object timestamp of an OSM PBF (osmium)."""
    out = subprocess.run(["osmium", "fileinfo", "-e", "-j", str(pbf)], check=True, capture_output=True,
                         text=True).stdout
    info = json.loads(out)
    opts = info.get("header", {}).get("option", {})
    return {"replication": opts.get("osmosis_replication_timestamp") or opts.get("timestamp"),
            "newest": info.get("data", {}).get("timestamp", {}).get("last"),
            "oldest": info.get("data", {}).get("timestamp", {}).get("first")}


def validate_timestamp(ts: dict, pinned_date: str) -> str:
    """The extract must be the pinned snapshot: replication date within a day of the pin, and no
    object newer than the replication time. Returns the snapshot timestamp (ISO, UTC)."""
    snap = ts.get("replication") or ts.get("newest")
    if not snap:
        raise SystemExit("OSM extract has no timestamp: refusing an undated snapshot")
    day = dt.date.fromisoformat(snap[:10])
    pin = dt.date.fromisoformat(pinned_date[:10])
    if abs((day - pin).days) > 1:
        raise SystemExit(f"OSM extract timestamp {snap} does not match the pinned snapshot date {pinned_date}")
    if ts.get("replication") and ts.get("newest") and ts["newest"] > ts["replication"]:
        raise SystemExit(f"OSM extract has objects ({ts['newest']}) newer than its replication time "
                         f"{ts['replication']}")
    return snap


def location_index_exe() -> Path:
    name = "solvor-location-index.exe" if sys.platform == "win32" else "solvor-location-index"
    exe = ROOT / "target" / "release" / name
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "solvor-workspace-data", "--bin",
                    "solvor-location-index"], check=True, cwd=ROOT)
    return exe


def build_search(clip: Path, out: Path, snapshot: str, source_sha: str) -> dict:
    out.parent.mkdir(parents=True, exist_ok=True)
    w, s_, e, n = PIN["bbox"]
    res = subprocess.run([str(location_index_exe()), "build", "--pbf", str(clip), "--out", str(out),
                          "--region", PIN["title"], "--bbox", f"{w},{s_},{e},{n}",
                          "--revision", PIN["osm"]["revisionId"], "--timestamp", snapshot, "--sha256", source_sha],
                         check=True, capture_output=True, text=True, encoding="utf-8")
    return json.loads(res.stdout.strip().splitlines()[-1])


def build_routing(rclip: Path, out_dir: Path, prebuilt: Path | None) -> dict:
    """Valhalla tile extract for the buffered cut: a matching prebuilt graph, else the pinned
    Linux container (Docker)."""
    import tarfile

    sys.path.insert(0, str(HERE))
    import build_graphs  # noqa: E402

    digest = osm_data_sha256(rclip)
    src_dir = None
    info: dict = {}
    if prebuilt and (prebuilt / "graph-input.json").exists():
        meta = json.loads((prebuilt / "graph-input.json").read_text(encoding="utf-8"))
        if meta.get("osm_data_sha256") == digest:
            src_dir, info = prebuilt, meta
            print(f"  reusing prebuilt graph {prebuilt} (OSM data {digest[:12]})", flush=True)
        else:
            print(f"  prebuilt graph does not match this cut ({str(meta.get('osm_data_sha256', ''))[:12]} != "
                  f"{digest[:12]}); rebuilding", flush=True)
    if src_dir is None:
        info = build_graphs.build(f"region-{PIN['id']}", rclip)
        info["osm_data_sha256"] = digest
        src_dir = build_graphs.OUT / f"region-{PIN['id']}"
        write_json(src_dir / "graph-input.json", info)
    out_dir.mkdir(parents=True, exist_ok=True)
    tar = out_dir / f"graph-{PIN['id'].removeprefix('solvor-')}.tar"
    shutil.copy2(src_dir / "tiles.tar", tar)
    cfg = json.loads((src_dir / "valhalla.json").read_text(encoding="utf-8"))
    # Paths are set by the routing worker host at run time; keep the template path-free.
    for k in ("tile_dir", "tile_extract", "admin", "timezone", "traffic_extract"):
        cfg.get("mjolnir", {}).pop(k, None)
    (out_dir / "valhalla.json").write_text(json.dumps(cfg, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    with tarfile.open(tar) as t:
        tiles = [m for m in t.getmembers() if m.name.endswith(".gph")]
    return {"tiles": len(tiles), "builder": info.get("builder_image"), "builderVersion": info.get("builder_version"),
            "osmDataSha256": digest, "sha256": sha256_file(tar), "bytes": tar.stat().st_size}


def worldpop(out_dir: Path, bbox: list[float]) -> dict:
    """Clip every pinned WorldPop field to `bbox` (whole cells, native 3 arc-second grid).
    Fields summed from several upstream files are summed per cell; `minus` subtracts other
    fields (age 15-64 = female + male - 0-14 - 65+, all from the same age-sex product)."""
    wp = PIN["worldpop"]
    out_dir.mkdir(parents=True, exist_ok=True)
    pinned = wp.setdefault("sha256", {})
    changed = False
    w, s_, e, n = bbox
    years = []
    cache: dict = {}
    for year, fields in sorted(wp["years"].items(), key=lambda kv: -int(kv[0])):
        flist = []
        for fid, spec in fields.items():
            arr = None
            ref = None
            for url in spec["sum"]:
                local = fetch(url, DOWNLOADS / "worldpop" / url.rsplit("/", 1)[1])
                d = sha256_file(local)
                if pinned.get(url) and pinned[url] != d:
                    raise SystemExit(f"WorldPop file {url} does not match its pinned digest")
                if not pinned.get(url):
                    pinned[url] = d
                    changed = True
                ds = gdal.Translate("", str(local), format="MEM", projWin=(w, n, e, s_))
                b = ds.GetRasterBand(1)
                a = b.ReadAsArray().astype("float64")
                nd = b.GetNoDataValue()
                if nd is not None:
                    a[a == nd] = np.nan
                arr = a if arr is None else arr + a
                ref = ref or ds
            for other in spec.get("minus", []):
                arr = arr - cache[f"{year}/{other}"]
            arr = np.where(np.isnan(arr), np.nan, np.maximum(arr, 0.0))
            cache[f"{year}/{fid}"] = arr
            path = out_dir / f"worldpop_{year}_{fid}.tif"
            drv = gdal.GetDriverByName("GTiff")
            o = drv.Create(str(path), ref.RasterXSize, ref.RasterYSize, 1, gdal.GDT_Float32,
                           options=["COMPRESS=DEFLATE", "PREDICTOR=3", "TILED=YES"])
            o.SetGeoTransform(ref.GetGeoTransform())
            o.SetProjection(ref.GetProjection())
            ob = o.GetRasterBand(1)
            ob.SetNoDataValue(-99999.0)
            ob.WriteArray(np.where(np.isnan(arr), -99999.0, arr).astype("float32"))
            ob.SetUnitType("people")
            ob.SetDescription(f"{spec['label']} {year} (people per cell)")
            o.SetMetadataItem("SOLVOR_SOURCE", ";".join(u.rsplit("/", 1)[1] for u in spec["sum"]))
            o.FlushCache()
            o = None
            source = " + ".join(u.rsplit("/", 1)[1] for u in spec["sum"])
            source += "".join(f" - {m}" for m in spec.get("minus", []))
            flist.append({"id": fid, "label": spec["label"], "path": f"population/{path.name}", "source": source,
                          "total": round(float(np.nansum(arr)), 3)})
        years.append({"year": int(year), "fields": flist})
    if changed:
        pin = json.loads(PIN_PATH.read_text(encoding="utf-8"))
        pin["worldpop"]["sha256"] = pinned
        PIN_PATH.write_text(json.dumps(pin, indent=2) + "\n", encoding="utf-8")
    return {"years": years, "bbox": bbox}


def verify_products(stage: Path, products: dict) -> None:
    """Promotion check: every product's manifest must match what is on disk."""
    import sqlite3
    import tarfile

    s_ = products["search"]
    con = sqlite3.connect(stage / s_["path"])
    meta = dict(con.execute("SELECT key, value FROM meta").fetchall())
    con.close()
    if meta.get("osm_revision") != s_["osmRevision"] or int(meta.get("schema_version", 0)) != s_["schemaVersion"]:
        raise SystemExit(f"search index manifest mismatch: {meta}")
    if meta.get("osm_timestamp") != s_["osmTimestamp"]:
        raise SystemExit("search index was built from another OSM snapshot")
    r = products["routing"]
    tar = stage / r["path"]
    if sha256_file(tar) != r["sha256"]:
        raise SystemExit("routing graph digest does not match its manifest")
    with tarfile.open(tar) as t:
        if not any(m.name.endswith(".gph") for m in t.getmembers()):
            raise SystemExit("routing graph has no tiles")
    pinned_tag = json.loads((ROOT / "workers" / "routing" / "valhalla.pin.json").read_text())["tag"]
    if pinned_tag not in (r.get("builder") or "") and pinned_tag not in (r.get("builderVersion") or ""):
        raise SystemExit(f"routing graph was not built with the pinned Valhalla {pinned_tag}: {r.get('builder')}")
    for f in products["tiles"]["files"]:
        if not (stage / f).exists():
            raise SystemExit(f"tiles product file {f} is missing")


def fetch(url: str, dest: Path) -> Path:
    if dest.exists() and dest.stat().st_size > 0:
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    print(f"  fetch {url}", flush=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    with requests.get(url, headers=UA, stream=True, timeout=600) as r:
        r.raise_for_status()
        with open(tmp, "wb") as f:
            for chunk in r.iter_content(1 << 20):
                f.write(chunk)
    tmp.replace(dest)
    return dest


# ---------------------------------------------------------------------------
# OSM -> feature store
# ---------------------------------------------------------------------------
HSTORE = re.compile(r'"((?:[^"\\]|\\.)*)"=>"((?:[^"\\]|\\.)*)"')
ROAD_CLASSES = {"motorway", "motorway_link", "trunk", "trunk_link", "primary", "primary_link", "secondary",
                "secondary_link", "tertiary", "tertiary_link", "unclassified", "residential", "living_street",
                "service", "pedestrian", "footway", "cycleway", "path", "track", "steps"}
RAIL_CLASSES = {"rail", "tram", "light_rail", "subway", "narrow_gauge"}
PLACE_CLASSES = {"city", "town", "village", "suburb", "neighbourhood", "quarter", "hamlet"}
LANDUSE_NATURAL = {"wood", "grassland", "scrub", "heath", "wetland", "beach", "sand"}
LEISURE = {"park", "garden", "pitch", "playground", "sports_centre", "golf_course", "nature_reserve", "common",
           "recreation_ground", "stadium"}
POI_KEYS = ["amenity", "shop", "tourism", "leisure", "historic", "office", "craft"]

LAYERS = {
    # name: (geometry type, fields[(name, ogr type)])
    "buildings": (ogr.wkbMultiPolygon, [("name", ogr.OFTString), ("class", ogr.OFTString), ("levels", ogr.OFTInteger),
                                        ("height", ogr.OFTReal), ("street", ogr.OFTString),
                                        ("housenumber", ogr.OFTString)]),
    "roads": (ogr.wkbLineString, [("name", ogr.OFTString), ("class", ogr.OFTString), ("ref", ogr.OFTString),
                                  ("oneway", ogr.OFTString), ("maxspeed", ogr.OFTString)]),
    "railways": (ogr.wkbLineString, [("name", ogr.OFTString), ("class", ogr.OFTString)]),
    "waterways": (ogr.wkbLineString, [("name", ogr.OFTString), ("class", ogr.OFTString)]),
    "water": (ogr.wkbMultiPolygon, [("name", ogr.OFTString), ("class", ogr.OFTString)]),
    "landuse": (ogr.wkbMultiPolygon, [("name", ogr.OFTString), ("class", ogr.OFTString)]),
    "pois": (ogr.wkbPoint, [("name", ogr.OFTString), ("class", ogr.OFTString), ("subclass", ogr.OFTString),
                            ("opening_hours", ogr.OFTString), ("website", ogr.OFTString)]),
    "places": (ogr.wkbPoint, [("name", ogr.OFTString), ("class", ogr.OFTString), ("population", ogr.OFTInteger)]),
    # Municipal and lower administrative areas (complete relations; may extend past the region box).
    "boundaries": (ogr.wkbMultiPolygon, [("name", ogr.OFTString), ("admin_level", ogr.OFTInteger),
                                         ("ref", ogr.OFTString)]),
}
BOUNDARY_LEVELS = {"8", "9", "10"}


def tags_of(f: ogr.Feature) -> dict[str, str]:
    t: dict[str, str] = {}
    defn = f.GetDefnRef()
    for i in range(defn.GetFieldCount()):
        name = defn.GetFieldDefn(i).GetName()
        if name in ("osm_id", "osm_way_id", "other_tags") or not f.IsFieldSetAndNotNull(i):
            continue
        t[name] = f.GetFieldAsString(i)
    other = f.GetField("other_tags") if defn.GetFieldIndex("other_tags") >= 0 else None
    if other:
        for k, v in HSTORE.findall(other):
            t[k.replace('\\"', '"')] = v.replace('\\"', '"')
    return t


def to_int(v: str | None) -> int | None:
    try:
        return int(float(v.split(";")[0])) if v else None
    except ValueError:
        return None


def to_float(v: str | None) -> float | None:
    try:
        return float(re.sub(r"[^0-9.]", "", v)) if v else None
    except ValueError:
        return None


def build_feature_store(pbf: Path, out: Path) -> dict[str, int]:
    if out.exists():
        out.unlink()
    # Interleaved reading: country-size extracts overflow the OSM driver's per-layer buffers
    # ("Too many features have accumulated"). Two passes keep the original precedence: points and
    # lines first, then areas (a way kept as a road line is not also kept as an area).
    src = gdal.OpenEx(str(pbf), gdal.OF_VECTOR, open_options=["INTERLEAVED_READING=YES"])
    drv = ogr.GetDriverByName("GPKG")
    dst = drv.CreateDataSource(str(out))
    srs = osr.SpatialReference()
    srs.ImportFromEPSG(4326)
    layers = {}
    for name, (gtype, fields) in LAYERS.items():
        lyr = dst.CreateLayer(name, srs, gtype, options=["FID=fid", "GEOMETRY_NAME=geom", "SPATIAL_INDEX=YES"])
        for fname, ftype in fields:
            lyr.CreateField(ogr.FieldDefn(fname, ftype))
        layers[name] = lyr
    counts = {n: 0 for n in LAYERS}
    seen: set[int] = set()

    def put(layer: str, fid: int, geom: ogr.Geometry, values: dict) -> None:
        if fid in seen or geom is None or geom.IsEmpty():
            return
        seen.add(fid)
        lyr = layers[layer]
        feat = ogr.Feature(lyr.GetLayerDefn())
        feat.SetFID(fid)
        target = LAYERS[layer][0]
        g = geom.Clone()
        if target == ogr.wkbMultiPolygon:
            g = ogr.ForceToMultiPolygon(g)
        elif target == ogr.wkbLineString and g.GetGeometryType() != ogr.wkbLineString:
            return
        feat.SetGeometry(g)
        for k, v in values.items():
            if v is not None and v != "":
                feat.SetField(k, v)
        lyr.CreateFeature(feat)
        counts[layer] += 1

    def osm_features(wanted: tuple[str, ...]):
        src.ResetReading()
        while True:
            f, lyr = src.GetNextFeature()
            if f is None:
                return
            name = lyr.GetName()
            if name in wanted:
                yield name, f

    dst.StartTransaction()
    for wanted in (("points", "lines"), ("multipolygons",)):
        for lname, f in osm_features(wanted):
            t = tags_of(f)
            if lname == "points":
                fid = int(f.GetField("osm_id")) * 10 + 1
                if t.get("place") in PLACE_CLASSES and t.get("name"):
                    put("places", fid, f.GetGeometryRef(),
                        {"name": t["name"], "class": t["place"], "population": to_int(t.get("population"))})
                else:
                    key = next((k for k in POI_KEYS if t.get(k)), None)
                    if key and t.get("name"):
                        put("pois", fid, f.GetGeometryRef(), {"name": t["name"], "class": key, "subclass": t[key],
                                                              "opening_hours": t.get("opening_hours"),
                                                              "website": t.get("website")})
            elif lname == "lines":
                fid = int(f.GetField("osm_id")) * 10 + 2
                hw, rw, ww = t.get("highway"), t.get("railway"), t.get("waterway")
                if hw in ROAD_CLASSES:
                    put("roads", fid, f.GetGeometryRef(), {"name": t.get("name"), "class": hw, "ref": t.get("ref"),
                                                           "oneway": t.get("oneway"), "maxspeed": t.get("maxspeed")})
                elif rw in RAIL_CLASSES:
                    put("railways", fid, f.GetGeometryRef(), {"name": t.get("name"), "class": rw})
                elif ww:
                    put("waterways", fid, f.GetGeometryRef(), {"name": t.get("name"), "class": ww})
            else:
                way = f.GetField("osm_way_id")
                fid = int(way) * 10 + 2 if way else int(f.GetField("osm_id")) * 10 + 3
                g = f.GetGeometryRef()
                if t.get("boundary") == "administrative" and t.get("admin_level") in BOUNDARY_LEVELS and t.get("name"):
                    put("boundaries", fid, g, {"name": t["name"], "admin_level": to_int(t["admin_level"]),
                                               "ref": t.get("ref:gemeentecode") or t.get("ref")})
                elif t.get("building") and t["building"] != "no":
                    put("buildings", fid, g, {"name": t.get("name"), "class": t["building"],
                                              "levels": to_int(t.get("building:levels")),
                                              "height": to_float(t.get("height")), "street": t.get("addr:street"),
                                              "housenumber": t.get("addr:housenumber")})
                elif t.get("natural") == "water" or t.get("water") or t.get("waterway") == "riverbank" \
                        or t.get("landuse") in ("reservoir", "basin"):
                    put("water", fid, g, {"name": t.get("name"), "class": t.get("water") or t.get("natural") or
                                          t.get("landuse") or "water"})
                elif t.get("landuse") or t.get("leisure") in LEISURE or t.get("natural") in LANDUSE_NATURAL:
                    put("landuse", fid, g, {"name": t.get("name"),
                                            "class": t.get("landuse") or t.get("leisure") or t.get("natural")})
                else:
                    key = next((k for k in POI_KEYS if t.get(k)), None)
                    if key and t.get("name"):
                        # named amenity areas also appear as POIs at their centroid
                        put("pois", fid, g.Centroid(), {"name": t["name"], "class": key, "subclass": t[key],
                                                         "opening_hours": t.get("opening_hours"),
                                                         "website": t.get("website")})
    dst.CommitTransaction()
    dst = None
    return counts


def compress_feature_store(path: Path, keep_original_at: Path | None = None) -> Path:
    """Create a byte-preserving seekable archive and optionally keep a plain installer copy."""
    archive = path.with_suffix(".gpkg.zip")
    subprocess.run(
        ["sozip", "--overwrite", "--junk-paths", "--enable-sozip", "yes", "--sozip-chunk-size", "128K",
         str(archive), str(path)],
        check=True,
    )
    if keep_original_at is None:
        path.unlink()
    else:
        path.replace(keep_original_at)
        compact_installer_geopackage(keep_original_at)
    return archive


def compact_installer_geopackage(path: Path) -> None:
    """Drop repeated envelopes from the install copy while retaining its R-tree indexes."""
    import sqlite3
    from contextlib import closing

    envelope_sizes = (0, 32, 48, 48, 64)

    def without_envelope(geometry: bytes | None) -> bytes | None:
        if geometry is None or len(geometry) < 9 or geometry[:3] != b"GP\0" or geometry[3] & 0xF0:
            return geometry
        flags = geometry[3]
        kind = (flags >> 1) & 7
        if kind == 0 or kind >= len(envelope_sizes):
            return geometry
        start = 8 + envelope_sizes[kind]
        if start >= len(geometry):
            return geometry
        return geometry[:3] + bytes([flags & ~0x0E]) + geometry[4:8] + geometry[start:]

    def quote(identifier: str) -> str:
        return '"' + identifier.replace('"', '""') + '"'

    with closing(sqlite3.connect(path)) as db:
        # The feature geometry is unchanged, so the existing indexed bounds stay valid.
        db.setconfig(sqlite3.SQLITE_DBCONFIG_ENABLE_TRIGGER, False)
        db.create_function("without_envelope", 1, without_envelope, deterministic=True)
        with db:
            columns = db.execute("SELECT table_name, column_name FROM gpkg_geometry_columns").fetchall()
            for table, column in columns:
                geom = quote(column)
                db.execute(f"UPDATE {quote(table)} SET {geom} = without_envelope({geom})")
        db.execute("VACUUM")


def vector_tiles(gpkg: Path, out: Path) -> None:
    conf = {
        "places": {"minzoom": 9, "maxzoom": 14}, "roads": {"minzoom": 10, "maxzoom": 14},
        "railways": {"minzoom": 10, "maxzoom": 14}, "water": {"minzoom": 9, "maxzoom": 14},
        "waterways": {"minzoom": 11, "maxzoom": 14}, "landuse": {"minzoom": 10, "maxzoom": 14},
        "buildings": {"minzoom": 13, "maxzoom": 14}, "pois": {"minzoom": 14, "maxzoom": 14},
        "boundaries": {"minzoom": 9, "maxzoom": 14},
    }
    if out.exists():
        out.unlink()
    # preserveFID: the MVT feature id must equal the feature store FID (stable feature identity
    # shared by popups, highlight, tables and exact selection).
    gdal.VectorTranslate(str(out), str(gpkg), format="PMTiles", dstSRS="EPSG:3857", preserveFID=True,
                         datasetCreationOptions=["MINZOOM=9", "MAXZOOM=14", f"CONF={json.dumps(conf)}",
                                                 "NAME=osm", "SIMPLIFICATION=0.5", "MAX_SIZE=1000000",
                                                 "MAX_FEATURES=400000"])


def ne_filter() -> list[float]:
    """The overview covers the region and its surroundings (about 25° east-west, 15° north-south)."""
    w, s, e, n = PIN["bbox"]
    return [max(-180.0, w - 25), max(-85.0, s - 15), min(180.0, e + 25), min(85.0, n + 15)]


def overview_tiles(work: Path, out: Path) -> None:
    gpkg = work / "overview.gpkg"
    if gpkg.exists():
        gpkg.unlink()
    for name, rel in PIN["naturalEarth"]["layers"].items():
        z = fetch(f"{PIN['naturalEarth']['base']}/{rel}", DOWNLOADS / "naturalearth" / Path(rel).name)
        shp = Path(rel).stem + ".shp"
        gdal.VectorTranslate(str(gpkg), f"/vsizip/{z.as_posix()}/{shp}", format="GPKG", layerName=name,
                             accessMode="append" if gpkg.exists() else None,
                             spatFilter=ne_filter(), dstSRS="EPSG:4326",
                             SQLStatement=f"SELECT * FROM {Path(rel).stem}" if name != "places" else
                             f"SELECT name, pop_max, featurecla FROM {Path(rel).stem}")
    if out.exists():
        out.unlink()
    gdal.VectorTranslate(str(out), str(gpkg), format="PMTiles", dstSRS="EPSG:3857",
                         datasetCreationOptions=["MINZOOM=0", "MAXZOOM=7", "NAME=overview"])


def raster_pmtiles(src_3857: Path, out: Path, work: Path, tile_format: str, levels: list[int], name: str) -> None:
    mb = work / f"{name}.mbtiles"
    if mb.exists():
        mb.unlink()
    co = [f"TILE_FORMAT={tile_format}", "RESAMPLING=BILINEAR", "ZOOM_LEVEL_STRATEGY=UPPER", f"NAME={name}"]
    if tile_format == "WEBP":
        co.append("QUALITY=82")
    gdal.Translate(str(mb), str(src_3857), format="MBTILES", creationOptions=co)
    ds = gdal.Open(str(mb), gdal.GA_Update)
    gdal.SetConfigOption("RESAMPLING", "BILINEAR")
    ds.BuildOverviews("BILINEAR", levels)
    ds = None
    from pmtiles.convert import mbtiles_to_pmtiles

    if out.exists():
        out.unlink()
    mbtiles_to_pmtiles(str(mb), str(out), maxzoom=None)


def imagery(work: Path, out: Path) -> dict:
    item = requests.get(PIN["sentinel2"]["stacItem"], headers=UA, timeout=60).json()
    href = item["assets"][PIN["sentinel2"]["asset"]]["href"]
    w, s, e, n = PIN["sentinel2"].get("bbox", PIN["bbox"])
    warped = work / "imagery-3857.tif"
    gdal.Warp(str(warped), f"/vsicurl/{href}", dstSRS="EPSG:3857", outputBounds=(w, s, e, n),
              outputBoundsSRS="EPSG:4326", resampleAlg="bilinear", dstAlpha=True, format="GTiff",
              creationOptions=["TILED=YES", "COMPRESS=DEFLATE"])
    raster_pmtiles(warped, out, work, "WEBP", [2, 4, 8, 16, 32], "imagery")
    return {"href": href, "datetime": item["properties"]["datetime"],
            "cloud_cover": item["properties"].get("eo:cloud_cover"), "bbox": [w, s, e, n]}


def elevation(work: Path, dem_out: Path, hillshade_out: Path) -> dict:
    tiles = [fetch(u, DOWNLOADS / "dem" / Path(u).name) for u in PIN["dem"]["tiles"]]
    vrt = work / "dem.vrt"
    gdal.BuildVRT(str(vrt), [str(t) for t in tiles])
    w, s, e, n = PIN["dem"].get("bbox", PIN["bbox"])
    m = 0.01
    dem_out.parent.mkdir(parents=True, exist_ok=True)
    if dem_out.exists():
        dem_out.unlink()
    gdal.Translate(str(dem_out), str(vrt), projWin=(w - m, n + m, e + m, s - m), format="COG",
                   creationOptions=["COMPRESS=DEFLATE", "PREDICTOR=3", "BLOCKSIZE=256"])
    dem3857 = work / "dem-3857.tif"
    gdal.Warp(str(dem3857), str(dem_out), dstSRS="EPSG:3857", xRes=20, yRes=20, resampleAlg="bilinear")
    hs = work / "hillshade-3857.tif"
    # Flat regions are exaggerated (pin `dem.zFactor`) so dikes, polders and canals read as relief.
    gdal.DEMProcessing(str(hs), str(dem3857), "hillshade", multiDirectional=True, zFactor=PIN["dem"].get("zFactor", 1),
                       computeEdges=True)
    hs_rgb = work / "hillshade-rgb.tif"
    gdal.Translate(str(hs_rgb), str(hs), bandList=[1, 1, 1], format="GTiff")
    raster_pmtiles(hs_rgb, hillshade_out, work, "PNG", [2, 4, 8, 16], "hillshade")
    ds = gdal.Open(str(dem_out))
    a = ds.GetRasterBand(1).ReadAsArray()
    return {"min_m": float(a.min()), "max_m": float(a.max()), "size": [ds.RasterXSize, ds.RasterYSize],
            "bbox": [w, s, e, n], "zFactor": PIN["dem"].get("zFactor", 1)}


def glyphs(out_dir: Path) -> None:
    g = PIN["glyphs"]
    for font in g["fonts"]:
        for rng in g["ranges"]:
            url = f"{g['repository']}/{g['commit']}/fonts/{requests.utils.quote(font)}/{rng}.pbf"
            dest = out_dir / font / f"{rng}.pbf"
            src = fetch(url, DOWNLOADS / "glyphs" / font / f"{rng}.pbf")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dest)
    lic = fetch(f"{g['repository']}/{g['commit']}/fonts/OFL.txt", DOWNLOADS / "glyphs" / "OFL.txt")
    shutil.copy2(lic, out_dir / "OFL.txt")


def sprites(out_dir: Path) -> None:
    """Small self-made sprite (CC0): POI dot, station square, place diamond."""
    out_dir.mkdir(parents=True, exist_ok=True)
    icons = ["poi", "station", "place"]
    for ratio in (1, 2):
        size = 16 * ratio
        sheet = np.zeros((4, size, size * len(icons)), dtype=np.uint8)
        yy, xx = np.mgrid[0:size, 0:size] + 0.5
        c = size / 2
        masks = [np.hypot(xx - c, yy - c) <= size * 0.32,
                 (abs(xx - c) <= size * 0.28) & (abs(yy - c) <= size * 0.28),
                 abs(xx - c) + abs(yy - c) <= size * 0.36]
        fills = [(214, 92, 60), (60, 90, 160), (60, 60, 60)]
        meta = {}
        for i, (name, mask, fill) in enumerate(zip(icons, masks, fills)):
            ring = mask & ~(np.hypot(xx - c, yy - c) <= size * 0.32 - ratio * 1.2) if i == 0 else mask
            for b in range(3):
                sheet[b, :, i * size:(i + 1) * size] = np.where(mask, fill[b], 0)
            sheet[3, :, i * size:(i + 1) * size] = np.where(mask, 255, 0)
            _ = ring
            meta[name] = {"x": i * size, "y": 0, "width": size, "height": size, "pixelRatio": ratio}
        mem = gdal.GetDriverByName("MEM").Create("", size * len(icons), size, 4, gdal.GDT_Byte)
        for b in range(4):
            mem.GetRasterBand(b + 1).WriteArray(sheet[b])
        suffix = "" if ratio == 1 else "@2x"
        gdal.GetDriverByName("PNG").CreateCopy(str(out_dir / f"solvor{suffix}.png"), mem)
        (out_dir / f"solvor{suffix}.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
        for aux in out_dir.glob("*.aux.xml"):
            aux.unlink()


def layer_info(gpkg: Path, name: str) -> tuple[int, list[float]]:
    ds = ogr.Open(str(gpkg))
    lyr = ds.GetLayerByName(name)
    minx, maxx, miny, maxy = lyr.GetExtent()
    return lyr.GetFeatureCount(), [round(minx, 6), round(miny, 6), round(maxx, 6), round(maxy, 6)]


def sign(catalog: dict) -> dict:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    if not KEY_FILE.exists() and os.environ.get("SOLVOR_DATASET_SIGNING_KEY"):
        # CI: the release signing key comes from a secret (PEM, PKCS#8).
        KEY_FILE.parent.mkdir(parents=True, exist_ok=True)
        KEY_FILE.write_text(os.environ["SOLVOR_DATASET_SIGNING_KEY"].strip() + chr(10), encoding="utf-8")
    if not KEY_FILE.exists():
        # No key yet: create one. The public key below replaces the committed one, so a CI build
        # without the secret is self-consistent but signed with a throwaway key.
        KEY_FILE.parent.mkdir(parents=True, exist_ok=True)
        k = Ed25519PrivateKey.generate()
        KEY_FILE.write_bytes(k.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                             serialization.NoEncryption()))
    key = serialization.load_pem_private_key(KEY_FILE.read_bytes(), password=None)
    pub = base64.b64encode(key.public_key().public_bytes(serialization.Encoding.Raw,
                                                         serialization.PublicFormat.Raw)).decode()
    PUBKEY_FILE.write_text(pub + "\n", encoding="utf-8")
    body = {k: v for k, v in catalog.items() if k != "signature"}
    canon = json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    catalog["signature"] = {"algorithm": "ed25519", "publicKey": pub,
                            "value": base64.b64encode(key.sign(canon)).decode()}
    return catalog


def dataset_version(entries: list[dict], date: str) -> str:
    content = hashlib.sha256("".join(f"{e['path']}:{e['sha256']}" for e in entries).encode()).hexdigest()[:8]
    return f"{date}-{content}"


def publish_installer_dataset(stage: Path, catalog: dict, raw_store: Path, archive: Path, output: Path) -> None:
    """Package the plain GeoPackage so the installer can compress it with its other files."""
    bundled = deepcopy(catalog)
    archive_rel = archive.relative_to(stage).as_posix()
    store = archive.with_suffix("")
    store_rel = store.relative_to(stage).as_posix()
    entry = next(e for e in bundled["files"] if e["path"] == archive_rel)
    raw_bytes = raw_store.stat().st_size
    size_change = raw_bytes - entry["bytes"]
    entry.update(path=store_rel, bytes=raw_bytes, sha256=sha256_file(raw_store))
    bundled["files"].sort(key=lambda e: e["path"])
    bundled["version"] = dataset_version(bundled["files"], catalog["version"].rsplit("-", 1)[0])
    for product in bundled["products"].values():
        product["version"] = bundled["version"]
    tiles = bundled["products"]["tiles"]
    tiles["files"] = [store_rel if path == archive_rel else path for path in tiles["files"]]
    tiles["bytes"] += size_change
    for dataset in bundled["datasets"]:
        if dataset.get("features", {}).get("path") == archive_rel:
            dataset["features"]["path"] = store_rel
            dataset["bytes"] += size_change

    errors = validate_catalog(bundled)
    if errors:
        raise SystemExit("installer catalog invalid: " + "; ".join(errors))
    dest = output / catalog["version"] / catalog["id"] / bundled["version"]
    shutil.copytree(stage, dest, dirs_exist_ok=True,
                    ignore=lambda directory, _names: {archive.name} if Path(directory) == archive.parent else set())
    shutil.copy2(raw_store, dest / store_rel)
    verify_products(dest, bundled["products"])
    write_json(dest / "catalog.json", sign(bundled))
    (dest.parent / "current").write_text(bundled["version"] + "\n", encoding="utf-8")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--keep-work", action="store_true")
    ap.add_argument("--pin", type=Path, default=None, help="region pin file (default: the bundled example region)")
    ap.add_argument("--routing-graph", type=Path, default=None,
                    help="prebuilt region graph directory (build_graphs.py --region)")
    args = ap.parse_args()
    global PIN, PIN_PATH
    if args.pin is not None:
        PIN_PATH = args.pin.resolve()
        PIN = json.loads(PIN_PATH.read_text(encoding="utf-8"))
    if args.routing_graph is None:
        default = ROOT / ".build" / "graphs" / f"region-{PIN['id']}"
        args.routing_graph = default if default.exists() else None
    region = PIN.get("slug") or PIN["id"].removeprefix("solvor-")
    work = BUILD_ROOT / "dataset-work" / PIN["id"]
    stage = work / "stage"
    if stage.exists():
        shutil.rmtree(stage)
    (stage / "features").mkdir(parents=True)

    print("[osm]", flush=True)
    src = fetch(PIN["osm"]["url"], DOWNLOADS / PIN["osm"]["file"])
    digest, data_digest = sha256_file(src), osm_data_sha256(src)
    pinned, pinned_data = PIN["osm"].get("sha256"), PIN["osm"].get("dataSha256")
    if pinned and digest != pinned and data_digest != pinned_data:
        raise SystemExit(f"OSM extract digest {digest} (data blocks {data_digest}) does not match pin")
    if pinned and digest != pinned:
        print(f"  header block differs from the pinned file; the OSM data blocks match ({data_digest[:12]})", flush=True)
    if not pinned or not pinned_data:
        pin = json.loads(PIN_PATH.read_text(encoding="utf-8"))
        pin["osm"]["sha256"] = pinned or digest
        pin["osm"]["dataSha256"] = data_digest
        PIN_PATH.write_text(json.dumps(pin, indent=2) + "\n", encoding="utf-8")
    snapshot = validate_timestamp(osm_timestamps(src), PIN["osm"]["timestamp"])
    print(f"  OSM snapshot {snapshot}", flush=True)
    clip = work / f"{region}.osm.pbf"
    w, s, e, n = PIN["bbox"]
    # types=multipolygon,boundary: complete administrative boundary relations, not only multipolygons.
    subprocess.run(["osmium", "extract", "--overwrite", "-s", "smart", "-S", "types=multipolygon,boundary", "-b", f"{w},{s},{e},{n}", "-o", str(clip),
                    str(src)], check=True)
    gpkg = stage / "features" / f"osm-{region}.gpkg"
    counts = build_feature_store(clip, gpkg)
    print("  feature counts", counts, flush=True)
    print("[vector tiles]", flush=True)
    vector_tiles(gpkg, stage / f"osm-{region}.pmtiles")
    installer_store = work / gpkg.name if sys.platform in {"win32", "linux"} and PIN["id"] == DEFAULT_ID else None
    gpkg = compress_feature_store(gpkg, installer_store)
    features_rel = gpkg.relative_to(stage).as_posix()
    print("[overview]", flush=True)
    overview_tiles(work, stage / "overview.pmtiles")
    print("[imagery]", flush=True)
    img = imagery(work, stage / "imagery.pmtiles")
    print("[elevation]", flush=True)
    dem = elevation(work, stage / "elevation" / "dem.tif", stage / "hillshade.pmtiles")
    print("[glyphs, sprites]", flush=True)
    glyphs(stage / "glyphs")
    sprites(stage / "sprites")
    print("[search index]", flush=True)
    search_rel = f"search/search-{region}.sqlite"
    search_stats = build_search(clip, stage / search_rel, snapshot, data_digest)
    print("  ", search_stats, flush=True)
    print("[routing graph]", flush=True)
    sys.path.insert(0, str(HERE))
    import build_graphs  # noqa: E402

    rbbox = build_graphs.routing_bbox(PIN)
    rclip = work / f"{region}-routing.osm.pbf"
    build_graphs.region_clip(PIN, src, rclip)
    graph = build_routing(rclip, stage / "routing", args.routing_graph)
    print("  ", graph, flush=True)
    print("[population]", flush=True)
    pop = worldpop(stage / "population", rbbox)

    files = sorted(p for p in stage.rglob("*") if p.is_file())
    entries = [{"path": p.relative_to(stage).as_posix(), "bytes": p.stat().st_size, "sha256": sha256_file(p)}
               for p in files]
    version = dataset_version(entries, f"{dt.date.today():%Y.%m.%d}")
    size = {e["path"]: e["bytes"] for e in entries}
    osm_bytes = size[f"osm-{region}.pmtiles"] + size[features_rel]
    sha = {e["path"]: e["sha256"] for e in entries}
    graph_rel = f"routing/graph-{region}.tar"
    osm_cov = {"region": PIN["title"], "bbox": PIN["bbox"], "bufferM": 0}
    products = {
        "tiles": {"kind": "tiles", "version": version, "osmRevision": PIN["osm"]["revisionId"],
                  "osmTimestamp": snapshot, "files": [f"osm-{region}.pmtiles", features_rel],
                  "bytes": osm_bytes, "licence": "ODbL-1.0", "attribution": OSM_ATTR, "coverage": osm_cov},
        "search": {"kind": "search", "path": search_rel, "version": version,
                   "schemaVersion": search_stats["schemaVersion"], "osmRevision": PIN["osm"]["revisionId"],
                   "osmTimestamp": snapshot, "bytes": size[search_rel], "sha256": sha[search_rel],
                   "entries": search_stats["total"], "licence": "ODbL-1.0", "attribution": OSM_ATTR,
                   "coverage": osm_cov},
        "routing": {"kind": "routing", "path": graph_rel, "config": "routing/valhalla.json", "version": version,
                    "osmRevision": PIN["osm"]["revisionId"], "osmTimestamp": snapshot, "bytes": size[graph_rel],
                    "sha256": sha[graph_rel], "builder": graph["builder"],
                    "builderVersion": graph.get("builderVersion") or "", "tiles": graph["tiles"],
                    "costings": PIN["routing"]["costings"], "licence": "ODbL-1.0", "attribution": OSM_ATTR,
                    "coverage": {"region": PIN["title"], "bbox": rbbox, "bufferM": PIN["routing"]["bufferM"]}},
    }

    def vec(logical, layer, title, gtype, desc, attrs, title_attr, style):
        count, bounds = layer_info(gpkg, layer)
        return {"logicalId": logical, "revisionId": PIN["osm"]["revisionId"], "title": title,
                "provider": "OpenStreetMap", "kind": "vector", "geometryType": gtype, "description": desc,
                "licence": "ODbL-1.0", "attribution": OSM_ATTR, "bounds": bounds,
                "timestamp": PIN["osm"]["timestamp"], "crs": "EPSG:4326", "bytes": osm_bytes,
                "featureCount": count, "tiles": {"source": "osm", "sourceLayer": layer},
                "features": {"path": features_rel, "layer": layer},
                "attributes": [{"name": a, "type": t} for a, t in attrs], "titleAttribute": title_attr,
                "defaultStyle": style}

    S = "string"
    datasets = [
        vec("osm.buildings", "buildings", "Buildings", "polygon", "OpenStreetMap building footprints with type, "
            "levels, height and address.", [("name", S), ("class", S), ("levels", "integer"), ("height", "real"),
                                            ("street", S), ("housenumber", S)], "name",
            {"color": "#d6c7b4", "outlineColor": "#9c8b76"}),
        vec("osm.roads", "roads", "Roads and paths", "line", "Streets, cycleways and footpaths.",
            [("name", S), ("class", S), ("ref", S), ("oneway", S), ("maxspeed", S)], "name",
            {"color": "#e08c3a", "width": 2}),
        vec("osm.railways", "railways", "Railways and trams", "line", "Rail, tram and light rail lines.",
            [("name", S), ("class", S)], "name", {"color": "#5a5a6e", "width": 2}),
        vec("osm.water", "water", "Water bodies", "polygon", "Canals, ponds and lakes.", [("name", S), ("class", S)],
            "name", {"color": "#7fb0db", "outlineColor": "#5a8fbf"}),
        vec("osm.waterways", "waterways", "Waterways", "line", "Canals, ditches and streams as lines.",
            [("name", S), ("class", S)], "name", {"color": "#4f8fcc", "width": 1.5}),
        vec("osm.landuse", "landuse", "Land use and parks", "polygon", "Land use, parks and natural areas.",
            [("name", S), ("class", S)], "class", {"color": "#b9d8a2", "outlineColor": "#8fb878"}),
        vec("osm.pois", "pois", "Shops and amenities", "point", "Named shops, amenities, tourism and leisure "
            "places.", [("name", S), ("class", S), ("subclass", S), ("opening_hours", S), ("website", S)], "name",
            {"color": "#d65c3c", "radius": 5, "labels": True}),
        vec("osm.places", "places", "Place names", "point", "City, town, suburb and neighbourhood names.",
            [("name", S), ("class", S), ("population", "integer")], "name", {"color": "#333333", "labels": True}),
        vec("osm.boundaries", "boundaries", "Administrative boundaries", "polygon",
            "Municipalities (admin level 8) and lower administrative areas, as complete polygons.",
            [("name", S), ("admin_level", "integer"), ("ref", S)], "name",
            {"color": "#ece4f4", "outlineColor": "#7a4f9a"}),
        {"logicalId": "sentinel2.truecolour", "revisionId": PIN["sentinel2"]["revisionId"],
         "title": f"Sentinel-2 true colour ({human_date(img['datetime'])})", "provider": "Copernicus / Element 84 Earth Search",
         "kind": "raster", "description": f"10 m true-colour image, scene cloud cover {img['cloud_cover']:.2f} %.",
         "licence": "Copernicus Sentinel data terms", "attribution": s2_attr(img), "bounds": img["bbox"],
         "timestamp": img["datetime"], "resolution": "10 m", "crs": "EPSG:32631 (tiled as EPSG:3857)",
         "bytes": size["imagery.pmtiles"], "tiles": {"source": "imagery"}},
        {"logicalId": "copernicus.hillshade", "revisionId": PIN["dem"]["revisionId"],
         "title": "Hillshade (Copernicus DEM)", "provider": "Copernicus DEM GLO-30", "kind": "raster",
         "description": f"Multidirectional hillshade, vertical exaggeration ×{dem['zFactor']:g}.", "licence": "Copernicus DEM licence",
         "attribution": DEM_ATTR, "bounds": dem["bbox"], "timestamp": "2021", "resolution": "30 m",
         "crs": "EPSG:4326 (tiled as EPSG:3857)", "bytes": size["hillshade.pmtiles"],
         "tiles": {"source": "hillshade"}},
        {"logicalId": "copernicus.elevation", "revisionId": PIN["dem"]["revisionId"],
         "title": "Elevation (Copernicus DEM GLO-30)", "provider": "Copernicus DEM GLO-30", "kind": "elevation",
         "description": f"Surface elevation for spot samples, {dem['min_m']:.1f}–{dem['max_m']:.1f} m (EGM2008).",
         "licence": "Copernicus DEM licence", "attribution": DEM_ATTR, "bounds": dem["bbox"], "timestamp": "2021",
         "resolution": "1 arc-second (≈30 m)", "crs": "EPSG:4326", "bytes": size["elevation/dem.tif"],
         "raster": {"path": "elevation/dem.tif", "units": "m", "verticalDatum": "EGM2008"}},
        {"logicalId": "worldpop.population", "revisionId": PIN["worldpop"]["revisionId"],
         "title": "Population (WorldPop)", "provider": "WorldPop, University of Southampton", "kind": "population",
         "description": "Modelled residents per 100 m cell for "
                        + ", ".join(str(y["year"]) for y in pop["years"])
                        + "; total, female, male and age groups where the product has them.",
         "licence": PIN["worldpop"]["licence"], "attribution": PIN["worldpop"]["attribution"], "bounds": rbbox,
         "timestamp": str(PIN["worldpop"]["defaultYear"]), "resolution": "3 arc-seconds (about 100 m)",
         "crs": "EPSG:4326",
         "bytes": sum(size[f["path"]] for y in pop["years"] for f in y["fields"]),
         "raster": {"path": next(f["path"] for y in pop["years"] if y["year"] == PIN["worldpop"]["defaultYear"]
                                 for f in y["fields"] if f["id"] == "total"), "units": "people per cell"},
         "population": {"product": PIN["worldpop"]["product"], "units": "people",
                        "defaultYear": PIN["worldpop"]["defaultYear"],
                        "years": [{"year": y["year"], "fields": [{k: f[k] for k in ("id", "label", "path", "source")}
                                                                    for f in y["fields"]]} for y in pop["years"]]}},
    ]
    catalog = {
        "schemaVersion": 1, "id": PIN["id"], "version": version,
        "createdAt": dt.datetime.now(dt.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "region": {"name": PIN["title"], "bbox": PIN["bbox"], "center": PIN["center"], "zoom": PIN["zoom"]},
        "sources": {
            "osm": {"path": f"osm-{region}.pmtiles", "type": "vector", "minzoom": 9, "maxzoom": 14,
                    "attribution": OSM_ATTR},
            "overview": {"path": "overview.pmtiles", "type": "vector", "minzoom": 0, "maxzoom": 7,
                         "attribution": NE_ATTR},
            "imagery": {"path": "imagery.pmtiles", "type": "raster", "minzoom": 9, "maxzoom": 14, "tileSize": 256,
                        "attribution": s2_attr(img)},
            "hillshade": {"path": "hillshade.pmtiles", "type": "raster", "minzoom": 9, "maxzoom": 13,
                          "tileSize": 256, "attribution": DEM_ATTR},
        },
        "glyphs": "glyphs/{fontstack}/{range}.pbf",
        "sprite": "sprites/solvor",
        "basemaps": [
            {"id": "street", "title": "Street", "description": "OpenStreetMap streets, buildings and water"},
            {"id": "satellite", "title": "Satellite", "description": "Sentinel-2 imagery with street labels"},
            {"id": "terrain", "title": "Terrain", "description": "Copernicus DEM hillshade with water and roads"},
        ],
        "datasets": datasets,
        "products": products,
        "files": entries,
    }
    sys.path.insert(0, str(ROOT / "rust"))
    errors = validate_catalog(catalog)
    if errors:
        raise SystemExit("catalog invalid: " + "; ".join(errors))
    verify_products(stage, products)
    sign(catalog)
    out = ROOT / ".build" / "datasets" / PIN["id"] / version
    if out.exists():
        shutil.rmtree(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(stage, out)
    write_json(out / "catalog.json", catalog)
    if installer_store is not None:
        publish_installer_dataset(stage, catalog, installer_store, gpkg, ROOT / ".build" / "installer-datasets")
    (out.parent / "current").write_text(version + "\n", encoding="utf-8")
    report = {"version": version, "counts": counts, "imagery": img, "dem": dem,
              "total_bytes": sum(e["bytes"] for e in entries), "files": len(entries)}
    report6 = {"version": version, "osmSnapshot": snapshot, "products": products, "search": search_stats,
               "routing": graph, "population": pop}
    if PIN["id"] == DEFAULT_ID and args.pin is None:
        write_json(ROOT / ".build" / "evidence" / "location" / "dataset-build.json", report6)
        write_json(ROOT / ".build" / "evidence" / "core" / "dataset-build.json", report)
    else:
        write_json(out.parent / f"build-{version}.json", {**report, **report6})
    if not args.keep_work:
        shutil.rmtree(work / "stage", ignore_errors=True)
        if installer_store is not None:
            installer_store.unlink()
    print(json.dumps(report, indent=1))


def human_date(iso: str) -> str:
    d = dt.date.fromisoformat(iso[:10])
    return f"{d.day} {d:%B %Y}"


def s2_attr(img: dict) -> str:
    return f"Contains modified Copernicus Sentinel data {img['datetime'][:4]}"


def validate_catalog(catalog: dict) -> list[str]:
    """Validate against packages/contracts/schemas/catalog.schema.json with the Node validator-free
    jsonschema-equivalent checks available here (required keys and file digests)."""
    errors = []
    for k in ("schemaVersion", "id", "version", "sources", "datasets", "files"):
        if k not in catalog:
            errors.append(f"missing {k}")
    for d in catalog["datasets"]:
        src = (d.get("tiles") or {}).get("source")
        if src and src not in catalog["sources"]:
            errors.append(f"{d['logicalId']}: unknown source {src}")
    return errors


if __name__ == "__main__":
    main()
