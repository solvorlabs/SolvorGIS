"""Phase 0 step 6b: Cairo export proof.

    pixi run python tests/proofs/print_proof.py

1. Builds a serializable print scene (A3 landscape) from fixtures with GDAL: a clipped
   Sentinel-2 true-colour raster, OSM roads and water from the Firenze PMTiles, place
   labels, title (non-ASCII), attribution and a north arrow.
2. Renders it with `solvor-print-proof` to PDF + SVG (vector), PNG + JPEG at A3/300 dpi
   and one ~180 MP PNG, each mode in a separate process to measure peak memory.
3. Validates the outputs with independent readers (pypdf, XML parser, GDAL PNG/JPEG).
Writes docs/evidence/phase0/print-proof.json.
"""

from __future__ import annotations

import json
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
from osgeo import gdal, ogr, osr

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, write_json  # noqa: E402

gdal.UseExceptions()
ogr.UseExceptions()
OUT = ROOT / "tests" / "proof-output" / "print"
EVIDENCE = ROOT / "docs" / "evidence" / "phase0" / "print-proof.json"
FIX = ROOT / "fixtures"
A3 = (420.0, 297.0)


def build_scene() -> Path:
    OUT.mkdir(parents=True, exist_ok=True)
    tci = gdal.Open(str(FIX / "small/raster/s2_firenze_2025-06-13_tci.tif"))
    gt = tci.GetGeoTransform()
    w, h = tci.RasterXSize, tci.RasterYSize
    minx, maxy = gt[0], gt[3]
    maxx, miny = minx + w * gt[1], maxy + h * gt[5]
    # RGBA PNG of the raster (alpha from the mask) for the scene
    rgb = tci.ReadAsArray()[:3]
    alpha = np.where(rgb.sum(axis=0) > 0, 255, 0).astype("uint8")
    mem = gdal.GetDriverByName("MEM").Create("", w, h, 4, gdal.GDT_Byte)
    for i in range(3):
        mem.GetRasterBand(i + 1).WriteArray(rgb[i])
    mem.GetRasterBand(4).WriteArray(alpha)
    gdal.GetDriverByName("PNG").CreateCopy(str(OUT / "raster.png"), mem)

    # The map extent is deliberately larger than the raster on the west side so the clip
    # region and the raster bounds differ; the frame clip must cut the raster at the frame.
    ext = (minx - 400.0, miny + 300.0, maxx - 300.0, maxy - 200.0)
    utm = osr.SpatialReference()
    utm.ImportFromEPSG(32632)
    utm.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    pm = gdal.OpenEx(str(FIX / "large/data/firenze.pmtiles"), open_options=["ZOOM_LEVEL=14"])
    merc = pm.GetLayer(0).GetSpatialRef()
    merc.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    ct = osr.CoordinateTransformation(merc, utm)
    back = osr.CoordinateTransformation(utm, merc)
    (x0, y0, _), (x1, y1, _) = back.TransformPoint(ext[0], ext[1]), back.TransformPoint(ext[2], ext[3])
    paths, labels = [], []
    styles = {"water": {"fill": [0.55, 0.72, 0.88, 0.85], "stroke": None, "width_mm": 0.1, "closed": True},
              "roads": {"fill": None, "stroke": [1.0, 0.85, 0.35], "width_mm": 0.35, "closed": False}}
    for layer_name in ("water", "roads"):
        lyr = pm.GetLayerByName(layer_name)
        lyr.SetSpatialFilterRect(x0, y0, x1, y1)
        for f in lyr:
            g = f.GetGeometryRef()
            if g is None:
                continue
            g = g.Clone()
            g.Transform(ct)
            parts = [g.GetGeometryRef(i) for i in range(g.GetGeometryCount())] if g.GetGeometryCount() else [g]
            for part in parts:
                rings = [part.GetGeometryRef(i) for i in range(part.GetGeometryCount())] \
                    if part.GetGeometryType() in (ogr.wkbPolygon, ogr.wkbPolygon25D) else [part]
                for ring in rings:
                    pts = [[round(ring.GetX(i), 2), round(ring.GetY(i), 2)] for i in range(ring.GetPointCount())]
                    if len(pts) >= 2:
                        paths.append({"coords": pts, **styles[layer_name]})
    places = pm.GetLayerByName("places")
    places.SetSpatialFilterRect(x0, y0, x1, y1)
    for f in places:
        name = f.GetField("name")
        if not name:
            continue
        g = f.GetGeometryRef().Clone()
        g.Transform(ct)
        labels.append({"text": name, "x": g.GetX(), "y": g.GetY(), "size_pt": 8})
    labels = labels[:25]
    scene = {
        "page": {"width_mm": A3[0], "height_mm": A3[1], "background": [1, 1, 1]},
        "map_frame": {"x_mm": 10, "y_mm": 22, "w_mm": 400, "h_mm": 262},
        "extent": {"crs": "EPSG:32632", "minx": ext[0], "miny": ext[1], "maxx": ext[2], "maxy": ext[3]},
        "raster": {"png": "raster.png", "bounds": [minx, miny, maxx, maxy]},
        "paths": paths,
        "labels": labels,
        "title": {"text": "Firenze — Solvor Phase 0 print proof (Sentinel‑2, 13 June 2025)", "x_mm": 10,
                  "y_mm": 15, "size_pt": 16},
        "attribution": {"text": "© OpenStreetMap contributors, Protomaps · Contains modified Copernicus Sentinel "
                                "data 2025", "x_mm": 10, "y_mm": 291, "size_pt": 7},
        "north_arrow": {"x_mm": 395, "y_mm": 40, "size_mm": 14, "bearing_deg": 0},
    }
    path = OUT / "scene.json"
    path.write_text(json.dumps(scene))
    return path


