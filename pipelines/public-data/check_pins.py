"""Live canary: every pinned upstream input of the Phase 1 data set is still served.

    pixi run python pipelines/public-data/check_pins.py

Each input is checked with a 1-byte range request; nothing is downloaded. The full
re-download with digest comparison happens only when the data set is rebuilt
(`pixi run dataset`). It refuses files whose sha256 no longer matches the pin.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import requests

PIN = json.loads((Path(__file__).resolve().parent / "dataset.pin.json").read_text(encoding="utf-8"))


def urls() -> list[str]:
    out = [PIN["osm"]["url"], PIN["sentinel2"]["stacItem"], *PIN["dem"]["tiles"]]
    ne = PIN["naturalEarth"]
    out += [f"{ne['base']}/{rel}" for rel in ne["layers"].values()]
    g = PIN["glyphs"]
    font = g["fonts"][0].replace(" ", "%20")
    out.append(f"{g['repository']}/{g['commit']}/fonts/{font}/{g['ranges'][0]}.pbf")
    # Phase 6: WorldPop population inputs.
    for fields in PIN.get("worldpop", {}).get("years", {}).values():
        for spec in fields.values():
            out.extend(u for u in spec["sum"] if u not in out)
    return out


def main() -> int:
    failures = 0
    for u in urls():
        try:
            r = requests.get(u, headers={"Range": "bytes=0-0"}, timeout=60, stream=True)
            ok = r.status_code in (200, 206)
            r.close()
        except requests.RequestException as e:
            ok, r = False, e
        print(f"{'ok  ' if ok else 'FAIL'} {getattr(r, 'status_code', r)} {u}", flush=True)
        failures += not ok
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
