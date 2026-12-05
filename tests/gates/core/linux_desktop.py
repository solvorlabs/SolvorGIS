"""Linux desktop gate: the installed app (.deb or AppImage), offline in a network namespace, and online.

    pixi run gate-linux-desktop [--app /usr/bin/solvor-desktop] [--appimage <file>] [--no-online] [--label deb]

The Windows gates attach to WebView2 over remote debugging, which WebKitGTK does not have. Here
tauri-driver drives the app through WebKitWebDriver (tests/gates/core/linux_sessions.py).

1. Independent expectations: the DEM elevation at a point (NumPy bilinear sample, as gate.py).
2. Offline: `sudo unshare --net --mount` gives the app a network namespace with only loopback,
   and an empty tmpfs over this checkout's .pixi folder, so the app can use only what its package
   installed. Every connect() of the app and its WebKit processes is logged with strace: none may
   reach a non-loopback address or a DNS server. The app also runs with SOLVOR_FORCE_OFFLINE and
   SOLVOR_TEST_SESSION, as the Windows gates do. Two sessions on a fresh workspace (edit and close,
   relaunch and reopen).
3. Online (unless --no-online): automated sessions never use online services (decision 0023), so
   the app is started normally, with the network, in a mount namespace that hides .pixi (HTTPS
   must use the system certificates), and driven like a person with xdotool: open the example
   project (online street basemap), search a place in Paris (online search), go there, and route
   across Paris (online routing). The host names the app looked up are decoded from the DNS
   queries in its own strace log, and screenshots are kept for review.
4. Exports are read back with pypdf and GDAL.
Writes .build/evidence/linux/gate-<label>.json and gate.json, and screenshots next to them. Needs
Xvfb, xdotool, ImageMagick (`import`), tauri-driver (`cargo install tauri-driver --locked`),
WebKitWebDriver (webkit2gtk-driver), strace and passwordless sudo for the namespaces.
"""

from __future__ import annotations

import argparse
import getpass
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(HERE))
from toolenv import desktop_dataset_root, write_json  # noqa: E402

EVIDENCE = ROOT / ".build" / "evidence" / "linux"
SYSTEM_PY = "/usr/bin/python3"


def expected_values(*, appimage: bool) -> dict:
    import gate as core_gate  # NumPy + GDAL, from the pixi environment

    root = desktop_dataset_root(prefer_plain=appimage)
    z = core_gate.expected_elevation(root, 4.3571, 52.0116)
    jp2 = ROOT / "fixtures" / "large" / "data" / "T31UET_20250404T104641_B01.jp2"
    return {"elevation": {"lngLat": [4.3571, 52.0116], "m": z}, "dataset": f"{root.parent.name}/{root.name}",
            **({"jp2": str(jp2)} if jp2.exists() else {})}


SCREEN = (1600, 900)  # the xdotool coordinates of the online check are for this screen size


