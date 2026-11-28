"""Data gate import samples: one real file per allowed driver, plus the failure cases.

Vector samples come from the real Delft OSM extract and other public fixtures under
fixtures/small; raster samples from the WorldPop and Sentinel-2 fixtures. Generated files are
written by GDAL, the same library a user's desktop GIS would use to make them.

    pixi run python tests/gates/data/samples.py [out_dir]
"""

from __future__ import annotations

import json
import shutil
import sys
import zipfile
from pathlib import Path

from osgeo import gdal, ogr

gdal.UseExceptions()
ROOT = Path(__file__).resolve().parents[3]
FIX = ROOT / "fixtures" / "small"
DEFAULT_OUT = ROOT / "tests" / "proof-output" / "data" / "samples"
DELFT = FIX / "vector" / "delft.gpkg"
AOI = (4.350, 52.005, 4.365, 52.015)


def _vt(dst: Path, src: Path, layer: str, fmt: str, **kw) -> Path:
    dst.unlink(missing_ok=True)
    opts = gdal.VectorTranslateOptions(format=fmt, layers=[layer], spatFilter=list(AOI), **kw)
    gdal.VectorTranslate(str(dst), str(src), options=opts)
    return dst


def _zip(dst: Path, files: list[Path]) -> Path:
    dst.unlink(missing_ok=True)
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
        for f in files:
            z.write(f, f.name)
    return dst


def build(out: Path = DEFAULT_OUT) -> dict:
    """Write the samples and return {name: {"path", "driver", "expect"}}."""
    out.mkdir(parents=True, exist_ok=True)
    tmp = out / "_work"
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir()
    s: dict[str, dict] = {}

    # Vector drivers (real OSM features from the Delft extract unless noted).
    s["geojson"] = {"path": _vt(out / "delft-roads.geojson", DELFT, "roads", "GeoJSON"), "driver": "GeoJSON"}
    s["geojsonseq"] = {"path": _vt(out / "delft-buildings.geojsons", DELFT, "buildings", "GeoJSONSeq"), "driver": "GeoJSONSeq"}
    s["gpkg"] = {"path": DELFT, "driver": "GPKG"}
    shp_dir = tmp / "shp"
    shp_dir.mkdir()
    _vt(shp_dir / "delft_buildings.shp", DELFT, "buildings", "ESRI Shapefile", dstSRS="EPSG:28992")
    s["shapefile"] = {"path": _zip(out / "delft-buildings-rd.zip", sorted(shp_dir.glob("delft_buildings.*"))), "driver": "ESRI Shapefile"}
    s["csv"] = {"path": FIX / "table" / "coordinates.csv", "driver": "CSV"}
    s["xlsx"] = {"path": FIX / "table" / "coordinates.xlsx", "driver": "XLSX"}
    s["kml"] = {"path": FIX / "vector" / "places.kml", "driver": "LIBKML"}
    s["kmz"] = {"path": FIX / "vector" / "places.kmz", "driver": "LIBKML"}
    s["parquet"] = {"path": FIX / "vector" / "overture_buildings_delft.parquet", "driver": "Parquet"}
    s["flatgeobuf"] = {"path": _vt(out / "delft-roads.fgb", DELFT, "roads", "FlatGeobuf"), "driver": "FlatGeobuf"}
    s["natural-earth"] = {"path": FIX / "vector" / "ne_110m_admin_0_countries.zip", "driver": "ESRI Shapefile"}

    # Raster drivers.
    s["geotiff"] = {"path": FIX / "raster" / "worldpop_delft_2025.tif", "driver": "GTiff"}
    cog = out / "s2-firenze-tci-cog.tif"
    cog.unlink(missing_ok=True)
    gdal.Translate(str(cog), str(FIX / "raster" / "s2_firenze_2025-06-13_tci.tif"), format="COG",
                   creationOptions=["COMPRESS=DEFLATE", "OVERVIEWS=AUTO"])
    s["cog"] = {"path": cog, "driver": "GTiff"}
    jp2 = out / "s2-firenze-tci.jp2"
    jp2.unlink(missing_ok=True)
    gdal.Translate(str(jp2), str(FIX / "raster" / "s2_firenze_2025-06-13_tci.tif"), format="JP2OpenJPEG",
                   creationOptions=["QUALITY=50"])
    s["jpeg2000"] = {"path": jp2, "driver": "JP2OpenJPEG"}

    # Failure cases: a Shapefile without .prj (needs a CRS), an unsupported file, a missing .dbf.
    noprj = tmp / "noprj"
    noprj.mkdir()
    _vt(noprj / "delft_roads.shp", DELFT, "roads", "ESRI Shapefile", dstSRS="EPSG:28992")
    (noprj / "delft_roads.prj").unlink()
    s["noprj"] = {"path": _zip(out / "noprj.zip", sorted(noprj.glob("delft_roads.*"))), "driver": "ESRI Shapefile",
                  "expect": "needs_crs", "crs": "EPSG:28992"}
    bad = out / "notes.docx"
    bad.write_bytes(b"PK\x03\x04 this is a word-processor file, not spatial data")
    s["unsupported"] = {"path": bad, "driver": None, "expect": "unsupported"}
    nodbf = [f for f in sorted(shp_dir.glob("delft_buildings.*")) if f.suffix != ".dbf"]
    s["missing-dbf"] = {"path": _zip(out / "missing-dbf.zip", nodbf), "driver": None, "expect": "unsupported"}

    shutil.rmtree(tmp, ignore_errors=True)
    for v in s.values():
        v["path"] = str(v["path"])
        v.setdefault("expect", "ok")
    return s


def feature_count(path: str, layer: str | None = None) -> int:
    ds = ogr.Open(path)
    lyr = ds.GetLayerByName(layer) if layer else ds.GetLayer(0)
    return lyr.GetFeatureCount()


if __name__ == "__main__":
    o = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_OUT
    print(json.dumps(build(o), indent=1))
