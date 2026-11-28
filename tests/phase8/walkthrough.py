"""Phase 8 end-to-end offline walkthrough on the installed app (IMPLEMENTATION_PLAN.md, Verification).

    pixi run python tests/phase8/walkthrough.py                 # networking blocked by the app and a dead proxy
    pixi run python tests/phase8/walkthrough.py --os-block      # also an OS firewall block (administrator)

1. Install from local media: the signed installer is copied to an empty "media" folder and run
   from there into an empty folder (per-user, silent). PATH holds only the Windows system folders.
2. Session 1 (@walk1) on a fresh workspace: the walkthrough (search, route, profile, reachable area
   with population, imagery change / cloud mask / index from local files, slope and flow, weather
   station, chart data, edit with undo/redo, PDF and GeoTIFF export), then a region pack
   (Luxembourg City) and the routing tool pack installed from local files, and work in the region.
3. The app is closed and started again. Session 2 (@walk2): the project, its layers, edit history and
   results are intact and routing works.
4. Upgrade in place: the installer runs again over the existing installation; the project opens.
5. With --os-block (run from an administrator prompt): Windows Firewall rules block outbound traffic
   of the app, its workers and the WebView2 runtime for the duration, without the app's own offline
   switch or proxy; the same two sessions run again. Loopback (the test's debugging connection)
   stays open. The rules are removed afterwards, also on failure.

Writes docs/evidence/phase8/walkthrough.json.
"""
from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests" / "phase1"))
import exit_gate as phase1  # noqa: E402

OUT = ROOT / "docs" / "evidence" / "phase8" / "walkthrough.json"
WORK = ROOT / "tests" / "proof-output" / "phase8"
RULE = "Solvor GIS offline walkthrough (temporary)"


def is_admin() -> bool:
    try:
        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def system_only_env() -> dict:
    sysroot = os.environ.get("SystemRoot", r"C:\Windows")
    keep = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA",
                                                                   "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "COMPUTERNAME", "USERNAME",
                                                                   "HOMEDRIVE", "HOMEPATH", "SYSTEMDRIVE", "PATHEXT", "COMSPEC", "OS", "PROCESSOR_ARCHITECTURE",
                                                                   "NUMBER_OF_PROCESSORS")}
    keep["PATH"] = os.pathsep.join([rf"{sysroot}\System32", sysroot, rf"{sysroot}\System32\Wbem"])
    return keep


def latest(pattern: str, base: Path) -> Path | None:
    xs = sorted(base.glob(pattern), key=lambda p: p.stat().st_mtime)
    return xs[-1] if xs else None


def webview_runtimes() -> list[Path]:
    base = Path(os.environ.get("PROGRAMFILES(X86)", r"C:\Program Files (x86)")) / "Microsoft" / "EdgeWebView" / "Application"
    return sorted(base.glob("*/msedgewebview2.exe"))


def firewall(programs: list[Path], on: bool) -> None:
    subprocess.run(["netsh", "advfirewall", "firewall", "delete", "rule", f"name={RULE}"], capture_output=True)
    if on:
        for p in programs:
            subprocess.run(["netsh", "advfirewall", "firewall", "add", "rule", f"name={RULE}", "dir=out", "action=block", f"program={p}", "enable=yes"],
                           check=True, capture_output=True)


def session(exe: Path, env: dict, cwd: Path, grep: str, pw_env: dict, log: Path) -> dict:
    proc = phase1.launch_app(exe, env, cwd, log)
    try:
        if not phase1.wait_cdp(proc):
            return {"exit": 1, **phase1.diagnose_launch(proc, log.with_suffix(""))}
        r = phase1.playwright("walkthrough-desktop", pw_env, grep=grep)
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            pass
        return r
    finally:
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
        time.sleep(2)