def render(scene: Path, mode: str, exe: Path, env: dict) -> dict:
    font = FIX / "small/fonts/NotoSans-Regular.ttf"
    t0 = time.time()
    r = subprocess.run([str(exe), str(scene), str(font), str(OUT), mode], capture_output=True, text=True, env=env)
    if r.returncode != 0:
        raise RuntimeError(f"{mode} failed: {r.stderr}")
    res = json.loads(r.stdout.strip().splitlines()[-1])
    res["process_wall_seconds"] = round(time.time() - t0, 2)
    return res


def validate_pdf(path: Path) -> dict:
    from pypdf import PdfReader

    rd = PdfReader(str(path))
    page = rd.pages[0]
    box = [float(v) for v in page.mediabox]
    fonts, embedded = [], []
    res = page["/Resources"]
    for _, ref in (res.get("/Font") or {}).items():
        fobj = ref.get_object()
        fonts.append(str(fobj.get("/BaseFont")))
        desc = fobj.get("/FontDescriptor") or (
            fobj["/DescendantFonts"][0].get_object().get("/FontDescriptor") if "/DescendantFonts" in fobj else None)
        if desc is not None:
            d = desc.get_object()
            embedded.append(any(k in d for k in ("/FontFile", "/FontFile2", "/FontFile3")))
    content = page.get_contents().get_data().decode("latin-1")
    xobjects = res.get("/XObject") or {}
    images = sum(1 for _, x in xobjects.items() if x.get_object().get("/Subtype") == "/Image")
    # Cairo may wrap the raster in a form XObject; count images one level down too
    for _, x in xobjects.items():
        xo = x.get_object()
        if xo.get("/Subtype") == "/Form":
            sub = (xo.get("/Resources") or {}).get("/XObject") or {}
            images += sum(1 for _, y in sub.items() if y.get_object().get("/Subtype") == "/Image")
    text = page.extract_text() or ""
    ops = {"lineto": content.count(" l\n") + content.count(" l "), "clip": content.count(" W n") + content.count("W\nn"),
           "fill": content.count(" f\n") + content.count(" f "), "stroke": content.count(" S\n") + content.count(" S ")}
    checks = {
        "a3_mediabox_points": abs(box[2] - box[0] - A3[0] / 25.4 * 72) < 0.5 and abs(box[3] - box[1] - A3[1] / 25.4 * 72) < 0.5,
        "font_embedded_subset": bool(embedded) and all(embedded) and any("NotoSans" in f for f in fonts),
        "vector_paths_present": ops["lineto"] > 1000 and ops["stroke"] > 10,
        "clip_present": ops["clip"] >= 1,
        "raster_image_embedded": images >= 1,
        "title_text_extractable": "Firenze" in text and "Solvor" in text,
    }
    return {"passed": all(checks.values()), "checks": checks, "fonts": fonts, "ops": ops, "images": images,
            "mediabox_pt": box, "reader": "pypdf (independent of Cairo)"}


def _svg_mm(v: str) -> float | None:
    for unit, k in (("mm", 1.0), ("pt", 25.4 / 72), ("in", 25.4), ("cm", 10.0)):
        if v.endswith(unit):
            return float(v[: -len(unit)]) * k
    return None


def validate_svg(path: Path) -> dict:
    tree = ET.parse(path)
    root = tree.getroot()
    ns = "{http://www.w3.org/2000/svg}"
    allel = list(root.iter())
    count = lambda tag: sum(1 for e in allel if e.tag == ns + tag)  # noqa: E731
    glyph_symbols = sum(1 for e in allel if e.tag == ns + "symbol" or (e.tag == ns + "g" and "glyph" in (e.get("id") or "")))
    checks = {
        # The physical size (any unit) must be the A3 page; checking only the "mm" suffix once let
        # point values labelled as millimetres through (a page 2.83 times too large).
        "size_in_mm": _svg_mm(root.get("width", "")) is not None and abs(_svg_mm(root.get("width", "")) - A3[0]) < 0.01
        and _svg_mm(root.get("height", "")) is not None and abs(_svg_mm(root.get("height", "")) - A3[1]) < 0.01,
        "vector_paths_present": count("path") > 100,
        "clip_path_present": count("clipPath") >= 1,
        "raster_image_embedded": count("image") >= 1,
        "text_as_glyph_outlines": glyph_symbols > 10 or count("use") > 10,
    }
    return {"passed": all(checks.values()), "checks": checks, "width": root.get("width"), "height": root.get("height"),
            "paths": count("path"), "images": count("image"), "glyph_defs": glyph_symbols,
            "reader": "Python xml.etree (independent of Cairo)"}