def start_xvfb() -> tuple[str, subprocess.Popen]:
    """A dedicated X display, so nothing depends on (or disturbs) the user's screen."""
    for n in range(99, 80, -1):
        if not Path(f"/tmp/.X11-unix/X{n}").exists() and not Path(f"/tmp/.X{n}-lock").exists():
            proc = subprocess.Popen(["Xvfb", f":{n}", "-screen", "0", f"{SCREEN[0]}x{SCREEN[1]}x24", "-nolisten", "tcp"],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            for _ in range(100):
                if Path(f"/tmp/.X11-unix/X{n}").exists():
                    return f":{n}", proc
                time.sleep(0.1)
            proc.kill()
            raise SystemExit("Xvfb did not start")
    raise SystemExit("no free X display number for Xvfb")


def strace_wrapper(app: str, out: Path, label: str) -> Path:
    """A launcher that logs every connect() of the app and all its child processes."""
    w = out / f"launch-{label}.sh"
    log = out / f"connect-{label}"
    w.write_text("#!/bin/sh\n"
                 f"exec strace -f -qq -e trace=connect -e signal=none -o {shlex.quote(str(log))}-$$.log {shlex.quote(app)} \"$@\"\n",
                 encoding="utf-8")
    w.chmod(0o755)
    return w


INET = re.compile(r"connect\(\d+, \{sa_family=AF_INET6?, sin6?_port=htons\((\d+)\), .*?(?:inet_addr\(\"([^\"]+)\"\)|inet_pton\(AF_INET6, \"([^\"]+)\")")


def connect_report(out: Path, label: str) -> dict:
    """Every network connect() the app made: loopback is allowed except DNS (port 53)."""
    attempts: list[str] = []
    inet = 0
    for f in sorted(out.glob(f"connect-{label}-*.log")):
        for ln in f.read_text(errors="replace").splitlines():
            m = INET.search(ln)
            if not m:
                continue
            inet += 1
            port, v4, v6 = m.group(1), m.group(2), m.group(3)
            addr = v4 or v6 or ""
            loop = addr.startswith("127.") or addr in ("::1", "::ffff:127.0.0.1")
            if not loop or port == "53":
                attempts.append(ln.split(" ", 1)[1][:200])
    return {"logs": len(list(out.glob(f"connect-{label}-*.log"))), "inet_connects": inet,
            "internet_or_dns_attempts": attempts[:50], "attempt_count": len(attempts)}


def namespace_cmd(flags: list[str], user_cmd: list[str]) -> list[str]:
    """Root creates the namespaces, hides .pixi and (with --net) brings up loopback; then the
    command runs as this user with a minimal environment."""
    pixi = ROOT / ".pixi"
    inner = ["set -e", f"mount -t tmpfs -o size=1m,mode=0755 tmpfs {shlex.quote(str(pixi))}"]
    if "--net" in flags:
        inner.insert(1, "ip link set lo up")
    inner.append("exec " + " ".join(shlex.quote(a) for a in user_cmd))
    return ["sudo", "unshare", *flags, "--fork", "--", "sh", "-c", "; ".join(inner)]


def run_sessions(app: str, mode: str, label: str, out: Path, display: str, expected: dict, exports: Path) -> dict:
    workspace = Path(tempfile.mkdtemp(prefix=f"solvor-linux-{label}-{mode}-"))
    user = getpass.getuser()
    home = str(Path.home())
    cargo_bin = str(Path.home() / ".cargo" / "bin")
    app_launch = str(strace_wrapper(app, out, f"{label}-{mode}")) if mode == "offline" else app
    env = {"HOME": home, "USER": user, "LOGNAME": user, "PATH": f"/usr/local/bin:/usr/bin:/bin:{cargo_bin}",
           "DISPLAY": display, "LANG": os.environ.get("LANG", "C.UTF-8"), "SOLVOR_EXPORT_DIR": str(exports),
           "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")}
    if os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        env["DBUS_SESSION_BUS_ADDRESS"] = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    if app.endswith(".AppImage"):
        # FUSE cannot mount inside the gate's mount namespace; the AppImage runtime then extracts
        # itself instead (the same as starting it with --appimage-extract-and-run).
        env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    runner = [SYSTEM_PY, str(HERE / "linux_sessions.py"), "--app", app_launch, "--mode", mode, "--workspace", str(workspace),
              "--out", str(out), "--expected", json.dumps(expected), "--label", label]
    as_user = ["setpriv", f"--reuid={os.getuid()}", f"--regid={os.getgid()}", "--init-groups",
               "env", "-i", *[f"{k}={v}" for k, v in env.items()], *runner]
    cmd = namespace_cmd(["--net", "--mount"], as_user)
    pixi = ROOT / ".pixi"
    t0 = time.time()
    r = subprocess.run(cmd, cwd="/")
    res_file = out / f"sessions-{label}-{mode}.json"
    result = json.loads(res_file.read_text()) if res_file.exists() else {"passed": False, "error": "no session result"}
    result.update(exit=r.returncode, seconds=round(time.time() - t0, 1),
                  isolation={"network": "own network namespace, loopback only",
                             "build_environment": f"{pixi} hidden by an empty tmpfs", "env": "env -i (minimal)"})
    result["network_attempts"] = connect_report(out, f"{label}-{mode}")
    result["passed"] = bool(result.get("passed")) and result["network_attempts"]["attempt_count"] == 0 \
        and result["network_attempts"]["logs"] > 0
    shutil.rmtree(workspace, ignore_errors=True)
    return result


