"""GRASS disk-backed watershed job (runs *inside* a GRASS session).

Invoked by workers/hydrology/run_watershed.py as:
    grass --tmp-project EPSG:<code> --exec python watershed_job.py <job.json>

job.json: {"dem": path, "out_dir": path, "threshold": int, "memory_mb": int,
           "resolution": float|null, "outlet": [x, y]|null}
Writes direction/accumulation/basin GeoTIFFs, streams GPKG and a job record.
"""

import json
import sys
import time
from pathlib import Path

import grass.script as gs


def main() -> None:
    job = json.loads(Path(sys.argv[1]).read_text())
    out = Path(job["out_dir"])
    out.mkdir(parents=True, exist_ok=True)
    t0 = time.time()
    if job.get("resolution"):
        gs.run_command("r.import", input=job["dem"], output="dem", resample="bilinear", extent="input",
                       resolution="value", resolution_value=job["resolution"], overwrite=True, quiet=True)
    else:
        gs.run_command("r.in.gdal", input=job["dem"], output="dem", overwrite=True, quiet=True)
    gs.run_command("g.region", raster="dem")
    region = gs.region()
    t_import = time.time() - t0

    t1 = time.time()
    # -s: single flow direction (D8); -m: disk swap (segmented) mode bounded by `memory`.
    gs.run_command("r.watershed", flags="sm", elevation="dem", drainage="dir", accumulation="acc",
                   basin="basin", stream="stream", threshold=job["threshold"], memory=job["memory_mb"],
                   overwrite=True, quiet=True)
    t_watershed = time.time() - t1
    if job.get("outlet"):
        x, y = job["outlet"]
        gs.run_command("r.water.outlet", input="dir", output="outlet_basin", coordinates=f"{x},{y}",
                       overwrite=True, quiet=True)
    gs.run_command("r.thin", input="stream", output="stream_thin", overwrite=True, quiet=True)
    # -t: no attribute table (the conda-forge Windows build ships no SQLite DBMI driver;
    # stream geometry is all the job needs).
    gs.run_command("r.to.vect", input="stream_thin", output="streams", type="line", flags="t",
                   overwrite=True, quiet=True)
    for name in ["dir", "acc", "basin", "stream"] + (["outlet_basin"] if job.get("outlet") else []):
        gs.run_command("r.out.gdal", input=name, output=str(out / f"{name}.tif"), format="GTiff",
                       createopt="COMPRESS=DEFLATE", flags="c", overwrite=True, quiet=True)
    gs.run_command("v.out.ogr", input="streams", output=str(out / "streams.gpkg"), format="GPKG",
                   flags="c", overwrite=True, quiet=True)
    record = {
        "grass_version": gs.version().get("version"),
        "flow_algorithm": "r.watershed -s (single flow direction, D8) with A* least-cost search",
        "mode": "r.watershed -m disk swap (segment library)",
        "memory_mb": job["memory_mb"],
        "threshold_cells": job["threshold"],
        "edge_assumption": "cells draining off the region get negative drainage/accumulation (r.watershed)",
        "region": {k: region[k] for k in ("rows", "cols", "nsres", "ewres", "n", "s", "e", "w")},
        "seconds": {"import": round(t_import, 2), "watershed": round(t_watershed, 2),
                    "total": round(time.time() - t0, 2)},
    }
    (out / "job-record.json").write_text(json.dumps(record, indent=2))


if __name__ == "__main__":
    main()
