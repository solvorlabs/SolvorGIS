"""Build Valhalla graph tiles on Linux (pinned container) from pinned OSM fixtures.

    pixi run python pipelines/public-data/build_graphs.py            # the routing oracle graphs
    pixi run python pipelines/public-data/build_graphs.py --region   # the data set's region graph

`--region` cuts the pinned regional extract to the data set bounds plus the routing boundary
buffer (dataset.pin.json `routing.bufferM`) exactly as build_dataset.py does, and builds
.build/graphs/region-<id>/ with `graph-input.json` recording the OSM data digest of that cut.
build_dataset.py reuses this graph when the digests match (Windows CI runners cannot run the
Linux container) and otherwise runs the container itself.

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
        "input": str(src.relative_to(ROOT)) if src.is_relative_to(ROOT) else src.name,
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


def routing_bbox(pin: dict) -> list[float]:
    """Data set bounds grown by the routing boundary buffer (metres → degrees at the centre)."""
    import math

    w, s_, e, n = pin["bbox"]
    buf = float(pin.get("routing", {}).get("bufferM", 0))
    lat = math.radians((s_ + n) / 2)
    dlat = buf / 110_574.0
    dlon = buf / (111_320.0 * math.cos(lat))
    return [round(w - dlon, 6), round(s_ - dlat, 6), round(e + dlon, 6), round(n + dlat, 6)]


def region_clip(pin: dict, src: Path, out: Path) -> Path:
    """The buffered regional cut used for the routing graph (complete ways, no relations needed
    beyond turn restrictions, which osmium keeps with -s complete_ways)."""
    w, s_, e, n = routing_bbox(pin)
    subprocess.run(["osmium", "extract", "--overwrite", "-s", "complete_ways", "-b", f"{w},{s_},{e},{n}",
                    "-o", str(out), str(src)], check=True)
    return out


def build_region(pin: dict, src: Path) -> dict:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from build_dataset import osm_data_sha256  # noqa: E402

    tmp = OUT / f"region-{pin['id']}-input"
    tmp.mkdir(parents=True, exist_ok=True)
    clip = region_clip(pin, src, tmp / f"{pin['id']}-routing.osm.pbf")
    result = build(f"region-{pin['id']}", clip)
    result["osm_data_sha256"] = osm_data_sha256(clip)
    result["routing_bbox"] = routing_bbox(pin)
    write_json(OUT / f"region-{pin['id']}" / "graph-input.json", result)
    shutil.rmtree(tmp, ignore_errors=True)
    return result


def main() -> None:
    if "--region" in sys.argv:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from build_dataset import DOWNLOADS, PIN as DPIN, fetch  # noqa: E402

        src = fetch(DPIN["osm"]["url"], DOWNLOADS / DPIN["osm"]["file"])
        print(json.dumps(build_region(DPIN, src), indent=1))
        return
    results = [build(n, p) for n, p in INPUTS.items()]
    write_json(OUT / "graphs-manifest.json", {"graphs": results})
    write_json(ROOT / ".build" / "evidence" / "proofs" / "graph-build.json", {"graphs": results})
    print(json.dumps(results, indent=1))


if __name__ == "__main__":
    main()