HEX = re.compile(r'"((?:\\x[0-9a-f]{2})+)"')
HOST = re.compile(r"^[a-z0-9_-]+(\.[a-z0-9_-]+)+$")


def dns_names(trace: Path) -> list[str]:
    """Host names in the DNS queries the app sent (decoded from `strace -xx` buffers)."""
    names: set[str] = set()
    for blob in HEX.findall(trace.read_text(errors="replace") if trace.exists() else ""):
        b = bytes.fromhex(blob.replace("\\x", ""))
        # A standard query: QR=0, opcode 0, one question, no answers or authority records.
        if (len(b) < 17 or b[2] & 0xF8 or int.from_bytes(b[4:6], "big") != 1
                or int.from_bytes(b[6:8], "big") or int.from_bytes(b[8:10], "big")):
            continue
        i, labels = 12, []
        while i < len(b) and 0 < b[i] < 64 and len(labels) < 30:
            labels.append(b[i + 1:i + 1 + b[i]].decode("ascii", "replace"))
            i += 1 + b[i]
        name = ".".join(labels).lower()
        if i + 5 <= len(b) and b[i] == 0 and labels and HOST.match(name):
            names.add(name)
    return sorted(names)


ONLINE_HOSTS = {"basemap": "tiles.openfreemap.org", "search": "photon.komoot.io", "routing": "valhalla1.openstreetmap.de"}


def online_check(app: str, label: str, out: Path, display: str) -> dict:
    """Start the app as a person would (no WebDriver), online, and drive it with xdotool."""
    tmp = Path(tempfile.mkdtemp(prefix=f"solvor-linux-{label}-online-"))
    data_home = tmp / "data"  # the default workspace location, under a temporary XDG_DATA_HOME
    exports = tmp / "exports"
    trace = out / f"online-{label}.strace"
    trace.unlink(missing_ok=True)
    user = getpass.getuser()
    env = {"HOME": str(Path.home()), "USER": user, "LOGNAME": user, "PATH": "/usr/local/bin:/usr/bin:/bin",
           "DISPLAY": display, "LANG": os.environ.get("LANG", "C.UTF-8"), "XDG_DATA_HOME": str(data_home),
           "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"),
           "SOLVOR_NO_TOUR": "1", "SOLVOR_EXPORT_DIR": str(exports)}
    if app.endswith(".AppImage"):
        env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    user_cmd = ["setpriv", f"--reuid={os.getuid()}", f"--regid={os.getgid()}", "--init-groups", "env", "-i",
                *[f"{k}={v}" for k, v in env.items()],
                "strace", "-f", "-qq", "-xx", "-s", "512", "-e", "trace=connect,sendto,sendmmsg", "-e", "signal=none",
                "-o", str(trace), app]
    log = open(out / f"online-{label}-app.log", "w", encoding="utf-8")
    proc = subprocess.Popen(namespace_cmd(["--mount"], user_cmd), stdout=log, stderr=subprocess.STDOUT, cwd="/")
    xenv = {"DISPLAY": display, "PATH": "/usr/bin:/bin"}
    shots: list[str] = []
    steps: list[dict] = []

    def x(*args: str) -> None:
        subprocess.run(["xdotool", *args], env=xenv, check=True, timeout=60)

    def shot(name: str) -> None:
        f = out / f"{label}-online-{name}.png"
        subprocess.run(["import", "-window", "root", str(f)], env=xenv, timeout=60)
        shots.append(f.name)

    def step(name: str, fn, wait: float) -> None:
        try:
            fn()
            time.sleep(wait)
            shot(name)
            steps.append({"step": name, "ok": True})
        except Exception as e:  # noqa: BLE001
            steps.append({"step": name, "ok": False, "error": str(e)[:300]})

    try:
        r = subprocess.run(["xdotool", "search", "--sync", "--onlyvisible", "--name", "Solvor GIS"], env=xenv,
                           capture_output=True, text=True, timeout=120)
        steps.append({"step": "window", "ok": r.returncode == 0})
        time.sleep(8)
        shot("01-start")
        step("02-example-online-basemap", lambda: x("mousemove", "229", "310", "click", "1"), 20)
        step("03-search-paris", lambda: (x("mousemove", "733", "21", "click", "1"), time.sleep(0.5),
                                         x("type", "--delay", "60", "Gare du Nord Paris")), 10)
        step("04-paris", lambda: x("key", "Return"), 15)
        step("05-directions-online", lambda: (
            x("mousemove", "1504", "64", "click", "1"), time.sleep(2),
            x("mousemove", "1402", "327", "click", "1"), time.sleep(0.3), x("type", "--delay", "50", "48.8584, 2.2945"),
            time.sleep(2), x("key", "Return"), time.sleep(1),
            x("mousemove", "1402", "433", "click", "1"), time.sleep(0.3), x("type", "--delay", "50", "48.8809, 2.3553"),
            time.sleep(2), x("key", "Return"), time.sleep(1),
            x("mousemove", "1264", "742", "click", "1")), 20)
    finally:
        subprocess.run(["pkill", "-TERM", "-u", user, "-x", "solvor-desktop"], capture_output=True)
        try:
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            subprocess.run(["sudo", "kill", str(proc.pid)], capture_output=True)
        log.close()
    gdal_https = gdal_https_check(app, label, out, display)
    names = dns_names(trace)
    used = {k: h in names for k, h in ONLINE_HOSTS.items()}
    ws = data_home / "dev.solvor.desktop" / "workspace"
    result = {"steps": steps, "screenshots": shots, "dns_names": names, "online_services_used": used,
              "default_workspace": {"path": "$XDG_DATA_HOME/dev.solvor.desktop/workspace", "created": ws.is_dir()},
              "isolation": {"network": "host network", "build_environment": f"{ROOT / '.pixi'} hidden by an empty tmpfs",
                            "env": "env -i (minimal), no WebDriver"}}
    result["gdal_https"] = gdal_https
    result["passed"] = all(s_["ok"] for s_ in steps) and all(used.values()) and ws.is_dir() and gdal_https["passed"]
    shutil.rmtree(tmp, ignore_errors=True)
    return result


