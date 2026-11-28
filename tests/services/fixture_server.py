"""Deterministic local fixture server for the data gate's service adapters (no network).

    pixi run python tests/services/fixture_server.py [--port 8790]

Prints "READY <port>" when listening. Endpoints:
  /wms                 WMS 1.3.0 capabilities + GetMap (layers: dem in EPSG:3857, rd_only without it)
  /wfs                 WFS 2.0 capabilities + paged GeoJSON GetFeature (solvor:points, solvor:latlon)
  /wfs-gml             WFS capabilities offering only GML (unsupported format case)
  /ogcapi              OGC API Features (collection "points", max limit 500, next links)
  /rest/stations       JSON with ETag; POST /_admin/rest to change it; /rest/broken answers 500
  /stac                STAC API with POST /stac/search (bbox, datetime, cloud filter, paging); the
                       Firenze Sentinel-2 items link the real fixture scenes (COGs under /files)
  /ncei                NOAA NCEI Access Data Service (daily-summaries JSON) from the GHCN fixture
  /openmeteo/forecast  Open-Meteo-shaped forecast (synthetic, deterministic; offline tests only)
  /openmeteo/archive   Open-Meteo-shaped ERA5 reanalysis (synthetic, deterministic)
  /xyz/{z}/{x}/{y}.png raster tiles; /xyz-bad/... answers HTML
  /files/<name>        fixture files with byte ranges (dem.tif is a COG)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import sys
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

from osgeo import gdal

gdal.UseExceptions()
ROOT = Path(__file__).resolve().parents[2]
FIX = ROOT / "fixtures"
FILES = {
    "dem.tif": FIX / "large" / "data" / "Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif",
    "dem_small.tif": FIX / "small" / "raster" / "dem_firenze_fiesole.tif",
    "delft.pmtiles": FIX / "small" / "tiles" / "delft.pmtiles",
    "tci.tif": FIX / "small" / "raster" / "s2_firenze_2025-06-13_tci.tif",
    "s2_firenze_2025-06-13.tif": FIX / "small" / "raster" / "s2_firenze_2025-06-13.tif",
    "s2_firenze_2025-08-22.tif": FIX / "small" / "raster" / "s2_firenze_2025-08-22.tif",
    "s2_firenze_2025-09-19.tif": FIX / "small" / "raster" / "s2_firenze_2025-09-19.tif",
    "s2_firenze_2025-06-13_tci.tif": FIX / "small" / "raster" / "s2_firenze_2025-06-13_tci.tif",
    "s2_firenze_2025-09-19_tci.tif": FIX / "small" / "raster" / "s2_firenze_2025-09-19_tci.tif",
}
GHCN = FIX / "small" / "observations" / "ghcnd_NLM00006260_2025-06.csv"
DEM = FIX / "small" / "raster" / "dem_firenze_fiesole.tif"
LOCK = threading.Lock()


def make_points(n: int = 2500) -> list[dict]:
    """A 50 x 50 grid of points over Delft with stable ids."""
    out = []
    for i in range(n):
        r, c = divmod(i, 50)
        out.append({
            "type": "Feature",
            "id": f"pt.{i + 1}",
            "geometry": {"type": "Point", "coordinates": [round(4.33 + c * 0.001, 6), round(51.99 + r * 0.001, 6)]},
            "properties": {"name": f"Point {i + 1}", "row": r, "col": c, "value": round(math.sin(i) * 100, 3), "even": i % 2 == 0},
        })
    return out


POINTS = make_points()
STATE = {
    "rest": [
        {"station_id": "NL01", "name": "Delft", "lat": 52.0116, "lon": 4.3571, "temp": 11.5},
        {"station_id": "NL02", "name": "Rotterdam", "lat": 51.9225, "lon": 4.4792, "temp": 12.1},
        {"station_id": "NL03", "name": "Den Haag", "lat": 52.0705, "lon": 4.3007, "temp": 10.8},
    ],
}

# The Firenze items are the real fixture scenes (acquisition time and scene cloud cover from the
# fixture manifest); their "bands" asset is the 5-band COG (B02, B03, B04, B08, SCL).
FIRENZE = [11.235, 43.760, 11.270, 43.780]
STAC_ITEMS = [
    {"id": "S2A_T32TPP_20250613T101730_L2A", "datetime": "2025-06-13T10:18:57.589Z", "cloud": 0.922953, "bbox": FIRENZE,
     "platform": "sentinel-2a", "bands": "s2_firenze_2025-06-13.tif", "visual": "s2_firenze_2025-06-13_tci.tif"},
    {"id": "S2A_T32TPP_20250822T101635_L2A", "datetime": "2025-08-22T10:18:57.038Z", "cloud": 32.303235, "bbox": FIRENZE,
     "platform": "sentinel-2a", "bands": "s2_firenze_2025-08-22.tif"},
    {"id": "S2C_T32TPP_20250919T101514_L2A", "datetime": "2025-09-19T10:18:55.778Z", "cloud": 0.001795, "bbox": FIRENZE,
     "platform": "sentinel-2c", "bands": "s2_firenze_2025-09-19.tif", "visual": "s2_firenze_2025-09-19_tci.tif"},
    {"id": "S2_20240501", "datetime": "2024-05-01T10:20:31Z", "cloud": 41.0, "bbox": [11.24, 43.76, 11.36, 43.84], "platform": "sentinel-2b"},
    {"id": "S2_LYON_20250613", "datetime": "2025-06-13T10:30:00Z", "cloud": 1.0, "bbox": [4.80, 45.70, 4.90, 45.80], "platform": "sentinel-2a"},
]
COG = "image/tiff; application=geotiff; profile=cloud-optimized"


def stac_item(it: dict, base: str) -> dict:
    w, s, e, n = it["bbox"]
    assets = {"dem": {"href": f"{base}/files/dem.tif", "type": COG, "title": "DEM (COG)"},
              # Like CDSE: the full product needs an account.
              "product": {"href": f"s3://eodata/Sentinel-2/MSI/L2A/{it['id']}.SAFE", "type": "application/zip", "title": "Full product (account needed)"}}
    if it.get("bands"):
        assets["bands"] = {"href": f"{base}/files/{it['bands']}", "type": COG, "roles": ["data"], "gsd": 10,
                           "title": "B02, B03, B04, B08, SCL (10 m)"}
    if it.get("visual"):
        assets["visual"] = {"href": f"{base}/files/{it['visual']}", "type": COG, "roles": ["visual"], "title": "True colour (TCI)"}
    return {
        "type": "Feature", "stac_version": "1.0.0", "id": it["id"], "collection": "sentinel-2-fixture",
        "bbox": it["bbox"],
        "geometry": {"type": "Polygon", "coordinates": [[[w, s], [e, s], [e, n], [w, n], [w, s]]]},
        "properties": {"datetime": it["datetime"], "eo:cloud_cover": it["cloud"], "platform": it["platform"],
                       "constellation": "sentinel-2", "instruments": ["msi"], "processing:level": "L2A",
                       "grid:code": "MGRS-32TPP", "gsd": 10},
        "assets": assets,
        "links": [{"rel": "self", "href": f"{base}/stac/items/{it['id']}"}],
    }


def cloud_limit(body: dict) -> float | None:
    """CQL2-JSON `eo:cloud_cover <= n` or the query extension's `lte`."""
    f = body.get("filter")
    if isinstance(f, dict) and f.get("op") in ("<=", "<") and f.get("args", [{}])[0].get("property") == "eo:cloud_cover":
        return float(f["args"][1])
    q = body.get("query", {}).get("eo:cloud_cover", {})
    return float(q["lte"]) if "lte" in q else None