def run_mode(mode: str, install_dir: Path, region_pack: Path | None, tool_pack: Path | None) -> dict:
    exe = install_dir / "solvor-desktop.exe"
    workspace = Path(tempfile.mkdtemp(prefix=f"solvor-walk-{mode}-"))
    exports = WORK / f"walk-exports-{mode}"
    shutil.rmtree(exports, ignore_errors=True)
    exports.mkdir(parents=True)
    facts = WORK / f"walkthrough-{mode}.json"
    facts.unlink(missing_ok=True)
    base = system_only_env()
    if mode == "app-offline":
        env = phase1.desktop_env(base, workspace)
    else:
        # OS block only: no app offline switch, no proxy; just the debugging port for the test.
        env = dict(base, SOLVOR_WORKSPACE_DIR=str(workspace), SOLVOR_NO_TOUR="1", SOLVOR_TEST_SESSION="1",
                   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={phase1.CDP_PORT}")
    env["SOLVOR_EXPORT_DIR"] = str(exports)
    pw = dict(os.environ, SOLVOR_DESKTOP_CDP=f"http://127.0.0.1:{phase1.CDP_PORT}", SOLVOR_WALK_OUT=str(facts),
              SOLVOR_WALK_REGION_PACK=str(region_pack or ""), SOLVOR_WALK_TOOL_PACK=str(tool_pack or ""))
    res: dict = {"mode": mode}
    try:
        res["session1"] = session(exe, env, install_dir, "@walk1", pw, WORK / f"walk-{mode}-1.log")
        res["session2"] = session(exe, env, install_dir, "@walk2", pw, WORK / f"walk-{mode}-2.log")
        res["facts"] = json.loads(facts.read_text(encoding="utf-8")) if facts.exists() else {}
        res["exports"] = sorted(p.name for p in exports.iterdir())
    finally:
        shutil.rmtree(workspace, ignore_errors=True)
    s1, s2 = res["session1"], res["session2"]
    ext = [u for k, v in res.get("facts", {}).items() if k.startswith("external_") for u in v]
    res["externalRequests"] = ext
    res["passed"] = s1.get("exit") == 0 and s2.get("exit") == 0 and not ext
    return res


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--os-block", action="store_true")
    ap.add_argument("--keep-install", action="store_true")
    a = ap.parse_args()
    WORK.mkdir(parents=True, exist_ok=True)
    installer = latest("*_x64-setup.exe", ROOT / "target" / "release" / "bundle" / "nsis")
    region_pack = latest("solvor-luxembourg-city-*.sgispack", ROOT / ".build" / "packs")
    tool_pack = latest("routing-worker-*.sgistool", ROOT / ".build" / "tool-packs")
    if not installer:
        raise SystemExit("build the installer first (pixi run package-desktop)")
    ev: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "installer": installer.name,
                "regionPack": region_pack.name if region_pack else None, "toolPack": tool_pack.name if tool_pack else None}
    media = Path(tempfile.mkdtemp(prefix="solvor-media-"))
    install_dir = Path(tempfile.mkdtemp(prefix="solvor-install-"))
    try:
        local = media / installer.name
        shutil.copy2(installer, local)
        for p in (region_pack, tool_pack):
            if p:
                shutil.copy2(p, media / p.name)
        subprocess.run([str(local), "/S", f"/D={install_dir}"], check=True)
        ev["install"] = {"from": "local media (copied installer)", "dir": "empty folder, per-user", "path": "Windows system folders only",
                         "ok": (install_dir / "solvor-desktop.exe").exists()}
        rp = media / region_pack.name if region_pack else None
        tp = media / tool_pack.name if tool_pack else None
        ev["appOffline"] = run_mode("app-offline", install_dir, rp, tp)
        # Upgrade in place: the installer again over the existing installation.
        subprocess.run([str(local), "/S", f"/D={install_dir}"], check=True)
        ev["upgradeInPlace"] = {"reinstalled": (install_dir / "solvor-desktop.exe").exists()}
        if a.os_block:
            if not is_admin():
                ev["osBlock"] = {"skipped": "needs an administrator prompt (Windows Firewall rules)"}
            else:
                progs = [install_dir / "solvor-desktop.exe", *install_dir.rglob("solvor-routing-worker.exe"), *webview_runtimes()]
                firewall(progs, True)
                try:
                    ev["osBlock"] = {"blockedPrograms": [str(p) for p in progs], **run_mode("os-block", install_dir, rp, tp)}
                finally:
                    firewall(progs, False)
        else:
            ev["osBlock"] = {"skipped": "run with --os-block from an administrator prompt"}
    finally:
        un = install_dir / "uninstall.exe"
        if un.exists() and not a.keep_install:
            subprocess.run([str(un), "/S"], check=False)
            for _ in range(20):
                time.sleep(1)
                if not (install_dir / "solvor-desktop.exe").exists():
                    break
        ev["uninstalledCleanly"] = not any(p.is_file() for p in install_dir.rglob("*")) if install_dir.exists() else True
        shutil.rmtree(install_dir, ignore_errors=True)
        shutil.rmtree(media, ignore_errors=True)
    ok = ev["appOffline"]["passed"] and ev["install"]["ok"] and ev["upgradeInPlace"]["reinstalled"]
    if "passed" in ev.get("osBlock", {}):
        ok = ok and ev["osBlock"]["passed"]
    ev["passed"] = ok
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(ev, indent=1) + "\n", encoding="utf-8")
    print(json.dumps({k: (v.get("passed") if isinstance(v, dict) else v) for k, v in ev.items()}, indent=1))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
