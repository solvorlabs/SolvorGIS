"""Solvor GIS benchmarks: speed, memory and size, on any machine.

    pixi run benchmark                         # every suite
    pixi run benchmark --suite size,api        # some suites
    pixi run benchmark --quick                 # fewer runs, no heavy engine jobs (a few minutes)
    pixi run benchmark --no-readme             # keep README.md as it is

Suites: machine (profile and calibration), size, engine, api, web, desktop. Results go to
benchmarks/results/<machine>-<date>.json; unless --no-readme, the results tables in
benchmarks/README.md are rewritten from that file (see benchmarks/lib/report.py).
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import time
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lib import api, desktop, engine, machine, report, sizes, web  # noqa: E402
from lib.common import BENCH, app_version, git_commit, log  # noqa: E402

SUITES = {"size": sizes.run, "engine": engine.run, "api": api.run, "web": web.run, "desktop": desktop.run}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--suite", default="machine,size,engine,api,web,desktop")
    ap.add_argument("--quick", action="store_true")
    ap.add_argument("--no-readme", action="store_true")
    ap.add_argument("--merge", type=Path, help="add these suites to an earlier results file instead of starting a new one")
    a = ap.parse_args()
    chosen = [s.strip() for s in a.suite.split(",") if s.strip()]
    started = time.time()
    res: dict = json.loads(a.merge.read_text(encoding="utf-8")) if a.merge else {}
    res.update({"version": app_version(), "commit": git_commit(), "date": time.strftime("%Y-%m-%d"), "quick": a.quick})
    if "machine" in chosen or "machine" not in res:
        res["machine"] = {**machine.profile(), "calibration": machine.calibrate(a.quick)}
    for name in chosen:
        if name == "machine":
            continue
        if name not in SUITES:
            raise SystemExit(f"unknown suite {name}; choose from machine, {', '.join(SUITES)}")
        t = time.time()
        try:
            res[name] = SUITES[name](a.quick)
        except BaseException as e:  # noqa: BLE001 (keep the other suites' results)
            res[name] = {"error": f"{type(e).__name__}: {e}"[:600], "trace": traceback.format_exc()[-1500:]}
            log(f"[{name}] FAILED: {e}")
            if isinstance(e, KeyboardInterrupt):
                break
        res.setdefault("suiteSeconds", {})[name] = round(time.time() - t, 1)
    res["totalSeconds"] = round(time.time() - started, 1)
    slug = re.sub(r"[^a-z0-9]+", "-", f"{res['machine']['os'].split()[0]}-{res['machine']['cpu']}".lower()).strip("-")[:60]
    out = a.merge or BENCH / "results" / f"{slug}-{res['date']}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(res, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    out = out.resolve()
    log(f"results: {out.relative_to(BENCH.parent).as_posix()}")
    if not a.no_readme:
        report.write_readme(res, out)
        log("benchmarks/README.md updated")
    return 0


if __name__ == "__main__":
    sys.exit(main())