def ncei(q: dict) -> list:
    """daily-summaries records (values as stored, attributes "M,Q,S,TIME") from the GHCN fixture."""
    stations = q.get("STATIONS", "").split(",")
    start, end = q.get("STARTDATE", "0000-00-00"), q.get("ENDDATE", "9999-99-99")
    types = [t for t in q.get("DATATYPES", "").split(",") if t]
    by_date: dict[str, dict] = {}
    for line in GHCN.read_text().splitlines()[1:]:
        st, d, el, v, m, qf, sf, t = (line.split(",") + [""] * 8)[:8]
        if st not in stations or (types and el not in types):
            continue
        day = f"{d[:4]}-{d[4:6]}-{d[6:]}"
        if not (start <= day <= end):
            continue
        rec = by_date.setdefault(day, {"DATE": day, "STATION": st, "LATITUDE": "52.0989", "LONGITUDE": "5.1794",
                                       "ELEVATION": "2.0", "NAME": "DE BILT, NL"})
        rec[el] = f"{int(v):>5}"
        rec[f"{el}_ATTRIBUTES"] = f"{m},{qf},{sf}" + (f",{t}" if t else "")
    return [by_date[k] for k in sorted(by_date)]


def open_meteo(q: dict, product: str) -> dict:
    """Deterministic hourly series shaped like Open-Meteo (test data, not weather)."""
    import datetime as dt
    lat, lon = float(q.get("LATITUDE", 0)), float(q.get("LONGITUDE", 0))
    if product == "archive":
        d0 = dt.date.fromisoformat(q.get("START_DATE", "2025-06-01"))
        d1 = dt.date.fromisoformat(q.get("END_DATE", "2025-06-02"))
        hours = int(((d1 - d0).days + 1) * 24)
    else:
        d0 = dt.date(2025, 6, 13)
        hours = int(q.get("FORECAST_DAYS", 2)) * 24
    t0 = dt.datetime(d0.year, d0.month, d0.day)
    times = [(t0 + dt.timedelta(hours=h)).strftime("%Y-%m-%dT%H:%M") for h in range(hours)]
    temp = [round(15 + 6 * math.sin((h - 9) / 24 * 2 * math.pi), 1) for h in range(hours)]
    rain = [0.4 if h % 24 in (15, 16) else 0.0 for h in range(hours)]
    if product == "archive" and hours > 30:
        temp[30] = None  # one missing hour: shown as a gap
    return {"latitude": lat, "longitude": lon, "elevation": 2.0, "generationtime_ms": 0.1, "utc_offset_seconds": 0,
            "timezone": "GMT", "hourly_units": {"time": "iso8601", "temperature_2m": "°C", "precipitation": "mm"},
            "hourly": {"time": times, "temperature_2m": temp, "precipitation": rain}}