def gdal_https_check(app: str, label: str, out: Path, display: str) -> dict:
    """GDAL reads public COGs over HTTPS in the installed app (native raster tiles, `--proof`).

    The bundled libcurl was built with the CA bundle path of the build machine's pixi
    environment; with .pixi hidden this passes only if the app points GDAL at the system
    certificates (src-tauri/src/tiles.rs)."""
    sys.path.insert(0, str(ROOT / "tests" / "proofs"))
    import shell_proof  # noqa: E402

    scenario = shell_proof.write_inputs()["online"]
    report = out / f"online-{label}-gdal-proof.json"
    report.unlink(missing_ok=True)
    ws = Path(tempfile.mkdtemp(prefix=f"solvor-linux-{label}-proof-"))
    user = getpass.getuser()
    env = {"HOME": str(Path.home()), "USER": user, "PATH": "/usr/bin:/bin", "DISPLAY": display,
           "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"), "SOLVOR_WORKSPACE_DIR": str(ws)}
    if app.endswith(".AppImage"):
        env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    user_cmd = ["setpriv", f"--reuid={os.getuid()}", f"--regid={os.getgid()}", "--init-groups", "env", "-i",
                *[f"{k}={v}" for k, v in env.items()], app, "--proof", str(scenario), "--out", str(report), "--exit"]
    try:
        subprocess.run(namespace_cmd(["--mount"], user_cmd), timeout=300, capture_output=True, cwd="/")
    except subprocess.TimeoutExpired:
        pass
    shutil.rmtree(ws, ignore_errors=True)
    if not report.exists():
        return {"passed": False, "error": "no proof report"}
    d = json.loads(report.read_text())
    files = d["rust"].get("gdalNetwork", {}).get("handlers", {}).get("vsicurl", {}).get("files", {})
    got = {f: v.get("methods", {}).get("GET", {}).get("downloaded_bytes", 0) for f, v in files.items()}
    https = sorted({f.split("/")[4] for f, b in got.items() if f.startswith("/vsicurl/https://") and b > 0})
    return {"tile_requests": d["rust"]["tileRequests"], "tile_bytes": d["rust"]["tileBytes"], "https_hosts_read": https,
            "https_bytes": sum(got.values()),
            "webview_passed": d["webview"].get("passed"),
            "passed": d["rust"]["tileRequests"] > 0 and bool(https) and bool(d["webview"].get("passed"))}


