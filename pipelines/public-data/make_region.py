"""Write a region pin (the inputs of a region pack) for any place.

    pixi run python pipelines/public-data/make_region.py --name "Luxembourg City" \\
        --bbox 6.08,49.57,6.19,49.65 [--id solvor-luxembourg-city] [--aoi W,S,E,N] [--years 2025,2020]

Resolves, from the bounding box:
- the smallest Geofabrik OpenStreetMap extract that contains it, pinned to its dated file;
- a recent low-cloud Sentinel-2 L2A scene (Earth Search) whose footprint covers the imagery area;
- the Copernicus DEM GLO-30 tiles that cover the elevation area (tiles over open sea do not exist);
- the WorldPop R2025A country files (total, female, male and age groups) of every country the
  box touches (Natural Earth admin-0 boundaries).

The imagery and elevation area is the whole box, or --aoi for large regions (a country pack keeps
its basemap, search, routing and population country-wide). Writes pipelines/public-data/regions/<id>.pin.json;
build_dataset.py --pin <file> then builds and signs the pack. Downloads are cached in the build root.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import re
import sys
from pathlib import Path

import requests
from osgeo import ogr

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import BUILD_ROOT  # noqa: E402

ogr.UseExceptions()
HERE = Path(__file__).resolve().parent
DEFAULT = json.loads((HERE / "dataset.pin.json").read_text(encoding="utf-8"))
UA = {"User-Agent": "SolvorDatasetBuilder/0.1"}
DOWNLOADS = BUILD_ROOT / "downloads"
GEOFABRIK_INDEX = "https://download.geofabrik.de/index-v1.json"
EARTH_SEARCH = "https://earth-search.aws.element84.com/v1"
DEM = "https://copernicus-dem-30m.s3.amazonaws.com"
WP = "https://data.worldpop.org/GIS"
NE_ADMIN0 = "https://naciscdn.org/naturalearth/50m/cultural/ne_50m_admin_0_countries.zip"


def box_geom(b: list[float]) -> ogr.Geometry:
    w, s, e, n = b
    return ogr.CreateGeometryFromWkt(f"POLYGON(({w} {s},{e} {s},{e} {n},{w} {n},{w} {s}))")


def cached(url: str, name: str, max_age_days: float = 1.0) -> Path:
    p = DOWNLOADS / "region-index" / name
    p.parent.mkdir(parents=True, exist_ok=True)
    fresh = p.exists() and (dt.datetime.now().timestamp() - p.stat().st_mtime) < max_age_days * 86400
    if not fresh:
        r = requests.get(url, headers=UA, timeout=120)
        r.raise_for_status()
        p.write_bytes(r.content)
    return p


def geofabrik(b: list[float], extract: str | None = None) -> dict:
    """The smallest extract containing the box (or the named one), pinned to the dated file of its
    latest state."""
    idx = json.loads(cached(GEOFABRIK_INDEX, "geofabrik-index-v1.json").read_text(encoding="utf-8"))
    want = box_geom(b)
    best = None
    for f in idx["features"]:
        if not f.get("geometry") or "pbf" not in f["properties"].get("urls", {}):
            continue
        if extract:
            if f["properties"]["id"] == extract:
                best = (0, f["properties"])
                break
            continue
        g = ogr.CreateGeometryFromJson(json.dumps(f["geometry"]))
        if g.Contains(want):
            area = g.GetArea()
            if best is None or area < best[0]:
                best = (area, f["properties"])
    if best is None:
        raise SystemExit(f"no Geofabrik extract named {extract}" if extract else
                         "no single Geofabrik extract contains this box: split the region, choose a smaller box or name one with --extract")
    props = best[1]
    latest = props["urls"]["pbf"]
    updates = props["urls"].get("updates")
    stamp = None
    if updates:
        st = requests.get(f"{updates}/state.txt", headers=UA, timeout=60).text
        m = re.search(r"timestamp=(\d{4})-(\d{2})-(\d{2})T", st)
        if m:
            stamp = dt.date(int(m.group(1)), int(m.group(2)), int(m.group(3)))
    if stamp is None:
        raise SystemExit(f"could not read the replication state of {props['id']}")
    dated = latest.replace("-latest.osm.pbf", f"-{stamp:%y%m%d}.osm.pbf")
    if requests.head(dated, headers=UA, timeout=60, allow_redirects=True).status_code != 200:
        raise SystemExit(f"the dated extract {dated} is not available yet; try again later")
    return {"url": dated, "file": dated.rsplit("/", 1)[1], "revisionId": f"osm-{props['id']}-{stamp:%y%m%d}",
            "timestamp": stamp.isoformat(), "extract": props["id"]}


def sentinel2(b: list[float]) -> dict:
    """A recent low-cloud Sentinel-2 L2A scene whose footprint covers the box."""
    end = dt.date.today()
    start = end - dt.timedelta(days=400)
    want = box_geom(b)
    body = {
        "collections": ["sentinel-2-c1-l2a"],
        "bbox": b,
        "datetime": f"{start.isoformat()}T00:00:00Z/{end.isoformat()}T23:59:59Z",
        "limit": 100,
        "query": {"eo:cloud_cover": {"lt": 15}},
        "sortby": [{"field": "properties.eo:cloud_cover", "direction": "asc"}],
    }
    r = requests.post(f"{EARTH_SEARCH}/search", json=body, headers=UA, timeout=120)
    r.raise_for_status()
    for it in r.json().get("features", []):
        g = ogr.CreateGeometryFromJson(json.dumps(it["geometry"]))
        if g.Contains(want) and "visual" in it.get("assets", {}):
            link = next((lk["href"] for lk in it.get("links", []) if lk.get("rel") == "self"), None)
            link = link or f"{EARTH_SEARCH}/collections/sentinel-2-c1-l2a/items/{it['id']}"
            day = it["properties"]["datetime"][:10]
            return {"stacItem": link, "asset": "visual", "revisionId": f"s2-{it['id']}", "timestamp": day,
                    "cloudCover": it["properties"].get("eo:cloud_cover"), "bbox": b}
    raise SystemExit("no low-cloud Sentinel-2 scene covers the imagery area in the last 13 months: use a smaller --aoi")


def dem_tiles(b: list[float]) -> list[str]:
    w, s, e, n = b
    out = []
    for lat in range(math.floor(s), math.ceil(n)):
        for lon in range(math.floor(w), math.ceil(e)):
            ns = f"{'N' if lat >= 0 else 'S'}{abs(lat):02d}"
            ew = f"{'E' if lon >= 0 else 'W'}{abs(lon):03d}"
            name = f"Copernicus_DSM_COG_10_{ns}_00_{ew}_00_DEM"
            url = f"{DEM}/{name}/{name}.tif"
            # Tiles over open sea are not published.
            if requests.head(url, headers=UA, timeout=60).status_code == 200:
                out.append(url)
    if not out:
        raise SystemExit("no Copernicus DEM tile covers the elevation area")
    return out


def countries(b: list[float]) -> list[str]:
    z = cached(NE_ADMIN0, "ne_50m_admin_0_countries.zip", max_age_days=365)
    ds = ogr.Open(f"/vsizip/{z.as_posix()}/ne_50m_admin_0_countries.shp")
    lyr = ds.GetLayer(0)
    lyr.SetSpatialFilter(box_geom(b))
    want = box_geom(b)
    out = []
    for f in lyr:
        g = f.GetGeometryRef()
        if g is not None and g.Intersects(want):
            iso = f.GetField("ADM0_A3") if f.GetField("ISO_A3") in (None, "-99") else f.GetField("ISO_A3")
            if iso and iso not in out:
                out.append(iso)
    if not out:
        raise SystemExit("the box touches no country (open sea?)")
    return out


def worldpop(isos: list[str], years: list[int]) -> dict:
    def total(y: int, iso: str) -> str:
        return f"{WP}/Population/Global_2015_2030/R2025A/{y}/{iso}/v1/100m/constrained/{iso.lower()}_pop_{y}_CN_100m_R2025A_v1.tif"

    def agesex(y: int, iso: str, part: str) -> str:
        return f"{WP}/AgeSex_structures/Global_2015_2030/R2025A/{y}/{iso}/v1/100m/constrained/{iso.lower()}_{part}_{y}_CN_100m_R2025A_v1.tif"

    yrs: dict = {}
    for i, y in enumerate(years):
        fields: dict = {"total": {"label": "Total population", "sum": [total(y, c) for c in isos]}}
        if i == 0:
            # Age and sex structure for the default (first) year, as in the bundled example region.
            fields["female"] = {"label": "Female", "sum": [agesex(y, c, "T_F") for c in isos]}
            fields["male"] = {"label": "Male", "sum": [agesex(y, c, "T_M") for c in isos]}
            fields["age_0_14"] = {"label": "Age 0–14", "sum": [agesex(y, c, f"t_{a:02d}") for c in isos for a in (0, 1, 5, 10)]}
            fields["age_65_plus"] = {"label": "Age 65 and over", "sum": [agesex(y, c, f"t_{a}") for c in isos for a in (65, 70, 75, 80, 85, 90)]}
            fields["age_15_64"] = {"label": "Age 15–64", "sum": [agesex(y, c, p) for c in isos for p in ("T_F", "T_M")],
                                   "minus": ["age_0_14", "age_65_plus"]}
        yrs[str(y)] = fields
    missing = [u for f in yrs.values() for s in f.values() for u in s["sum"]
               if requests.head(u, headers=UA, timeout=60).status_code != 200]
    if missing:
        raise SystemExit(f"WorldPop files not found ({len(missing)}), e.g. {missing[0]}")
    return {**{k: DEFAULT["worldpop"][k] for k in ("release", "product", "licence", "attribution")},
            "revisionId": f"worldpop-global2-r2025a-{'-'.join(c.lower() for c in isos)}", "defaultYear": years[0], "years": yrs}


def zoom_for(b: list[float]) -> float:
    w, s, e, n = b
    span = max(e - w, (n - s) * 1.5)
    return round(max(4.0, min(14.0, math.log2(360 / max(span, 1e-6)) + 1.0)), 1)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--name", required=True)
    ap.add_argument("--bbox", required=True, help="W,S,E,N in degrees")
    ap.add_argument("--id", default=None)
    ap.add_argument("--aoi", default=None, help="imagery and elevation area W,S,E,N (default: the whole box)")
    ap.add_argument("--years", default="2025,2020")
    ap.add_argument("--z-factor", type=float, default=1.0, help="hillshade exaggeration (flat regions: 4–6)")
    ap.add_argument("--extract", default=None, help="Geofabrik extract id (default: the smallest that contains the box)")
    ap.add_argument("--countries", default=None, help="WorldPop countries ISO3, comma-separated (default: every country the box touches)")
    args = ap.parse_args()
    b = [float(x) for x in args.bbox.split(",")]
    aoi = [float(x) for x in args.aoi.split(",")] if args.aoi else b
    if not (b[0] < b[2] and b[1] < b[3]):
        raise SystemExit("the box must be W,S,E,N with W < E and S < N")
    rid = args.id or "solvor-" + re.sub(r"[^a-z0-9]+", "-", args.name.lower()).strip("-")
    print(f"[{rid}] OpenStreetMap extract…", flush=True)
    osm = geofabrik(b, args.extract)
    print(f"  {osm['extract']} {osm['timestamp']}", flush=True)
    print("Sentinel-2 scene…", flush=True)
    s2 = sentinel2(aoi)
    print(f"  {s2['revisionId']} ({s2['timestamp']}, cloud {s2['cloudCover']:.1f} %)", flush=True)
    print("DEM tiles…", flush=True)
    dem = {"tiles": dem_tiles(aoi), "revisionId": "cop-dem-glo30", "zFactor": args.z_factor, "bbox": aoi}
    print(f"  {len(dem['tiles'])} tiles", flush=True)
    print("WorldPop…", flush=True)
    isos = args.countries.split(",") if args.countries else countries(b)
    wp = worldpop(isos, [int(y) for y in args.years.split(",")])
    print(f"  {', '.join(isos)}", flush=True)
    pin = {
        "id": rid,
        "slug": rid.removeprefix("solvor-"),
        "title": args.name,
        "bbox": b,
        "center": [round((b[0] + b[2]) / 2, 5), round((b[1] + b[3]) / 2, 5)],
        "zoom": zoom_for(b),
        "osm": {k: osm[k] for k in ("url", "file", "revisionId", "timestamp")},
        "sentinel2": {k: s2[k] for k in ("stacItem", "asset", "revisionId", "timestamp", "bbox")},
        "dem": dem,
        "naturalEarth": DEFAULT["naturalEarth"],
        "glyphs": DEFAULT["glyphs"],
        "routing": DEFAULT["routing"],
        "worldpop": wp,
    }
    out = HERE / "regions" / f"{rid}.pin.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(pin, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {out.relative_to(HERE.parents[1]).as_posix()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
