"""Run the GRASS watershed job from a hydrology pack and validate it.

    pixi run python workers/hydrology/run_watershed.py [--grass PATH_TO_grass(.bat)] [--pack-test]

--grass       use a specific GRASS launcher (e.g. one unpacked from the tool pack)
--pack-test   build the hydrology tool pack with pixi-pack, unpack it into a fresh
              directory and run both jobs from it with a sanitized PATH (no pixi/conda),
              proving no pre-existing GRASS install is needed.
Writes docs/evidence/phase0/hydrology-proof.json.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import BUILD_ROOT, ROOT, write_json  # noqa: E402

HERE = Path(__file__).resolve().parent
FIX = ROOT / "fixtures"
EVIDENCE = ROOT / "docs" / "evidence" / "phase0" / "hydrology-proof.json"


def manifest_expected(rel: str) -> dict:
    m = json.loads((FIX / "manifest.json").read_text())
    return next(f for f in m["fixtures"] if f["path"] == rel)["expected"]


def grass_launcher(prefix: Path) -> Path:
    cand = prefix / "Library" / "bin" / "grass.bat" if sys.platform == "win32" else prefix / "bin" / "grass"
    if not cand.exists():
        raise SystemExit(f"GRASS launcher not found at {cand}")
    return cand


def run_job(grass: Path, epsg: str, job: dict, workdir: Path, env: dict | None) -> dict:
    workdir.mkdir(parents=True, exist_ok=True)
    jp = workdir / "job.json"
    jp.write_text(json.dumps(job))
    t0 = time.time()
    cmd = [str(grass), "--tmp-project", epsg, "--exec", "python", str(HERE / "watershed_job.py"), str(jp)]
    r = subprocess.run(cmd, env=env, capture_output=True, text=True, cwd=workdir)
    wall = time.time() - t0
    if r.returncode != 0:
        raise RuntimeError(f"GRASS job failed ({r.returncode}):\n{r.stdout[-2000:]}\n{r.stderr[-4000:]}")
    rec = json.loads((Path(job["out_dir"]) / "job-record.json").read_text())
    rec["wall_seconds"] = round(wall, 2)
    return rec


def validate_synthetic(out: Path) -> dict:
    from osgeo import gdal, ogr

    gdal.UseExceptions()
    exp = manifest_expected("small/raster/synthetic_valley_dem.tif")
    k = exp["aoi_offset_cells"]
    n = exp["aoi_size"][0]
    aoi = (slice(k, k + n), slice(k, k + n))
    d = gdal.Open(str(out / "dir.tif")).ReadAsArray()[aoi]
    a = gdal.Open(str(out / "acc.tif")).ReadAsArray()[aoi]
    ob = gdal.Open(str(out / "outlet_basin.tif")).ReadAsArray()[aoi]
    checks = {}
    checks["d8_west_of_floor_flow_E"] = bool((abs(d[:, :10]) == exp["d8_codes"]["west_of_floor"]).all())
    checks["d8_east_of_floor_flow_W"] = bool((abs(d[:, 11:]) == exp["d8_codes"]["east_of_floor"]).all())
    checks["d8_floor_flows_S"] = bool((abs(d[:, 10]) == exp["d8_codes"]["floor"]).all())
    acc_floor = [int(abs(a[r, 10])) for r in range(n)]
    checks["upstream_count_floor"] = acc_floor == [21 * (r + 1) for r in range(n)]
    checks["upstream_count_outlet"] = int(abs(a[20, 10])) == exp["accumulation_outlet"]
    basin_cells = int((ob > 0).sum())
    checks["basin_cells_at_outlet"] = basin_cells == exp["basin_cells_at_outlet"]
    checks["basin_area_m2"] = basin_cells * 100.0 == exp["basin_area_m2"]
    ds = ogr.Open(str(out / "streams.gpkg"))
    lyr = ds.GetLayer(0)
    xs, length = [], 0.0
    for f in lyr:
        g = f.GetGeometryRef()
        length += g.Length()
        for i in range(g.GetPointCount()):
            xs.append(g.GetX(i))
    lo, hi = exp["stream_length_m_range"]
    checks["stream_on_valley_floor"] = bool(xs) and all(abs(x - exp["stream_x"]) < 1e-6 for x in xs)
    checks["stream_length_m"] = lo <= length <= hi
    # r.watershed marks cells whose upstream area may extend beyond the region (here: anything
    # fed by the buffer ring) with negative accumulation; Solvor reports this as "clipped
    # upstream area" instead of hiding it.
    return {"passed": all(checks.values()), "checks": checks, "stream_length_m": round(length, 2),
            "accumulation_floor": acc_floor, "basin_cells": basin_cells,
            "aoi_cells_flagged_clipped_upstream": int((a < 0).sum())}


def validate_real(out: Path, record: dict) -> dict:
    import numpy as np
    from osgeo import gdal

    gdal.UseExceptions()
    acc_ds = gdal.Open(str(out / "acc.tif"))
    acc = acc_ds.ReadAsArray().astype("float64")
    nd = acc_ds.GetRasterBand(1).GetNoDataValue()
    valid = np.isfinite(acc) & ((acc != nd) if nd is not None else True)
    basin_ds = gdal.Open(str(out / "basin.tif"))
    basin = basin_ds.ReadAsArray().astype("float64")
    bnd = basin_ds.GetRasterBand(1).GetNoDataValue()
    in_basin = np.isfinite(basin) & (basin > 0) & ((basin != bnd) if bnd is not None else True)
    n_valid = int(valid.sum())
    max_acc = float(np.abs(acc[valid]).max())
    # Conservation: no cell can collect more upstream cells than exist in the region,
    # and every basin cell is a valid DEM cell.
    return {
        "passed": bool(max_acc <= n_valid and (in_basin & ~valid).sum() == 0 and in_basin.sum() > 0),
        "valid_cells": n_valid,
        "cells_in_basins": int(in_basin.sum()),
        "basins": int(len(np.unique(basin[in_basin]))),
        "max_upstream_cells": int(max_acc),
        "max_upstream_area_km2": round(max_acc * record["region"]["nsres"] * record["region"]["ewres"] / 1e6, 3),
        "cells_with_offmap_contribution": int((acc[valid] < 0).sum()),
    }


def jobs(scratch: Path) -> list[tuple[str, str, dict]]:
    syn = FIX / "small/raster/synthetic_valley_dem.tif"
    real = FIX / "small/raster/dem_firenze_fiesole.tif"
    return [
        ("synthetic_valley", "EPSG:32632", {"dem": str(syn), "out_dir": str(scratch / "synthetic"),
                                           "threshold": 30, "memory_mb": 50, "outlet": [600105.0, 4850005.0]}),
        ("fiesole_copernicus_30m", "EPSG:32632", {"dem": str(real), "out_dir": str(scratch / "fiesole"),
                                                  "threshold": 200, "memory_mb": 50, "resolution": 30.0}),
    ]


def run_all(grass: Path, env: dict | None, scratch: Path) -> dict:
    results = {}
    for name, epsg, job in jobs(scratch):
        rec = run_job(grass, epsg, job, scratch / f"work-{name}", env)
        out = Path(job["out_dir"])
        val = validate_synthetic(out) if name == "synthetic_valley" else validate_real(out, rec)
        results[name] = {"record": rec, "validation": val}
    return results


def sanitized_env(prefix: Path) -> dict:
    """PATH with only the unpacked tool pack and Windows system directories."""
    sysroot = os.environ.get("SystemRoot", r"C:\Windows")
    keep = {k: v for k, v in os.environ.items()
            if k.upper() in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "HOMEDRIVE", "HOMEPATH",
                             "LOCALAPPDATA", "APPDATA", "COMSPEC", "PATHEXT", "NUMBER_OF_PROCESSORS",
                             "PROCESSOR_ARCHITECTURE", "OS", "USERNAME", "COMPUTERNAME")}
    lib = prefix / "Library"
    keep["PATH"] = os.pathsep.join([str(lib / "bin"), str(prefix), str(prefix / "Scripts"),
                                    str(Path(sysroot) / "System32"), sysroot])
    return keep


def pack_test(scratch: Path) -> dict:
    """Build the hydrology tool pack as a self-extracting installer and run the jobs from a
    fresh unpack with a sanitized PATH (no pixi, conda or GRASS on the machine's PATH)."""
    pixi = shutil.which("pixi") or str(Path.home() / ".pixi" / "bin" / "pixi.exe")
    pack_dir = BUILD_ROOT / "packs"
    pack_dir.mkdir(parents=True, exist_ok=True)
    installer = pack_dir / "solvor-hydrology-win-64.ps1"
    if not installer.exists():
        subprocess.run([pixi, "run", "-e", "pack", "pixi-pack", "--environment", "hydrology", "--platform",
                        "win-64", "--create-executable", "--output-file", str(installer.with_suffix(".exe")),
                        str(ROOT / "pixi.toml")], check=True, cwd=ROOT)
    unpack_root = Path(tempfile.mkdtemp(prefix="solvor-hydro-unpack-"))
    t1 = time.time()
    clean = sanitized_env(unpack_root / "env")
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(installer),
                    "--output-directory", str(unpack_root), "--quiet"], check=True, env=clean)
    unpack_seconds = time.time() - t1
    prefix = unpack_root / "env"
    env = sanitized_env(prefix)
    which = shutil.which("grass", path=env["PATH"])
    results = run_all(grass_launcher(prefix), env, scratch / "from-pack")
    size = sum(p.stat().st_size for p in prefix.rglob("*") if p.is_file())
    shutil.rmtree(unpack_root, ignore_errors=True)
    return {"installer": installer.name, "installer_bytes": installer.stat().st_size,
            "installer_format": "pixi-pack self-extracting PowerShell script (base64 tar + pixi-unpack)",
            "unpack_seconds": round(unpack_seconds, 1), "installed_bytes": size,
            "unpacked_to": "fresh temporary directory", "path_used": "pack bin + Windows system dirs only",
            "grass_resolved_from_pack": bool(which) and str(prefix).lower() in which.lower(),
            "results": results}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--grass", type=Path)
    ap.add_argument("--pack-test", action="store_true")
    args = ap.parse_args()
    scratch = Path(tempfile.mkdtemp(prefix="solvor-hydro-"))
    evidence: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}
    grass = args.grass or grass_launcher(ROOT / ".pixi" / "envs" / "hydrology")
    evidence["dev_environment"] = run_all(grass, None, scratch / "dev")
    if args.pack_test:
        evidence["tool_pack"] = pack_test(scratch)
    shutil.rmtree(scratch, ignore_errors=True)
    passed = all(r["validation"]["passed"] for r in evidence["dev_environment"].values())
    if "tool_pack" in evidence:
        passed = passed and all(r["validation"]["passed"] for r in evidence["tool_pack"]["results"].values())
    evidence["passed"] = passed
    write_json(EVIDENCE, evidence)
    print(json.dumps({k: ({n: r["validation"] for n, r in v.items()} if k == "dev_environment" else v)
                      for k, v in evidence.items() if k != "tool_pack"}, indent=1)[:4000])
    if "tool_pack" in evidence:
        tp = evidence["tool_pack"]
        print("tool pack:", {k: v for k, v in tp.items() if k != "results"},
              {n: r["validation"]["passed"] for n, r in tp["results"].items()})
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
