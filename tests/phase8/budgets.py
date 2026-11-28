"""Phase 8 performance and size budgets on the reference machine (IMPLEMENTATION_PLAN.md,
"Performance plan and initial budgets"). Writes docs/evidence/phase8/budgets.json.

    pixi run python tests/phase8/budgets.py [--only startup,desktop,web,size,analysis,route] [--runs 20]

- startup:  desktop cold start to the start screen, 20 launches (app terminated between runs,
            fresh workspace each time; the OS file cache is not flushed, so "cold" means a new
            process and empty app state), p95 ≤ 5 s.
- desktop:  the real app over CDP: memory with a project open in 2D (≤ 650 MiB) and in 3D
            (≤ 1.2 GiB), frame p95 during a pan/zoom trace (≤ 25 ms 2D, ≤ 40 ms 3D), no main-thread
            stall over 150 ms, identify and warm place lookup p95 ≤ 250 ms.
- web:      hosted first use on 50 Mbps / 50 ms, 20 cold runs, map interactive p95 ≤ 4 s; start-up
            transfer ≤ 8 MiB; initial compressed web code ≤ 800 KiB; hosted identify and lookup
            p95 ≤ 600 ms.
- size:     installer ≤ 150 MiB; installed files ≤ 350 MiB.
- analysis: 50-million-cell raster calculator ≤ 120 s; million-feature indexed vector job ≤ 90 s;
            watershed kernels recorded.
- route:    a 100 km route on the country graph (Netherlands pack), each travel mode, warm p95 ≤ 2 s.
"""
from __future__ import annotations

import argparse
import gzip
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import requests

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests" / "phase1"))
sys.path.insert(0, str(ROOT / "scripts"))
import exit_gate as phase1  # noqa: E402
from nativeenv import native_env  # noqa: E402

OUT = ROOT / "docs" / "evidence" / "phase8" / "budgets.json"
WORK = ROOT / "tests" / "proof-output" / "phase8"
API = "http://127.0.0.1:8787"


