"""Deterministic local fixture server for the Phase 2 service adapters (no network).

    pixi run python tests/services/fixture_server.py [--port 8790]

Prints "READY <port>" when listening. Endpoints:
  /wms                 WMS 1.3.0 capabilities + GetMap (layers: dem in EPSG:3857, rd_only without it)
  /wfs                 WFS 2.0 capabilities + paged GeoJSON GetFeature (solvor:points, solvor:latlon)
  /wfs-gml             WFS capabilities offering only GML (unsupported format case)
  /ogcapi              OGC API Features (collection "points", max limit 500, next links)
  /rest/stations       JSON with ETag; POST /_admin/rest to change it; /rest/broken answers 500
  /stac                STAC API with POST /stac/search (bbox, datetime, paging)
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
}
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

STAC_ITEMS = [
    {"id": "S2_20250613", "datetime": "2025-06-13T10:20:31Z", "cloud": 3.2, "bbox": [11.24, 43.76, 11.36, 43.84]},
    {"id": "S2_20250919", "datetime": "2025-09-19T10:20:29Z", "cloud": 8.9, "bbox": [11.24, 43.76, 11.36, 43.84]},
    {"id": "S2_20240501", "datetime": "2024-05-01T10:20:31Z", "cloud": 41.0, "bbox": [11.24, 43.76, 11.36, 43.84]},
    {"id": "S2_LYON_20250613", "datetime": "2025-06-13T10:30:00Z", "cloud": 1.0, "bbox": [4.80, 45.70, 4.90, 45.80]},
]


def stac_item(it: dict, base: str) -> dict:
    w, s, e, n = it["bbox"]
    return {
        "type": "Feature", "stac_version": "1.0.0", "id": it["id"], "collection": "sentinel-2-fixture",
        "bbox": it["bbox"],
        "geometry": {"type": "Polygon", "coordinates": [[[w, s], [e, s], [e, n], [w, n], [w, s]]]},
        "properties": {"datetime": it["datetime"], "eo:cloud_cover": it["cloud"], "platform": "sentinel-2"},
        "assets": {"dem": {"href": f"{base}/files/dem.tif", "type": "image/tiff; application=geotiff; profile=cloud-optimized", "title": "DEM (COG)"}},
        "links": [{"rel": "self", "href": f"{base}/stac/items/{it['id']}"}],
    }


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
        m = re.fullmatch(r"/files/([\w.]+)", p)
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
            if "datetime" in body:
                a, _, z = body["datetime"].partition("/")
                if not z:
                    z = a
                items = [i for i in items if (a in ("", "..") or i["datetime"] >= a) and (z in ("", "..") or i["datetime"] <= z)]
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
