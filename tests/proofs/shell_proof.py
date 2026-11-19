"""Phase 0 step 3: desktop shell proof in the real platform webview.

    pixi run python tests/proofs/shell_proof.py [--build] [--runs N] [--exe PATH]

Online runs read the public PMTiles archive with webview byte ranges and the public
Sentinel-2 TCI / Copernicus DEM COGs with native GDAL byte ranges. Offline runs use the
identical PMTiles and DEM bytes (and TCI clips of the same scenes) from a verified local
pack, with the webview network blocked by WebView2 proxy/resolver switches and GDAL
network sources refused at the transport boundary.
Writes raw reports to tests/proof-output/shell/ and a summary to docs/evidence/phase0/shell-proof.json.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT, sha256_file, write_json  # noqa: E402

OUT = ROOT / "tests" / "proof-output" / "shell"
EVIDENCE = ROOT / "docs" / "evidence" / "phase0" / "shell-proof.json"
FIX = ROOT / "fixtures"


def fixture_entry(path: str) -> dict:
    m = json.loads((FIX / "manifest.json").read_text())
    return next(f for f in m["fixtures"] if f["path"] == path)


def large_entry(name: str) -> dict:
    m = json.loads((FIX / "large" / "manifest.json").read_text())
    return next(f for f in m["fixtures"] if f["path"] == f"large/data/{name}")


def write_inputs() -> dict[str, Path]:
    OUT.mkdir(parents=True, exist_ok=True)
    pack_files = {
        "firenze-pmtiles": FIX / "large/data/firenze.pmtiles",
        "dem-n43e011": FIX / "large/data/Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif",
        "s2-a-tci": FIX / "small/raster/s2_firenze_2025-06-13_tci.tif",
        "s2-b-tci": FIX / "small/raster/s2_firenze_2025-09-19_tci.tif",
    }
    pack = {"entries": [{"id": k, "path": str(v), "bytes": v.stat().st_size, "sha256": sha256_file(v)}
                        for k, v in pack_files.items()]}
    pack_path = OUT / "offline-pack.json"
    write_json(pack_path, pack)
    common = {"view": {"center": [11.2556, 43.7731], "zoom": 14},
              "terrainProbe": {"lngLat": [11.2650, 43.7629], "minM": 60, "maxM": 140},
              "traceSeconds": 6}
    online = {"mode": "online", **common,
              "pmtiles": large_entry("firenze.pmtiles")["sourceUrl"],
              "rasters": {
                  "s2_a": {"source": fixture_entry("small/raster/s2_firenze_2025-06-13_tci.tif")["sourceUrl"], "kind": "rgb"},
                  "s2_b": {"source": fixture_entry("small/raster/s2_firenze_2025-09-19_tci.tif")["sourceUrl"], "kind": "rgb"},
                  "dem": {"source": large_entry("Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif")["sourceUrl"], "kind": "dem"}}}
    offline = {"mode": "offline", **common, "pmtiles": "pack:firenze-pmtiles", "benchPackId": "dem-n43e011",
               "rasters": {"s2_a": {"source": "pack:s2-a-tci", "kind": "rgb"},
                           "s2_b": {"source": "pack:s2-b-tci", "kind": "rgb"},
                           "dem": {"source": "pack:dem-n43e011", "kind": "dem"}}}
    paths = {"pack": pack_path, "online": OUT / "online-scenario.json", "offline": OUT / "offline-scenario.json"}
    write_json(paths["online"], online)
    write_json(paths["offline"], offline)
    return paths


def build(env: dict) -> None:
    pnpm = shutil.which("pnpm", path=env["PATH"])
    subprocess.run([pnpm, "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], cwd=ROOT,
                   env=env, check=True)


def run_once(exe: Path, mode: str, inputs: dict[str, Path], idx: int, env: dict, timeout: int) -> dict:
    report = OUT / f"{mode}-run{idx}.json"
    report.unlink(missing_ok=True)
    args = [str(exe), "--proof", str(inputs[mode]), "--out", str(report), "--exit"]
    run_env = dict(env)
    if mode == "offline":
        args += ["--pack", str(inputs["pack"])]
        run_env["SOLVOR_FORCE_OFFLINE"] = "1"
        # OS-level stand-in for a firewall rule that needs no admin rights: route every
        # webview request to a dead proxy and fail all DNS except localhost.
        run_env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = (
            "--proxy-server=http://127.0.0.1:9 --proxy-bypass-list=<-loopback> "
            '--host-resolver-rules="MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE *.localhost"')
        run_env["GDAL_HTTP_PROXY"] = "127.0.0.1:9"
    t0 = time.time()
    proc = subprocess.Popen(args, env=run_env, cwd=ROOT)
    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        return {"mode": mode, "run": idx, "error": f"timed out after {timeout}s"}
    wall = time.time() - t0
    if not report.exists():
        return {"mode": mode, "run": idx, "error": f"no report (exit {proc.returncode})"}
    data = json.loads(report.read_text())
    data["harness"] = {"launchUnixMs": t0 * 1000, "wallSeconds": round(wall, 2), "exit": proc.returncode}
    report.write_text(json.dumps(data, indent=2))
    return data


def summarize(runs: list[dict]) -> dict:
    ok = [r for r in runs if "webview" in r]
    out: dict = {"runs": len(runs), "completed": len(ok),
                 "passed": sum(1 for r in ok if r["webview"].get("passed")),
                 "errors": [r.get("error") for r in runs if "error" in r]
                 + [f"run {r.get('run')}: {r['webview']['fatal']}" for r in ok if r["webview"].get("fatal")]}
    if not ok:
        return out

    def series(fn):
        def safe(r):
            try:
                return fn(r)
            except (KeyError, TypeError):  # a run that stopped early has no timings for later stages
                return None

        vals = [safe(r) for r in ok]
        vals = [v for v in vals if isinstance(v, (int, float))]
        return {"median": round(statistics.median(vals), 1), "max": round(max(vals), 1), "n": len(vals)} if vals else None

    w = lambda r: r["webview"]  # noqa: E731
    out["startup_ms_process_to_first_idle"] = series(
        lambda r: w(r)["timings"]["firstIdleSinceProcessStartMs"]
        + (r["startedUnixMs"] - r["harness"]["launchUnixMs"]))
    out["startup_ms_process_to_map_load"] = series(
        lambda r: w(r)["timings"]["mapLoadSinceProcessStartMs"] + (r["startedUnixMs"] - r["harness"]["launchUnixMs"]))
    for key in ("pan2d", "orbit3d", "split"):
        out[f"frames_{key}_p95_ms"] = series(lambda r, k=key: w(r)["frames"][k]["p95Ms"])
        out[f"frames_{key}_p50_ms"] = series(lambda r, k=key: w(r)["frames"][k]["p50Ms"])
        out[f"frames_{key}_max_ms"] = series(lambda r, k=key: w(r)["frames"][k]["maxMs"])
        out[f"longtasks_{key}_over150"] = series(lambda r, k=key: w(r)["frames"][k]["longTasksOver150Ms"])
    mib = 1048576
    for key in ("after2dLoad", "after3d", "after3dRemoved", "splitLoaded", "splitAfterTrace", "atEnd"):
        out[f"memory_private_mib_{key}"] = series(lambda r, k=key: w(r)["memory"][k]["total_private_bytes"] / mib)
    out["transfer"] = ok[-1]["webview"]["transfer"]
    out["terrain"] = ok[-1]["webview"]["terrain"]
    out["split"] = ok[-1]["webview"]["split"]
    out["network_last_run"] = ok[-1]["webview"]["network"]
    out["gdal_network_last_run"] = ok[-1]["rust"].get("gdalNetwork")
    out["rust_counters_last_run"] = {k: v for k, v in ok[-1]["rust"].items() if k != "gdalNetwork"}
    out["environment"] = ok[-1]["webview"]["environment"]
    out["networkBlockCanary"] = ok[-1]["webview"].get("networkBlockCanary")
    out["pack_verify_ms"] = ok[-1]["launch"].get("pack_verify_ms")
    out["webview_errors"] = sorted({e for r in ok for e in r["webview"].get("errors", [])})[:20]
    out["csp_violations"] = sorted({e for r in ok for e in r["webview"].get("cspViolations", [])})[:20]
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--build", action="store_true")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--exe", type=Path, default=ROOT / "target" / "release" / "solvor-desktop.exe")
    ap.add_argument("--modes", nargs="*", default=["online", "offline"])
    ap.add_argument("--timeout", type=int, default=240)
    args = ap.parse_args()
    env = native_env()
    if args.build:
        build(env)
    inputs = write_inputs()
    results = {}
    for mode in args.modes:
        runs = [run_once(args.exe, mode, inputs, i, env, args.timeout) for i in range(args.runs)]
        results[mode] = summarize(runs)
        print(mode, json.dumps({k: results[mode][k] for k in ("runs", "completed", "passed", "errors")}))
    exe_bytes = args.exe.stat().st_size if args.exe.exists() else None
    evidence = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform,
                "exe_bytes": exe_bytes, "results": results,
                "command": "pixi run python tests/proofs/shell_proof.py --runs N"}
    if EVIDENCE.exists() and set(args.modes) != {"online", "offline"}:
        prev = json.loads(EVIDENCE.read_text())
        prev["results"].update(results)
        evidence["results"] = prev["results"]
    write_json(EVIDENCE, evidence)


if __name__ == "__main__":
    main()