def pct(xs: list[float], q: float) -> float:
    s = sorted(xs)
    return s[min(len(s) - 1, max(0, int(-(-q * len(s) // 1)) - 1))]


def gate(name: str, value, budget, unit: str, ok: bool | None = None, note: str = "") -> dict:
    if ok is None and value is not None and budget is not None:
        ok = value <= budget
    return {"measure": name, "value": value, "budget": budget, "unit": unit, "passed": ok, **({"note": note} if note else {})}


# ------------------------------------------------------------------ startup

def startup(runs: int) -> dict:
    exe = ROOT / "target" / "release" / "solvor-desktop.exe"
    env0 = native_env()
    times, mems = [], []
    for i in range(runs):
        ws = Path(tempfile.mkdtemp(prefix="solvor-start-"))
        report = ws / "startup.jsonl"
        env = dict(env0, SOLVOR_WORKSPACE_DIR=str(ws), SOLVOR_FORCE_OFFLINE="1", SOLVOR_TEST_SESSION="1", SOLVOR_NO_TOUR="1",
                   SOLVOR_STARTUP_REPORT=str(report), SOLVOR_DATASET_DIR=str(phase1.current_dataset_root()), GDAL_HTTP_PROXY="127.0.0.1:9")
        proc = subprocess.Popen([str(exe)], env=env, cwd=str(ROOT), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        t0 = time.time()
        line = None
        while time.time() - t0 < 90:
            if report.exists() and report.read_text(encoding="utf-8").strip():
                line = json.loads(report.read_text(encoding="utf-8").splitlines()[0])
                break
            time.sleep(0.05)
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            pass
        time.sleep(1.5)
        shutil.rmtree(ws, ignore_errors=True)
        if line:
            times.append(line["msSinceProcessStart"])
            mems.append(line["memory"]["total_private_bytes"] / 1048576)
        print(f"  start-up run {i + 1}: {line and round(line['msSinceProcessStart'])} ms", flush=True)
    return {"runs": runs, "completed": len(times), "ms": {"p50": statistics.median(times), "p95": pct(times, 0.95), "max": max(times)} if times else None,
            "memoryAtStartScreenMiB": {"p50": statistics.median(mems), "max": max(mems)} if mems else None}


# ------------------------------------------------------------------ desktop over CDP

def desktop() -> dict:
    exe = ROOT / "target" / "release" / "solvor-desktop.exe"
    ws = Path(tempfile.mkdtemp(prefix="solvor-budget-ws-"))
    out = WORK / "budgets-desktop.json"
    out.unlink(missing_ok=True)
    report = ws / "startup.jsonl"
    env = phase1.desktop_env(dict(native_env(), SOLVOR_DATASET_DIR=str(phase1.current_dataset_root()), SOLVOR_STARTUP_REPORT=str(report)), ws)
    proc = phase1.launch_app(exe, env, ROOT, WORK / "budgets-desktop.log")
    try:
        if not phase1.wait_cdp(proc):
            return {"error": "the desktop app did not start"}
        pw = dict(os.environ, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}", SOLVOR_BUDGETS_OUT=str(out))
        r = phase1.playwright("budgets-desktop", pw)
        facts = json.loads(out.read_text(encoding="utf-8")) if out.exists() else {}
        # The memory sample taken by the app 8 s after the test detached its debugger.
        # Memory samples the app took while no debugger was attached (2D, 3D, after leaving 3D).
        for _ in range(30):
            lines = [json.loads(x) for x in report.read_text(encoding="utf-8").splitlines()] if report.exists() else []
            if any(x["stage"] == "after3d" for x in lines) or (facts.get("frames3d") is None and any(x["stage"] == "project2d" for x in lines)):
                break
            time.sleep(1)
        for x in lines:
            if x["stage"] in ("project2d", "project3d", "after3d"):
                m = x["memory"]
                facts[f"memory_{x['stage']}_MiB"] = round(m["total_private_bytes"] / 1048576, 1)
                facts[f"memory_{x['stage']}_processes"] = sorted(((p["name"], round(p["private_bytes"] / 1048576, 1)) for p in m["processes"]), key=lambda t: -t[1])
        return {"playwright": {k: r.get(k) for k in ("exit", "expected", "unexpected")}, **facts}
    finally:
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        shutil.rmtree(ws, ignore_errors=True)


# ------------------------------------------------------------------ web

def ensure_api() -> subprocess.Popen | None:
    try:
        if requests.get(f"{API}/api/v1/catalog", timeout=3).ok:
            return None
    except requests.RequestException:
        pass
    env = native_env()
    env.update(SOLVOR_DATABASE_URL="postgres://solvor:solvor-dev@127.0.0.1:54329/solvor", SOLVOR_ENV="development")
    w = ROOT / "workers" / "routing" / "dist" / "x86_64-pc-windows-msvc" / "bin" / "solvor-routing-worker.exe"
    if w.exists():
        env["SOLVOR_ROUTING_WORKER"] = str(w)
    subprocess.run([sys.executable, str(ROOT / "scripts" / "postgis_native.py"), "start"], check=True, capture_output=True)
    p = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=env, cwd=str(ROOT),
                         stdout=open(WORK / "budgets-api.log", "w"), stderr=subprocess.STDOUT)
    if not phase1.wait_http(f"{API}/api/v1/catalog", 120):
        raise SystemExit("hosted API did not start")
    return p


def code_size() -> dict:
    """Compressed size of the code the browser loads before the map: the entry module, its
    modulepreloads and the entry stylesheet (lazily loaded tools excluded)."""
    dist = ROOT / "apps" / "web" / "dist"
    html = (dist / "index.html").read_text(encoding="utf-8")
    refs = re.findall(r'(?:src|href)="(/assets/[^"]+\.(?:js|css))"', html)
    files = {r: len(gzip.compress((dist / r.lstrip("/")).read_bytes(), 9)) for r in refs}
    return {"files": files, "gzipKiB": round(sum(files.values()) / 1024, 1)}


def web(runs: int) -> dict:
    out = WORK / "budgets-web.json"
    out.unlink(missing_ok=True)
    api = ensure_api()
    try:
        pw = dict(os.environ, SOLVOR_BUDGETS_WEB_OUT=str(out), SOLVOR_BUDGET_RUNS=str(runs))
        r = phase1.playwright("budgets-web", pw)
        facts = json.loads(out.read_text(encoding="utf-8")) if out.exists() else {}
        return {"playwright": {k: r.get(k) for k in ("exit", "expected", "unexpected")}, **facts, "code": code_size()}
    finally:
        if api:
            api.terminate()


# ------------------------------------------------------------------ size

def size() -> dict:
    installer = sorted((ROOT / "target" / "release" / "bundle" / "nsis").glob("*_x64-setup.exe"))[-1]
    d = Path(tempfile.mkdtemp(prefix="solvor-size-"))
    try:
        subprocess.run([str(installer), "/S", f"/D={d}"], check=True)
        files = [p for p in d.rglob("*") if p.is_file()]
        total = sum(p.stat().st_size for p in files)
        data = sum(p.stat().st_size for p in files if "data" in p.relative_to(d).parts[:1])
        un = d / "uninstall.exe"
        if un.exists():
            subprocess.run([str(un), "/S"], check=False)
            time.sleep(5)
    finally:
        shutil.rmtree(d, ignore_errors=True)
    return {"installer": installer.name, "installerMiB": round(installer.stat().st_size / 1048576, 1),
            "installedMiB": round(total / 1048576, 1), "installedWithoutBuiltInDataMiB": round((total - data) / 1048576, 1),
            "builtInDataMiB": round(data / 1048576, 1)}


# ------------------------------------------------------------------ analysis

def analysis() -> dict:
    env = native_env()
    r = subprocess.run([sys.executable, str(ROOT / "scripts" / "solvor.py"), "cargo", "test", "--release", "-p", "solvor-workspace-data",
                        "--test", "budgets", "--", "--ignored", "--nocapture", "--test-threads", "1"],
                       env=env, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace")
    lines = [json.loads(m) for m in re.findall(r"^BUDGET (\{.*\})$", r.stdout, re.M)]
    return {"exit": r.returncode, "results": {x["name"]: x for x in lines}}


# ------------------------------------------------------------------ route on the country graph

def route(runs: int) -> dict:
    base = ROOT / ".build" / "datasets" / "solvor-netherlands"
    if not (base / "current").exists():
        return {"skipped": "the Netherlands pack is not built yet"}
    ds = base / (base / "current").read_text(encoding="utf-8").strip()
    cfg = WORK / "route-config"
    cfg.mkdir(parents=True, exist_ok=True)
    (cfg / "development.toml").write_text(
        'environment = "development"\n[api]\nbind = "127.0.0.1:8789"\npublic_base_url = "http://127.0.0.1:8789"\nsecure_cookies = false\n'
        f'[storage]\nobject_store = "file://{(WORK / "route-objects").as_posix()}"\ndatabase_url_env = "SOLVOR_DATABASE_URL"\n'
        f'[data]\ndataset_dir = "{ds.as_posix()}"\n', encoding="utf-8")
    env = native_env()
    env.update(SOLVOR_DATABASE_URL="postgres://solvor:solvor-dev@127.0.0.1:54329/solvor", SOLVOR_ENV="development", SOLVOR_CONFIG_DIR=str(cfg))
    w = ROOT / "workers" / "routing" / "dist" / "x86_64-pc-windows-msvc" / "bin" / "solvor-routing-worker.exe"
    env["SOLVOR_ROUTING_WORKER"] = str(w)
    subprocess.run([sys.executable, str(ROOT / "scripts" / "postgis_native.py"), "start"], check=True, capture_output=True)
    p = subprocess.Popen([str(ROOT / "target" / "release" / "solvor-web-api.exe")], env=env, cwd=str(ROOT),
                         stdout=open(WORK / "route-api.log", "w"), stderr=subprocess.STDOUT)
    base_url = "http://127.0.0.1:8789"
    try:
        if not phase1.wait_http(f"{base_url}/api/v1/catalog", 180):
            return {"error": "API with the Netherlands pack did not start"}
        s = requests.Session()
        s.headers["X-Solvor-Request"] = "1"
        creds = {"email": f"route-{os.getpid()}@example.test", "password": "a long test password 1"}
        s.post(f"{base_url}/api/v1/auth/register", json=creds, timeout=30)
        doc = json.loads((ROOT / "packages" / "contracts" / "examples" / "project.example.json").read_text(encoding="utf-8"))
        cat = s.get(f"{base_url}/api/v1/catalog", timeout=30).json()
        doc["dataSet"] = {"id": cat["id"], "version": cat["version"]}
        pid = s.post(f"{base_url}/api/v1/projects", json={"document": doc}, timeout=30).json()["id"]
        # Amsterdam Centraal → Eindhoven centre (about 110 km by road).
        stops = [{"lon": 4.9003, "lat": 52.3791}, {"lon": 5.4797, "lat": 51.4416}]
        out: dict = {}
        for mode in ("car", "bike", "walk"):
            ms, km = [], None
            for i in range(runs + 1):
                t = time.time()
                r = s.post(f"{base_url}/api/v1/projects/{pid}/routing/route", json={"stops": stops, "mode": mode}, timeout=120)
                if i > 0:
                    ms.append((time.time() - t) * 1000)
                if r.ok:
                    km = round((r.json().get("distanceM") or 0) / 1000, 1)
                else:
                    out[mode] = {"error": r.text[:300]}
                    break
            else:
                out[mode] = {"ms": {"p50": statistics.median(ms), "p95": pct(ms, 0.95), "max": max(ms)}, "km": km}
        return {"dataset": f"{cat['id']} {cat['version']}", "from": "Amsterdam Centraal", "to": "Eindhoven", **out}
    finally:
        p.terminate()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", default="startup,desktop,web,size,analysis,route")
    ap.add_argument("--runs", type=int, default=20)
    a = ap.parse_args()
    WORK.mkdir(parents=True, exist_ok=True)
    want = set(a.only.split(","))
    prev = json.loads(OUT.read_text(encoding="utf-8")) if OUT.exists() else {}
    res: dict = prev.get("results", {})
    steps = {"startup": lambda: startup(a.runs), "desktop": desktop, "web": lambda: web(a.runs), "size": size, "analysis": analysis,
             "route": lambda: route(a.runs)}
    for k, f in steps.items():
        if k in want:
            print(f"[{k}]", flush=True)
            res[k] = f()
    g = []
    st, de, we, si, an, ro = (res.get(k, {}) for k in ("startup", "desktop", "web", "size", "analysis", "route"))
    if st.get("ms"):
        g.append(gate("Desktop cold start to the start screen (p95)", round(st["ms"]["p95"]), 5000, "ms"))
    if de.get("memory_project2d_MiB") is not None:
        g.append(gate("Desktop memory, project open in 2D (no debugger attached)", de["memory_project2d_MiB"], 650, "MiB"))
    if de.get("memory_project3d_MiB") is not None:
        g.append(gate("Desktop memory, 3D (no debugger attached)", de["memory_project3d_MiB"], 1228.8, "MiB"))
    if de.get("memory_after3d_MiB") is not None and de.get("memory_project2d_MiB") is not None:
        g.append(gate("Memory back towards the 2D baseline after leaving 3D (excess over 2D)",
                      round(de["memory_after3d_MiB"] - de["memory_project2d_MiB"], 1), 150, "MiB"))
    if de.get("frames2d"):
        g.append(gate("Frame duration, 2D pan/zoom (p95)", round(de["frames2d"]["p95"], 1), 25, "ms"))
        g.append(gate("Main-thread stalls over 150 ms, 2D trace", de["frames2d"]["longTasksOver150"], 0, "count"))
    if de.get("frames3d"):
        g.append(gate("Frame duration, 3D (p95)", round(de["frames3d"]["p95"], 1), 40, "ms"))
    if de.get("identifyMs"):
        g.append(gate("Desktop identify (p95)", de["identifyMs"]["p95"], 250, "ms"))
    if de.get("lookupMs"):
        g.append(gate("Desktop warm place lookup (p95)", de["lookupMs"]["p95"], 250, "ms"))
    if we.get("firstUseMs"):
        g.append(gate("Hosted first use, map interactive on 50 Mbps / 50 ms (p95)", we["firstUseMs"]["p95"], 4000, "ms"))
        g.append(gate("Start-up transfer (p95)", we["transferBytes"]["mib"], 8, "MiB"))
    if we.get("code"):
        g.append(gate("Initial compressed web code", we["code"]["gzipKiB"], 800, "KiB"))
    if we.get("hostedIdentifyMs"):
        g.append(gate("Hosted identify (p95, end to end)", round(we["hostedIdentifyMs"]["p95"]), 600, "ms"))
        g.append(gate("Hosted place lookup (p95, end to end)", round(we["hostedLookupMs"]["p95"]), 600, "ms"))
    if si.get("installerMiB") is not None:
        g.append(gate("Installer size", si["installerMiB"], 150, "MiB"))
        g.append(gate("Installed files", si["installedMiB"], 350, "MiB"))
    for k, v in (an.get("results") or {}).items():
        g.append(gate(f"Analysis: {k} (max of {len(v['runs'])} runs)", round(v["maxSeconds"], 1), v.get("budgetSeconds"), "s",
                      ok=v.get("withinBudget")))
    for mode in ("car", "bike", "walk"):
        if isinstance(ro.get(mode), dict) and ro[mode].get("ms"):
            g.append(gate(f"Route Amsterdam → Eindhoven, {mode} (warm p95)", round(ro[mode]["ms"]["p95"]), 2000, "ms"))
    machine = {"cpu": os.environ.get("PROCESSOR_IDENTIFIER"), "logicalCpus": os.cpu_count()}
    ok = all(x["passed"] for x in g if x["passed"] is not None)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "machine": machine, "gates": g, "results": res,
                               "passed": ok}, indent=1) + "\n", encoding="utf-8")
    for x in g:
        print(f"  {'PASS' if x['passed'] else ('----' if x['passed'] is None else 'FAIL')}  {x['measure']}: {x['value']} {x['unit']} (budget {x['budget']})")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