def check_exports(exports: Path) -> dict:
    from osgeo import gdal
    from pypdf import PdfReader

    gdal.UseExceptions()
    out: dict = {}
    pdfs, pngs = sorted(exports.glob("*.pdf")), sorted(exports.glob("*.png"))
    if pdfs:
        rd = PdfReader(str(pdfs[-1]))
        box = rd.pages[0].mediabox
        out["pdf"] = {"file": pdfs[-1].name, "pages": len(rd.pages), "width_mm": round(float(box.width) / 72 * 25.4, 1),
                      "height_mm": round(float(box.height) / 72 * 25.4, 1),
                      "text_has_title": "Linux desktop gate" in (rd.pages[0].extract_text() or "")}
    if pngs:
        ds = gdal.Open(str(pngs[-1]))
        b = ds.GetRasterBand(1).ComputeRasterMinMax(False)
        out["png"] = {"file": pngs[-1].name, "width": ds.RasterXSize, "height": ds.RasterYSize, "bands": ds.RasterCount,
                      "band1_min_max": list(b)}
    out["passed"] = bool(pdfs and pngs and out["pdf"]["pages"] == 1 and abs(out["pdf"]["width_mm"] - 297) < 1
                         and out["pdf"]["text_has_title"] and out["png"]["width"] > 1000 and out["png"]["band1_min_max"][0] < out["png"]["band1_min_max"][1])
    return out


def run_gate(app: str, label: str, online: bool = True, offline: bool = True, out: Path = EVIDENCE) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    for old in list(out.glob(f"connect-{label}-*.log")) + list(out.glob(f"sessions-{label}-*.json")):
        old.unlink()
    display, xvfb = start_xvfb()
    expected = expected_values(appimage=app.endswith(".AppImage"))
    evidence: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "label": label, "app": app,
                      "display": f"{display} (Xvfb {SCREEN[0]}x{SCREEN[1]}, started by the gate)", "expected": expected}
    try:
        if offline:
            exports = out / f"exports-{label}"
            shutil.rmtree(exports, ignore_errors=True)
            exports.mkdir(parents=True)
            exports.chmod(0o777)
            evidence["offline"] = run_sessions(app, "offline", label, out, display, expected, exports)
            evidence["exports"] = check_exports(exports)
        if online:
            evidence["online"] = online_check(app, label, out, display)
    finally:
        xvfb.terminate()
    evidence["passed"] = all(evidence[k].get("passed") for k in ("offline", "exports", "online") if k in evidence)
    write_json(out / f"gate-{label}.json", evidence)
    return evidence


def main() -> int:
    if not sys.platform.startswith("linux"):
        raise SystemExit("the Linux desktop gate runs on Linux; Windows uses pixi run gate-core")
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", default="/usr/bin/solvor-desktop", help="installed binary (the .deb puts it in /usr/bin)")
    ap.add_argument("--appimage", default=None, help="also run the gate on this AppImage")
    ap.add_argument("--label", default="deb")
    ap.add_argument("--no-online", action="store_true")
    ap.add_argument("--no-offline", action="store_true")
    a = ap.parse_args()
    runs = []
    if Path(a.app).exists():
        runs.append(run_gate(a.app, a.label, online=not a.no_online, offline=not a.no_offline))
    else:
        print(f"{a.app} is not installed; install the .deb first (pixi run package-desktop does)", flush=True)
    if a.appimage:
        runs.append(run_gate(str(Path(a.appimage).resolve()), "appimage", online=not a.no_online, offline=not a.no_offline))
    if not runs:
        return 1
    summary = {r["label"]: {"passed": r["passed"], **{k: r[k].get("passed") for k in ("offline", "exports", "online") if k in r}} for r in runs}
    write_json(EVIDENCE / "gate.json", {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "runs": summary,
                                        "passed": all(r["passed"] for r in runs)})
    print(json.dumps(summary, indent=1))
    return 0 if all(r["passed"] for r in runs) else 1


if __name__ == "__main__":
    raise SystemExit(main())