def validate_raster(path: Path, expect: tuple[int, int], dpi: int, frame_mm: dict) -> dict:
    ds = gdal.Open(str(path))
    w, h = ds.RasterXSize, ds.RasterYSize
    px_mm = dpi / 25.4
    def px(xmm, ymm):  # noqa: E306
        x, y = int(xmm * px_mm), int(ymm * px_mm)
        return [int(ds.GetRasterBand(b).ReadAsArray(x, y, 1, 1)[0, 0]) for b in (1, 2, 3)]
    outside_frame = px(frame_mm["x_mm"] - 3, frame_mm["y_mm"] + frame_mm["h_mm"] / 2)
    inside_raster = px(frame_mm["x_mm"] + frame_mm["w_mm"] / 2, frame_mm["y_mm"] + frame_mm["h_mm"] / 2)
    md = ds.GetMetadata()
    checks = {
        "dimensions": (w, h) == expect,
        "background_outside_frame_white": outside_frame == [255, 255, 255],
        "raster_drawn_inside_frame": inside_raster != [255, 255, 255],
    }
    return {"passed": all(checks.values()), "checks": checks, "size": [w, h], "driver": ds.GetDriver().ShortName,
            "metadata": {k: v for k, v in md.items() if "RESOLUTION" in k}, "sample_inside": inside_raster,
            "reader": "GDAL PNG/JPEG driver"}


def main() -> int:
    env = native_env()
    exe = ROOT / "target" / "release" / ("solvor-print-proof.exe" if sys.platform == "win32" else "solvor-print-proof")
    subprocess.run([sys.executable, str(ROOT / "scripts" / "solvor.py"), "cargo", "build", "--release", "-q",
                    "-p", "solvor-print-export"], check=True, env=env)
    scene = build_scene()
    sc = json.loads(scene.read_text())
    runs = {m: render(scene, m, exe, env) for m in ("vector", "a3", "a3-jpeg", "large")}
    a3_px = (round(A3[0] / 25.4 * 300), round(A3[1] / 25.4 * 300))
    large_dpi = int(runs["large"]["result"]["dpi"])
    large_px = (runs["large"]["result"]["png"]["width"], runs["large"]["result"]["png"]["height"])
    val = {
        "pdf": validate_pdf(OUT / "proof.pdf"),
        "svg": validate_svg(OUT / "proof.svg"),
        "png_a3_300dpi": validate_raster(OUT / "a3-300dpi.png", a3_px, 300, sc["map_frame"]),
        "jpeg_a3_300dpi": validate_raster(OUT / "a3-300dpi.jpg", a3_px, 300, sc["map_frame"]),
        "png_large": validate_raster(OUT / "large.png", large_px, large_dpi, sc["map_frame"]),
    }
    mib = 1048576
    memory = {}
    for m, r in runs.items():
        peak = r["memory_after_render"]["peak_resident_bytes"] / mib
        before = r["memory_before_render"]["peak_resident_bytes"] / mib
        memory[m] = {"peak_resident_mib": round(peak, 1), "before_render_mib": round(before, 1),
                     "render_increase_mib": round(peak - before, 1)}
    full_buffer_mib = {"a3": round(a3_px[0] * a3_px[1] * 4 / mib, 1),
                       "large": round(large_px[0] * large_px[1] * 4 / mib, 1)}
    # Compare what rendering adds, not the absolute peak: the process baseline (loaded GDAL/Cairo
    # libraries) differs per OS. On Linux it is ~134 MiB, which is more than one A3 frame buffer.
    banded = (memory["large"]["render_increase_mib"] < full_buffer_mib["large"] / 4
              and memory["a3-jpeg"]["render_increase_mib"] < full_buffer_mib["a3"])
    evidence = {
        "generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "scene": {"paths": len(sc["paths"]), "labels": len(sc["labels"]), "page_mm": A3},
        "renders": runs, "validation": val, "memory": memory, "full_frame_buffer_mib": full_buffer_mib,
        "banded_memory_bounded": banded,
        "passed": all(v["passed"] for v in val.values()) and banded,
    }
    write_json(EVIDENCE, evidence)
    for k, v in val.items():
        print(("PASS " if v["passed"] else "FAIL ") + k, v["checks"])
    print("memory", memory, "full-frame buffers", full_buffer_mib, "banded:", banded)
    return 0 if evidence["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