def mercator_bbox(z: int, x: int, y: int) -> tuple[float, float, float, float]:
    o = 20037508.342789244
    res = 2 * o / (256 * 2 ** z)
    minx = -o + x * 256 * res
    maxy = o - y * 256 * res
    return minx, maxy - 256 * res, minx + 256 * res, maxy


def render_png(bbox3857: tuple[float, float, float, float], w: int = 256, h: int = 256) -> bytes:
    name = f"/vsimem/{uuid.uuid4().hex}"
    ds = gdal.Warp(name + ".tif", str(DEM), format="GTiff", dstSRS="EPSG:3857", outputBounds=bbox3857, width=w, height=h,
                   resampleAlg="bilinear", dstNodata=-9999, outputType=gdal.GDT_Float32)
    ds = None
    gdal.Translate(name + ".png", name + ".tif", format="PNG", outputType=gdal.GDT_Byte, scaleParams=[[0, 800, 0, 255]])
    f = gdal.VSIFOpenL(name + ".png", "rb")
    gdal.VSIFSeekL(f, 0, 2)
    size = gdal.VSIFTellL(f)
    gdal.VSIFSeekL(f, 0, 0)
    data = gdal.VSIFReadL(1, size, f)
    gdal.VSIFCloseL(f)
    gdal.Unlink(name + ".tif")
    gdal.Unlink(name + ".png")
    return data


