"""Build Valhalla graph tiles on Linux (pinned container) from pinned OSM fixtures.

    pixi run python pipelines/public-data/build_graphs.py

For each input (synthetic oracle network, Delft extract) this runs the pinned
ghcr.io/valhalla/valhalla image to produce a tile directory and a single-file tile
extract (tar). Outputs go to .build/graphs/<name>/ with a manifest of digests; the
desktop routing worker on every OS loads the same extract.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import ROOT, sha256_file, write_json  # noqa: E402

PIN = json.loads((ROOT / "workers" / "routing" / "valhalla.pin.json").read_text())
OUT = ROOT / ".build" / "graphs"
INPUTS = {
    "synthetic": ROOT / "fixtures/small/osm/synthetic-restrictions.osm",
    "delft": ROOT / "fixtures/small/osm/delft.osm.pbf",
}


def docker(args: list[str], mount: Path) -> str:
    cmd = ["docker", "run", "--rm", "-v", f"{mount}:/data", "-w", "/data", PIN["graph_builder_image"], *args]
    print("+", " ".join(cmd), flush=True)
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


def build(name: str, src: Path) -> dict:
    work = OUT / name
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    shutil.copy2(src, work / src.name)
    t0 = time.time()
    cfg = docker(["valhalla_build_config", "--mjolnir-tile-dir", "/data/tiles",
                  "--mjolnir-tile-extract", "/data/tiles.tar", "--mjolnir-timezone", "/data/tz.sqlite",
                  "--mjolnir-admin", "/data/admins.sqlite", "--mjolnir-concurrency", "4"], work)
    (work / "valhalla.json").write_text(cfg)
    docker(["valhalla_build_tiles", "-c", "/data/valhalla.json", f"/data/{src.name}"], work)
    docker(["valhalla_build_extract", "-c", "/data/valhalla.json", "-v", "--overwrite"], work)
    build_seconds = round(time.time() - t0, 1)
    version = docker(["valhalla_build_tiles", "--version"], work).strip()
    tiles = sorted((work / "tiles").rglob("*.gph"))
    extract = work / "tiles.tar"
    return {
        "name": name,
        "input": str(src.relative_to(ROOT)),
        "input_sha256": sha256_file(src),
        "builder_image": PIN["graph_builder_image"],
        "builder_version": version,
        "build_seconds": build_seconds,
        "tile_count": len(tiles),
        "tiles_bytes": sum(p.stat().st_size for p in tiles),
        "extract": str(extract.relative_to(ROOT)),
        "extract_bytes": extract.stat().st_size,
        "extract_sha256": sha256_file(extract),
    }


def main() -> None:
    results = [build(n, p) for n, p in INPUTS.items()]
    write_json(OUT / "graphs-manifest.json", {"graphs": results})
    write_json(ROOT / "docs" / "evidence" / "phase0" / "graph-build.json", {"graphs": results})
    print(json.dumps(results, indent=1))


if __name__ == "__main__":
    main()
