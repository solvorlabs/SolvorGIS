"""Live public-source canary: HTTP Range and browser CORS behaviour of pinned sources.

    pixi run python tests/proofs/source_probes.py [--out FILE]

Runs on a schedule in CI (.github/workflows/live-smoke.yml), never on every merge. The
result drives the delivery path per source (rust/public-data DeliveryPath):
direct range read in the webview, native range read (no CORS), or pipeline derivative.
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

import requests

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import ROOT, write_json  # noqa: E402

ORIGIN = "http://tauri.localhost"


def sources() -> dict[str, str]:
    large = json.loads((ROOT / "fixtures/large/manifest.json").read_text())["fixtures"]
    small = json.loads((ROOT / "fixtures/manifest.json").read_text())["fixtures"]
    out = {Path(f["path"]).name: f["sourceUrl"] for f in large}
    for f in small:
        if f.get("sourceUrl", "").startswith("https://") and f["kind"].startswith("raster-optical-tci"):
            out[Path(f["path"]).name] = f["sourceUrl"]
    out["earth-search-stac"] = "https://earth-search.aws.element84.com/v1/collections/sentinel-2-c1-l2a"
    return out


def probe(name: str, url: str) -> dict:
    t0 = time.time()
    try:
        r = requests.get(url, headers={"Range": "bytes=0-1023", "Origin": ORIGIN,
                                       "User-Agent": "SolvorSourceProbe/0.1"}, timeout=30, stream=True)
        r.close()
        acao = r.headers.get("Access-Control-Allow-Origin")
        res = {"status": r.status_code, "supports_range": r.status_code == 206,
               "content_range": r.headers.get("Content-Range"),
               "cors_allows_any_origin": acao in ("*", ORIGIN), "access_control_allow_origin": acao,
               "etag": r.headers.get("ETag") is not None,
               "ms": round((time.time() - t0) * 1000, 1)}
        if res["supports_range"] and res["cors_allows_any_origin"]:
            res["delivery_path"] = "direct_range"
        elif res["supports_range"]:
            res["delivery_path"] = "native_range_only"
        else:
            res["delivery_path"] = "pipeline_derivative"
        return res
    except requests.RequestException as e:
        return {"error": str(e), "ms": round((time.time() - t0) * 1000, 1)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=Path, default=ROOT / ".build/evidence/proofs/source-probes.json")
    args = ap.parse_args()
    results = {n: {"url": u, **probe(n, u)} for n, u in sources().items()}
    write_json(args.out, {"probed": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "origin": ORIGIN, "sources": results})
    for n, r in results.items():
        print(f"{n:<55} {r.get('status', 'ERR')} range={r.get('supports_range')} "
              f"cors={r.get('cors_allows_any_origin')} -> {r.get('delivery_path', r.get('error'))}")
    return 0 if all("error" not in r for r in results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
