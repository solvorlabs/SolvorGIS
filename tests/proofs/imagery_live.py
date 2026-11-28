"""Live canary for the imagery services (scheduled in live-smoke, never on every merge).

    pixi run python tests/proofs/imagery_live.py [--out FILE]

Checks that the real services still answer the way the adapters expect:
- CDSE STAC: item search with a CQL2 `eo:cloud_cover` filter (every item within the limit);
- Earth Search STAC: a fixture scene item still links its COG assets over HTTPS;
- NOAA NCEI daily-summaries: values as stored (tenths) with attributes and station position;
- Open-Meteo forecast and ERA5 archive: hourly arrays with units.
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

UA = {"User-Agent": "SolvorLiveSmoke/0.1"}


def check(name: str, fn) -> dict:
    t0 = time.time()
    try:
        detail = fn()
        return {"name": name, "ok": True, "seconds": round(time.time() - t0, 2), **detail}
    except Exception as e:  # noqa: BLE001 - a canary reports every failure
        return {"name": name, "ok": False, "seconds": round(time.time() - t0, 2), "error": f"{type(e).__name__}: {e}"[:500]}


def cdse() -> dict:
    body = {"collections": ["sentinel-2-l2a"], "bbox": [11.235, 43.76, 11.27, 43.78], "datetime": "2025-06-01T00:00:00Z/2025-09-30T23:59:59Z",
            "limit": 20, "filter-lang": "cql2-json", "filter": {"op": "<=", "args": [{"property": "eo:cloud_cover"}, 10]}}
    r = requests.post("https://stac.dataspace.copernicus.eu/v1/search", json=body, headers=UA, timeout=60)
    r.raise_for_status()
    items = r.json()["features"]
    assert items, "no items"
    assert all(i["properties"]["eo:cloud_cover"] <= 10 for i in items), "the cloud filter was not applied"
    hrefs = [a["href"] for a in items[0]["assets"].values()]
    return {"items": len(items), "assetSchemes": sorted({h.split(":")[0] for h in hrefs})}


def earth_search() -> dict:
    r = requests.get("https://earth-search.aws.element84.com/v1/collections/sentinel-2-c1-l2a/items/S2A_T32TPP_20250822T101635_L2A", headers=UA, timeout=60)
    r.raise_for_status()
    a = r.json()["assets"]
    href = a["scl"]["href"]
    h = requests.get(href, headers={**UA, "Range": "bytes=0-15"}, timeout=60)
    assert h.status_code == 206, f"range read answered {h.status_code}"
    return {"scl": href}


def ncei() -> dict:
    r = requests.get("https://www.ncei.noaa.gov/access/services/data/v1", params={
        "dataset": "daily-summaries", "stations": "NLM00006260", "startDate": "2025-06-01", "endDate": "2025-06-01",
        "dataTypes": "TMAX", "includeAttributes": "true", "includeStationLocation": "1", "format": "json"}, headers=UA, timeout=90)
    r.raise_for_status()
    rec = r.json()[0]
    assert int(rec["TMAX"]) == 198, rec  # tenths of °C, as in the GHCN fixture
    assert "TMAX_ATTRIBUTES" in rec and "LATITUDE" in rec
    return {"tmaxTenths": int(rec["TMAX"])}


def open_meteo(url: str, params: dict) -> dict:
    r = requests.get(url, params={"latitude": 52.01, "longitude": 4.36, "hourly": "temperature_2m,precipitation", "timezone": "GMT", **params}, headers=UA, timeout=60)
    r.raise_for_status()
    v = r.json()
    assert v["hourly_units"]["temperature_2m"] == "°C"
    assert len(v["hourly"]["time"]) == len(v["hourly"]["temperature_2m"]) > 0
    return {"hours": len(v["hourly"]["time"])}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(ROOT / "tests" / "proof-output" / "imagery-live.json"))
    a = ap.parse_args()
    results = [
        check("cdse-stac-cloud-filter", cdse),
        check("earth-search-cog-assets", earth_search),
        check("ncei-daily-summaries", ncei),
        check("open-meteo-forecast", lambda: open_meteo("https://api.open-meteo.com/v1/forecast", {"forecast_days": 1})),
        check("open-meteo-era5-archive", lambda: open_meteo("https://archive-api.open-meteo.com/v1/archive", {"start_date": "2025-06-01", "end_date": "2025-06-01"})),
    ]
    write_json(Path(a.out), {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "results": results})
    print(json.dumps(results, indent=1))
    return 0 if all(r["ok"] for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
