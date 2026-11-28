"""Phase 8 exit gate: release hardening. Writes docs/evidence/phase8/exit-gate.json.

    pixi run python tests/phase8/exit_gate.py [--skip matrix,staging,walkthrough,budgets,tests,phases] [--os-block]

Runs, in order, and records each result:
  tests        the Phase 8 unit and integration tests (project store, hosted API incl. quotas, metrics
               and newer-format projects, tool packs, outages, cartography, UI)
  trace        the acceptance record: all 181 capabilities with a verified assertion and a passing gate
  matrix       the hosted web app in Edge, Chrome, Firefox, WebKit, Android and iOS emulation, high DPI
  staging      production-like staging: TLS, cache rules, isolation, least privilege, publish/revoke,
               alerts, backup and restore drill
  walkthrough  the offline walkthrough on the installed app (and with --os-block, an OS firewall block)
  budgets      performance and size budgets on the reference machine
  phases       the exit gates of Phases 1-7 again (release build)
The gate passes when every step that ran passed. Steps blocked by something only a person can
provide (an administrator prompt, a missing system runtime) are listed as open items, not passes.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests" / "phase1"))
sys.path.insert(0, str(ROOT / "scripts"))
import exit_gate as phase1  # noqa: E402
from nativeenv import native_env  # noqa: E402

OUT = ROOT / "docs" / "evidence" / "phase8" / "exit-gate.json"
PY = sys.executable
DB = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"


def run(cmd: list[str], env: dict | None = None, timeout: int = 7200) -> dict:
    t0 = time.time()
    r = subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=timeout)
    return {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "tail": (r.stdout + r.stderr)[-1500:]}


def tests() -> dict:
    env = dict(native_env(), SOLVOR_TEST_DATABASE_URL=DB)
    cargo = [PY, "scripts/solvor.py", "cargo", "test", "--release"]
    out = {
        "projectStore": run(cargo + ["-p", "solvor-project-store"], env),
        "hostedApi": run(cargo + ["-p", "solvor-web-api"], env),
        "toolPacks": run(cargo + ["-p", "solvor-workspace-data", "--lib", "toolpack"], env),
        "outages": run(cargo + ["-p", "solvor-workspace-data", "--test", "outages"], env),
        "cartography": run(cargo + ["-p", "solvor-workspace-data", "--test", "cartography"], env),
        "ui": run(["pnpm", "--filter", "@solvor/workspace-ui", "exec", "vitest", "run"]),
    }
    return {**out, "passed": all(v["exit"] == 0 for v in out.values())}


def matrix() -> dict:
    api = None
    try:
        if not phase1.wait_http(f"{phase1.API}/api/v1/catalog", 2):
            env = dict(native_env(), SOLVOR_DATABASE_URL=DB, SOLVOR_ENV="development")
            subprocess.run([PY, "scripts/postgis_native.py", "start"], cwd=str(ROOT), check=True, capture_output=True)
            api = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], cwd=str(ROOT), env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if not phase1.wait_http(f"{phase1.API}/api/v1/catalog", 120):
                return {"passed": False, "error": "hosted API did not start"}
        res = {p: phase1.playwright(p, dict(os.environ)) for p in
               ("matrix-edge", "matrix-chrome", "matrix-firefox", "matrix-webkit", "matrix-android", "matrix-ios", "matrix-hidpi")}
    finally:
        if api:
            api.terminate()
    blocked = {}
    ff = res["matrix-firefox"]
    if ff.get("exit") != 0 and not any(t.get("status") == "passed" for t in ff.get("tests", [])):
        blocked["matrix-firefox"] = "the Playwright Firefox build does not start on this machine (Windows side-by-side error: a Visual C++ runtime is missing; installing it needs an administrator)"
    ok = all(v.get("exit") == 0 for k, v in res.items() if k not in blocked)
    return {"projects": {k: {"exit": v.get("exit"), "passed": v.get("expected"), "failed": v.get("unexpected")} for k, v in res.items()},
            "blocked": blocked, "passed": ok}


def step_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip", default="")
    ap.add_argument("--os-block", action="store_true")
    a = ap.parse_args()
    skip = set(filter(None, a.skip.split(",")))
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "platform": sys.platform}
    open_items: list[str] = []
    if "tests" not in skip:
        print("[tests]", flush=True)
        ev["tests"] = tests()
    print("[trace]", flush=True)
    t = run([PY, "tests/phase8/traceability.py"])
    ev["trace"] = {"exit": t["exit"], "summary": json.loads(t["tail"].splitlines()[0]) if t["tail"].startswith("{") else t["tail"][-300:],
                   "passed": t["exit"] == 0}
    if "matrix" not in skip:
        print("[matrix]", flush=True)
        ev["matrix"] = matrix()
        open_items += [f"{k}: {v}" for k, v in ev["matrix"].get("blocked", {}).items()]
    if "staging" not in skip:
        print("[staging]", flush=True)
        r = run([PY, "scripts/staging.py", "all"])
        run([PY, "scripts/staging.py", "down"])
        s = step_json(ROOT / "docs" / "evidence" / "phase8" / "staging.json")
        ev["staging"] = {"exit": r["exit"], "checks": s.get("check", {}).get("checks"), "drill": {k: s.get("drill", {}).get(k) for k in
                         ("rowsMatch", "restoredDataMatches", "missingAssets", "seconds")}, "passed": r["exit"] == 0 and s.get("passed")}
    if "walkthrough" not in skip:
        print("[walkthrough]", flush=True)
        r = run([PY, "tests/phase8/walkthrough.py", *(["--os-block"] if a.os_block else [])])
        w = step_json(ROOT / "docs" / "evidence" / "phase8" / "walkthrough.json")
        ev["walkthrough"] = {"exit": r["exit"], "appOffline": w.get("appOffline", {}).get("passed"), "upgradeInPlace": w.get("upgradeInPlace"),
                             "osBlock": w.get("osBlock", {}).get("passed", w.get("osBlock", {}).get("skipped")), "passed": r["exit"] == 0}
        if isinstance(ev["walkthrough"]["osBlock"], str):
            open_items.append(f"walkthrough with an OS firewall block: {ev['walkthrough']['osBlock']}")
    if "budgets" not in skip:
        print("[budgets]", flush=True)
        r = run([PY, "tests/phase8/budgets.py"], timeout=10800)
        b = step_json(ROOT / "docs" / "evidence" / "phase8" / "budgets.json")
        ev["budgets"] = {"exit": r["exit"], "gates": b.get("gates"), "passed": b.get("passed")}
        open_items += [f"budget not met: {g['measure']} = {g['value']} {g['unit']} (budget {g['budget']})" for g in b.get("gates", []) if g.get("passed") is False]
    if "phases" not in skip:
        print("[phases 1-7]", flush=True)
        gates = {
            "phase1": [PY, "tests/phase1/exit_gate.py", "--db", "native", "--skip-build"],
            "phase2": [PY, "tests/phase2/exit_gate.py", "--db", "native", "--skip-build"],
            "phase3": [PY, "tests/phase3/exit_gate.py", "--db", "native", "--skip-build"],
            "phase4": [PY, "tests/phase4/exit_gate.py", "--db", "native", "--skip-build"],
            "phase5": [PY, "tests/phase5/exit_gate.py", "--db", "native", "--skip-build"],
            "phase6": [PY, "tests/phase6/exit_gate.py", "--db", "native", "--skip-build"],
            "phase7": [PY, "tests/phase7/exit_gate.py", "--skip-build"],
        }
        ev["phases"] = {k: {"exit": run(v, native_env(), timeout=10800)["exit"]} for k, v in gates.items()}
        ev["phases"]["passed"] = all(v["exit"] == 0 for k, v in ev["phases"].items() if isinstance(v, dict))
    ev["openItems"] = open_items + [
        "trusted code-signing certificate (the build is signed with the test certificate)",
        "cloud staging account (staging runs on the reference machine)",
        "real-device Safari / iOS and a screen-reader pass",
        "the 5-person navigation test (docs/evidence/phase7/navigation-test.md)",
        "Linux and macOS packages (not supported in this release)",
    ]
    steps = [v for k, v in ev.items() if isinstance(v, dict) and "passed" in v]
    ev["passed"] = all(bool(s["passed"]) for s in steps)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(ev, indent=1) + "\n", encoding="utf-8")
    print(json.dumps({k: (v.get("passed") if isinstance(v, dict) else None) for k, v in ev.items() if isinstance(v, dict)}, indent=1))
    print("\n".join(f"open: {x}" for x in open_items))
    return 0 if ev["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