def wms_caps(base: str) -> str:
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<WMS_Capabilities version="1.3.0" xmlns="http://www.opengis.net/wms" xmlns:xlink="http://www.w3.org/1999/xlink">
 <Service><Name>WMS</Name><Title>Solvor fixture WMS</Title><MaxWidth>4096</MaxWidth><MaxHeight>4096</MaxHeight></Service>
 <Capability>
  <Request><GetMap><Format>image/png</Format><Format>image/jpeg</Format>
   <DCPType><HTTP><Get><OnlineResource xlink:href="{base}/wms?"/></Get></HTTP></DCPType></GetMap></Request>
  <Layer><Title>Root</Title><CRS>EPSG:4326</CRS>
   <Layer queryable="0"><Name>dem</Name><Title>Firenze elevation &amp; relief</Title><CRS>EPSG:3857</CRS>
    <EX_GeographicBoundingBox><westBoundLongitude>11.2498</westBoundLongitude><eastBoundLongitude>11.3501</eastBoundLongitude>
    <southBoundLatitude>43.7798</southBoundLatitude><northBoundLatitude>43.8401</northBoundLatitude></EX_GeographicBoundingBox></Layer>
   <Layer><Name>rd_only</Name><Title>Dutch grid only</Title><CRS>EPSG:28992</CRS></Layer>
  </Layer>
 </Capability>
</WMS_Capabilities>"""


def wfs_caps(base: str, json_output: bool, path: str) -> str:
    fmt = "<ows:Value>application/json</ows:Value>" if json_output else ""
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<wfs:WFS_Capabilities version="2.0.0" xmlns:wfs="http://www.opengis.net/wfs/2.0" xmlns:ows="http://www.opengis.net/ows/1.1" xmlns:xlink="http://www.w3.org/1999/xlink">
 <ows:ServiceIdentification><ows:Title>Solvor fixture WFS</ows:Title></ows:ServiceIdentification>
 <ows:OperationsMetadata>
  <ows:Operation name="GetFeature"><ows:DCP><ows:HTTP><ows:Get xlink:href="{base}{path}?"/></ows:HTTP></ows:DCP>
   <ows:Parameter name="outputFormat"><ows:AllowedValues>{fmt}<ows:Value>application/gml+xml; version=3.2</ows:Value></ows:AllowedValues></ows:Parameter>
  </ows:Operation>
  <ows:Constraint name="ImplementsResultPaging"><ows:NoValues/><ows:DefaultValue>TRUE</ows:DefaultValue></ows:Constraint>
  <ows:Constraint name="CountDefault"><ows:NoValues/><ows:DefaultValue>1000</ows:DefaultValue></ows:Constraint>
 </ows:OperationsMetadata>
 <wfs:FeatureTypeList>
  <wfs:FeatureType><wfs:Name>solvor:points</wfs:Name><wfs:Title>Grid points</wfs:Title><wfs:DefaultCRS>urn:ogc:def:crs:EPSG::4326</wfs:DefaultCRS>
   <ows:WGS84BoundingBox><ows:LowerCorner>4.33 51.99</ows:LowerCorner><ows:UpperCorner>4.379 52.039</ows:UpperCorner></ows:WGS84BoundingBox></wfs:FeatureType>
  <wfs:FeatureType><wfs:Name>solvor:latlon</wfs:Name><wfs:Title>Grid points (lat/lon order)</wfs:Title><wfs:DefaultCRS>urn:ogc:def:crs:EPSG::4326</wfs:DefaultCRS>
   <ows:WGS84BoundingBox><ows:LowerCorner>4.33 51.99</ows:LowerCorner><ows:UpperCorner>4.379 52.039</ows:UpperCorner></ows:WGS84BoundingBox></wfs:FeatureType>
 </wfs:FeatureTypeList>
</wfs:WFS_Capabilities>"""


def in_bbox(f: dict, b: list[float]) -> bool:
    x, y = f["geometry"]["coordinates"]
    return b[0] <= x <= b[2] and b[1] <= y <= b[3]


