"""Web app benchmark: runs benchmarks/web/web.bench.ts (Playwright) against a private server
(the same one the api suite uses), and adds the size of the code the browser loads first."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from . import api
from .common import ROOT, log
from .sizes import web_code


def run(quick: bool = False) -> dict:
    if not (ROOT / "apps" / "web" / "dist" / "index.html").exists():
        return {"missing": "apps/web/dist (pnpm --filter @solvor/web run build)"}
    srv = api.Server()
    log("[web] starting a private server")
    srv.start()
    out_file = Path(tempfile.mkdtemp(prefix="solvor-bench-web-")) / "web.json"
    try:
        env = dict(os.environ, SOLVOR_WEB_URL=api.BASE, SOLVOR_BENCH_WEB_OUT=str(out_file), SOLVOR_BENCH_RUNS="2" if quick else "5")
        pnpm = shutil.which("pnpm", path=env.get("PATH"))
        log("[web] Playwright (cold loads on three network profiles, warm load, frames, interactions)")
        r = subprocess.run([pnpm or "pnpm", "exec", "playwright", "test", "-c", "benchmarks/web/playwright.config.ts"],
                           cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
        res = json.loads(out_file.read_text(encoding="utf-8")) if out_file.exists() else {}
        if r.returncode != 0:
            res["error"] = (r.stdout + r.stderr)[-1500:]
        res["serverMemoryAfter"] = srv.memory()
        res["code"] = {k: v for k, v in web_code().items() if k in ("initialLoad", "totalMiB", "totalGzipMiB")}
        return res
    finally:
        srv.stop()
        shutil.rmtree(out_file.parent, ignore_errors=True)