class Handler(BaseHTTPRequestHandler):
    server_version = "SolvorFixture/1"

    def log_message(self, *a):  # quiet
        pass

    @property
    def base(self) -> str:
        return f"http://{self.headers.get('Host')}"

    def send(self, code: int, body: bytes | str, ctype: str = "application/json", headers: dict | None = None):
        if isinstance(body, str):
            body = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Access-Control-Allow-Origin", "*")
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.end_headers()

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        u = urlparse(self.path)
        q = {k.upper(): v[-1] for k, v in parse_qs(u.query).items()}
        p = u.path
        if p == "/wms":
            req = q.get("REQUEST", "").lower()
            if req == "getcapabilities":
                return self.send(200, wms_caps(self.base), "text/xml")
            if req == "getmap":
                if "28992" in q.get("CRS", ""):
                    return self.send(200, "<ServiceExceptionReport><ServiceException>CRS not supported</ServiceException></ServiceExceptionReport>", "text/xml")
                b = [float(v) for v in q["BBOX"].split(",")]
                return self.send(200, render_png(tuple(b), int(q.get("WIDTH", 256)), int(q.get("HEIGHT", 256))), "image/png")
            return self.send(400, "<ServiceExceptionReport><ServiceException>unknown request</ServiceException></ServiceExceptionReport>", "text/xml")
        if p in ("/wfs", "/wfs-gml"):
            req = q.get("REQUEST", "").lower()
            if req == "getcapabilities":
                return self.send(200, wfs_caps(self.base, p == "/wfs", p), "text/xml")
            if req == "getfeature":
                tn = q.get("TYPENAMES") or q.get("TYPENAME", "")
                feats = POINTS
                if "BBOX" in q:
                    b = [float(v) for v in q["BBOX"].split(",")[:4]]
                    feats = [f for f in feats if in_bbox(f, b)]
                start, count = int(q.get("STARTINDEX", 0)), int(q.get("COUNT", 1000))
                page = feats[start:start + count]
                if tn == "solvor:latlon":
                    page = [dict(f, geometry={"type": "Point", "coordinates": f["geometry"]["coordinates"][::-1]}) for f in page]
                return self.send(200, json.dumps({"type": "FeatureCollection", "numberMatched": len(feats), "numberReturned": len(page), "features": page}), "application/json")
        if p == "/ogcapi" or p == "/ogcapi/":
            return self.send(200, json.dumps({"title": "Solvor fixture OGC API", "links": [{"rel": "data", "href": f"{self.base}/ogcapi/collections"}]}))
        if p == "/ogcapi/collections":
            return self.send(200, json.dumps({"collections": [{"id": "points", "title": "Grid points", "extent": {"spatial": {"bbox": [[4.33, 51.99, 4.379, 52.039]]}}}]}))
        m = re.fullmatch(r"/ogcapi/collections/(\w+)/items", p)
        if m:
            if m.group(1) != "points":
                return self.send(404, json.dumps({"code": "NotFound"}))
            limit = int(q.get("LIMIT", 10))
            if limit > 500:
                return self.send(400, json.dumps({"code": "InvalidParameterValue", "description": "limit must be <= 500"}))
            offset = int(q.get("OFFSET", 0))
            feats = POINTS
            if "BBOX" in q:
                feats = [f for f in feats if in_bbox(f, [float(v) for v in q["BBOX"].split(",")])]
            page = feats[offset:offset + limit]
            links = []
            if offset + limit < len(feats):
                links.append({"rel": "next", "href": f"/ogcapi/collections/points/items?f=json&limit={limit}&offset={offset + limit}"
                              + (f"&bbox={q['BBOX']}" if "BBOX" in q else "")})
            return self.send(200, json.dumps({"type": "FeatureCollection", "numberMatched": len(feats), "numberReturned": len(page), "features": page, "links": links}), "application/geo+json")
        if p == "/rest/stations":
            with LOCK:
                body = json.dumps({"meta": {"source": "fixture"}, "data": {"items": STATE["rest"]}})
            etag = '"' + hashlib.sha256(body.encode()).hexdigest()[:16] + '"'
            if self.headers.get("If-None-Match") == etag:
                self.send_response(304)
                self.send_header("ETag", etag)
                self.end_headers()
                return
            return self.send(200, body, "application/json", {"ETag": etag})
        if p == "/rest/broken":
            return self.send(500, json.dumps({"error": "upstream down"}))
        if p == "/stac" or p == "/stac/":
            return self.send(200, json.dumps({"type": "Catalog", "id": "fixture", "conformsTo": ["https://api.stacspec.org/v1.0.0/item-search"],
                                              "links": [{"rel": "search", "href": f"{self.base}/stac/search", "method": "POST"}]}))
        m = re.fullmatch(r"/(xyz|xyz-bad)/(\d+)/(\d+)/(\d+)\.png", p)
        if m:
            if m.group(1) == "xyz-bad":
                return self.send(200, "<html>not a tile</html>", "text/html")
            z, x, y = map(int, m.groups()[1:])
            return self.send(200, render_png(mercator_bbox(z, x, y)), "image/png")
        if p == "/ncei":
            return self.send(200, json.dumps(ncei(q)))
        if p in ("/openmeteo/forecast", "/openmeteo/archive"):
            return self.send(200, json.dumps(open_meteo(q, p.rsplit("/", 1)[1])))
        m = re.fullmatch(r"/files/([\w.\-]+)", p)
        if m and m.group(1) in FILES and FILES[m.group(1)].exists():
            return self.serve_file(FILES[m.group(1)])
        return self.send(404, json.dumps({"error": "not found"}))

    def serve_file(self, path: Path):
        data = path.read_bytes()
        rng = self.headers.get("Range")
        if rng and rng.startswith("bytes="):
            a, _, b = rng[6:].partition("-")
            start = int(a)
            end = int(b) if b else len(data) - 1
            end = min(end, len(data) - 1)
            return self.send(206, data[start:end + 1], "application/octet-stream",
                             {"Content-Range": f"bytes {start}-{end}/{len(data)}", "Accept-Ranges": "bytes"})
        return self.send(200, data, "application/octet-stream", {"Accept-Ranges": "bytes"})

    def do_POST(self):
        u = urlparse(self.path)
        n = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(n) or b"{}")
        if u.path == "/_admin/rest":
            with LOCK:
                STATE["rest"] = body["items"]
            return self.send(200, json.dumps({"ok": True}))
        if u.path == "/stac/search":
            items = STAC_ITEMS
            if "bbox" in body:
                b = body["bbox"]
                items = [i for i in items if not (i["bbox"][2] < b[0] or i["bbox"][0] > b[2] or i["bbox"][3] < b[1] or i["bbox"][1] > b[3])]
            lim = cloud_limit(body)
            if lim is not None:
                items = [i for i in items if i["cloud"] <= lim]
            if "datetime" in body:
                a, _, z = body["datetime"].partition("/")
                if not z:
                    z = a
                items = [i for i in items if (a in ("", "..") or i["datetime"] >= a) and (z in ("", "..") or i["datetime"] <= z)]
            items = sorted(items, key=lambda i: i["datetime"])
            limit = int(body.get("limit", 10))
            token = int(body.get("token", 0))
            page = items[token:token + limit]
            links = []
            if token + limit < len(items):
                links.append({"rel": "next", "href": f"{self.base}/stac/search", "method": "POST", "body": {"token": token + limit}})
            return self.send(200, json.dumps({"type": "FeatureCollection", "features": [stac_item(i, self.base) for i in page],
                                              "numberMatched": len(items), "links": links}), "application/geo+json")
        return self.send(404, json.dumps({"error": "not found"}))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8790)
    a = ap.parse_args()
    srv = ThreadingHTTPServer(("127.0.0.1", a.port), Handler)
    print(f"READY {srv.server_address[1]}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
