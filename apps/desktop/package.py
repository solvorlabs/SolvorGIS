"""Build, test-sign, install and smoke-test the desktop installer on this OS.

    pixi run package-desktop [--skip-build] [--no-install-test]

Windows: NSIS per-user installer with the native GDAL/PROJ core bundle placed next
to the executable, Authenticode test signature on the app binary and the installer, then a
silent install into a temporary directory and the online + offline shell proofs run from the
*installed* binary with a PATH that contains only Windows system directories.
The signed public data set is bundled as a resource, and the offline core-workspace workflow
(tests/e2e/desktop.spec.ts, two sessions) runs against the installed app.
Writes .build/evidence/proofs/installer.json and .build/evidence/core/installed-desktop.json.

Linux: a .deb and an AppImage, installed and tested offline and online (package_linux.py).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "tests" / "proofs"))
from nativeenv import native_env  # noqa: E402
from toolenv import BUILD_ROOT, sha256_file, write_json  # noqa: E402

TAURI = ROOT / "apps" / "desktop" / "src-tauri"
NATIVE = TAURI / "native"
KEYS = BUILD_ROOT / "keys"
EVIDENCE = ROOT / ".build" / "evidence" / "proofs" / "installer.json"
INSTALLED_EVIDENCE = ROOT / ".build" / "evidence" / "core" / "installed-desktop.json"


def dataset_root() -> Path:
    p = ROOT / ".build" / "datasets" / "solvor-delft"
    return p / (p / "current").read_text().strip()


def ensure_test_certificate(env: dict) -> Path:
    pfx = KEYS / "test-signing.pfx"
    if pfx.exists():
        return pfx
    KEYS.mkdir(parents=True, exist_ok=True)
    openssl = shutil.which("openssl", path=env["PATH"])
    cnf = KEYS / "openssl-test-signing.cnf"
    cnf_lines = ["[req]", "distinguished_name = dn", "prompt = no", "[dn]",
                 "CN = Solvor GIS Test Signing (NOT TRUSTED)", "O = Solvor GIS"]
    cnf.write_text("\n".join(cnf_lines) + "\n", encoding="utf-8")
    env = dict(env, OPENSSL_CONF=str(cnf))
    key, crt = KEYS / "test-signing.key", KEYS / "test-signing.crt"
    subprocess.run([openssl, "req", "-x509", "-newkey", "rsa:3072", "-sha256", "-days", "365", "-nodes",
                    "-keyout", str(key), "-out", str(crt), "-subj", "/CN=Solvor GIS Test Signing (NOT TRUSTED)/O=Solvor GIS",
                    "-addext", "extendedKeyUsage=codeSigning", "-addext", "keyUsage=critical,digitalSignature"],
                   check=True, env=env)
    subprocess.run([openssl, "pkcs12", "-export", "-out", str(pfx), "-inkey", str(key), "-in", str(crt),
                    "-passout", "pass:solvor-test", "-certpbe", "AES-256-CBC", "-keypbe", "AES-256-CBC",
                    "-macalg", "SHA256"], check=True, env=env)
    return pfx


UPDATER_KEY = KEYS / "updater.key"


JP2_PROBE = r"""
import ctypes, json, os, sys
d, path = sys.argv[1], sys.argv[2]
os.add_dll_directory(d)
g = ctypes.CDLL(os.path.join(d, "gdal.dll"))
g.GDALAllRegister()
g.GDALGetDriverByName.restype = ctypes.c_void_p
g.GDALGetDriverByName.argtypes = [ctypes.c_char_p]
g.GDALOpen.restype = ctypes.c_void_p
g.GDALOpen.argtypes = [ctypes.c_char_p, ctypes.c_int]
g.GDALGetRasterXSize.argtypes = [ctypes.c_void_p]
g.GDALGetRasterYSize.argtypes = [ctypes.c_void_p]
drv = g.GDALGetDriverByName(b"JP2OpenJPEG")
ds = g.GDALOpen(path.encode(), 0)
print(json.dumps({"driver": bool(drv), "opened": bool(ds),
                  "size": [g.GDALGetRasterXSize(ds), g.GDALGetRasterYSize(ds)] if ds else None}))
"""


def jpeg2000_from_install(install_dir: Path, env: dict) -> dict:
    """Load the installed gdal.dll with only the install's plugin folder (as the app does) and open
    a JPEG2000 fixture: proves the plugin and its libraries ship, independent of the build machine."""
    plugins = install_dir / "gdalplugins"
    sample = ROOT / "fixtures" / "large" / "data" / "T31UET_20250404T104641_B01.jp2"
    # The app's own folder is searched first for the plugin's libraries (openjp2.dll lives there);
    # this probe runs from Python's folder, so put the install folder first on PATH to match.
    e = {**env, "PATH": os.pathsep.join([str(install_dir), env.get("PATH", "")]), "GDAL_DRIVER_PATH": str(plugins),
         "GDAL_DATA": str(install_dir / "native" / "share" / "gdal"), "PROJ_DATA": str(install_dir / "native" / "share" / "proj")}
    r = subprocess.run([sys.executable, "-I", "-c", JP2_PROBE, str(install_dir), str(sample)], env=e,
                       capture_output=True, text=True, timeout=120)
    try:
        res = json.loads(r.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError):
        res = {"driver": False, "opened": False, "error": (r.stderr or r.stdout)[-500:]}
    res["plugin_bundled"] = any(plugins.glob("*JP2OpenJPEG*.dll"))
    res["passed"] = bool(res["plugin_bundled"] and res.get("driver") and res.get("opened"))
    return res


def config_override(offline_installer: bool = False) -> Path:
    resources: dict[str, str] = {}
    for p in sorted(NATIVE.rglob("*")):
        if p.is_file() and p.name != "bundle-manifest.json":
            rel = p.relative_to(NATIVE).as_posix()
            resources[p.as_posix()] = rel if p.suffix.lower() == ".dll" else f"native/{rel}"
    resources[(NATIVE / "bundle-manifest.json").as_posix()] = "native/bundle-manifest.json"
    # The signed public data set ships in the installer (data/<id>/<version>/…), so the
    # first launch works offline. `workspace::find_dataset` looks for it under the resource dir.
    ds = dataset_root()
    for p in sorted(ds.rglob("*")):
        if p.is_file():
            resources[p.as_posix()] = f"data/{ds.parent.name}/{ds.name}/{p.relative_to(ds).as_posix()}"
    # The routing worker and its DLLs, in their own folder so its runtime libraries
    # cannot shadow the app's (`routing::worker_exe` looks in <install dir>/routing/).
    sys.path.insert(0, str(ROOT / "scripts"))
    from toolenv import target_triple  # noqa: E402

    worker_bin = ROOT / "workers" / "routing" / "dist" / target_triple() / "bin"
    if not worker_bin.exists():
        raise SystemExit(f"routing worker not built ({worker_bin}): pixi run -e routing python workers/routing/build.py")
    for p in sorted(worker_bin.iterdir()):
        if p.is_file():
            resources[p.as_posix()] = f"routing/{p.name}"
    windows: dict = {"signCommand": {"cmd": sys.executable, "args": [str(ROOT / "apps" / "desktop" / "sign_windows.py"), "%1"]}}
    if offline_installer:
        # The offline installer carries the WebView2 runtime installer, so a machine
        # without WebView2 and without a connection can install.
        windows["webviewInstallMode"] = {"type": "offlineInstaller", "silent": True}
    cfg: dict = {"bundle": {"resources": resources, "windows": windows}}
    if not UPDATER_KEY.exists():
        # Without the updater key (a fresh clone), build without signed update artifacts.
        cfg["bundle"]["createUpdaterArtifacts"] = False
    out = BUILD_ROOT / "tauri-package-override.json"
    out.write_text(json.dumps(cfg, indent=1))
    return out


def signature(path: Path) -> dict:
    ps = ("$s = Get-AuthenticodeSignature -LiteralPath $env:SOLVOR_SIG_PATH; "
          "[pscustomobject]@{status=$s.Status.ToString(); message=$s.StatusMessage; "
          "subject=$s.SignerCertificate.Subject; thumbprint=$s.SignerCertificate.Thumbprint; "
          "timestamped=($null -ne $s.TimeStamperCertificate)} | ConvertTo-Json")
    env = dict(os.environ, SOLVOR_SIG_PATH=str(path))
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True, text=True, env=env)
    return json.loads(out.stdout)


def system_only_env() -> dict:
    sysroot = os.environ.get("SystemRoot", r"C:\Windows")
    keep = {k: v for k, v in os.environ.items() if k.upper() in (
        "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "COMSPEC", "PATHEXT",
        "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS", "USERNAME", "COMPUTERNAME", "HOMEDRIVE", "HOMEPATH",
        "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMDATA", "SYSTEMDRIVE")}
    keep["PATH"] = os.pathsep.join([str(Path(sysroot) / "System32"), sysroot])
    return keep


def dir_size(p: Path) -> int:
    return sum(f.stat().st_size for f in p.rglob("*") if f.is_file())


def main() -> int:
    if sys.platform.startswith("linux"):
        # .deb and AppImage, their install test and the Linux desktop gate (package_linux.py).
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import package_linux  # noqa: E402

        return package_linux.main()
    if sys.platform != "win32":
        raise SystemExit("Packaging is implemented for Windows and Linux; macOS is not done yet (see docs/setup.md)")
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--no-install-test", action="store_true")
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--offline-installer", action="store_true", help="bundle the WebView2 runtime installer")
    args = ap.parse_args()
    env = native_env()
    if UPDATER_KEY.exists():
        # Signed update artifacts (*.sig next to the installer) for the in-app updater.
        env["TAURI_SIGNING_PRIVATE_KEY"] = str(UPDATER_KEY)
        env["TAURI_SIGNING_PRIVATE_KEY_PASSWORD"] = ""
    evidence: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z")}

    if not args.skip_build:
        subprocess.run([sys.executable, str(ROOT / "scripts" / "native_bundle.py")], check=True, env=env)
        ensure_test_certificate(env)
        override = config_override(args.offline_installer)
        pnpm = shutil.which("pnpm", path=env["PATH"])
        t0 = time.time()
        subprocess.run([pnpm, "--filter", "@solvor/desktop", "run", "tauri", "build", "--config", str(override)],
                       check=True, env=env, cwd=ROOT)
        evidence["build_seconds"] = round(time.time() - t0, 1)

    nsis_dir = ROOT / "target" / "release" / "bundle" / "nsis"
    installer = sorted(nsis_dir.glob("*-setup.exe"))[-1]
    evidence["installer"] = {"file": installer.name, "bytes": installer.stat().st_size,
                             "sha256": sha256_file(installer), "signature": signature(installer)}

    if not args.no_install_test:
        import shell_proof  # noqa: E402

        install_dir = Path(tempfile.mkdtemp(prefix="solvor-install-"))
        t0 = time.time()
        subprocess.run([str(installer), "/S", f"/D={install_dir}"], check=True)
        install_s = round(time.time() - t0, 1)
        exe = install_dir / "solvor-desktop.exe"
        if not exe.exists():
            found = list(install_dir.rglob("*.exe"))
            raise SystemExit(f"installed exe not found; files: {found}")
        evidence["install"] = {
            "mode": "NSIS per-user silent install (/S /D=<temp dir>) on the development machine",
            "seconds": install_s, "installed_bytes": dir_size(install_dir),
            "files": len([f for f in install_dir.rglob('*') if f.is_file()]),
            "gdal_dll_next_to_exe": (install_dir / "gdal.dll").exists(),
            "proj_db_bundled": (install_dir / "native" / "share" / "proj" / "proj.db").exists(),
            "dataset_bundled": (install_dir / "data" / dataset_root().parent.name / dataset_root().name / "catalog.json").exists(),
            "routing_worker_bundled": (install_dir / "routing" / "solvor-routing-worker.exe").exists(),
            "exe_signature": signature(exe),
        }
        clean = system_only_env()
        evidence["install"]["jpeg2000"] = jpeg2000_from_install(install_dir, clean)
        inputs = shell_proof.write_inputs()
        results = {}
        for mode in ("online", "offline"):
            runs = [shell_proof.run_once(exe, mode, inputs, 100 + i, clean, 300) for i in range(args.runs)]
            results[mode] = shell_proof.summarize(runs)
        evidence["installed_app_proofs"] = {
            "env": "PATH = Windows system directories only (no pixi/conda/GDAL on PATH)",
            "results": {m: {k: r.get(k) for k in ("runs", "completed", "passed", "errors",
                                                   "startup_ms_process_to_first_idle", "networkBlockCanary",
                                                   "memory_private_mib_after2dLoad", "memory_private_mib_after3d")}
                        for m, r in results.items()}}
        # Offline core-workspace workflow from the installed app: bundled data set only (cwd = install dir,
        # so the development fallback cannot find the repository build), network blocked.
        sys.path.insert(0, str(ROOT / "tests" / "gates" / "core"))
        import gate as core_gate  # noqa: E402

        wf = core_gate.run_offline_workflow(exe, clean, env, dataset_root(), cwd=install_dir)
        installed = {"generated": evidence["generated"], "installer": evidence["installer"]["file"],
                  "dataset": f"{dataset_root().parent.name}/{dataset_root().name}",
                  "dataset_bundled": evidence["install"]["dataset_bundled"],
                  "env": "installed app; PATH = Windows system directories only; network blocked; fresh workspace", **wf}
        write_json(INSTALLED_EVIDENCE, installed)
        evidence["offline_workflow_passed"] = wf["passed"]
        uninstaller = install_dir / "uninstall.exe"
        present = uninstaller.exists()
        code = None
        if present:
            code = subprocess.run([str(uninstaller), "/S"], check=False).returncode
            for _ in range(20):  # the NSIS uninstaller re-spawns itself from %TEMP% and returns early
                time.sleep(1)
                if not (install_dir / "solvor-desktop.exe").exists():
                    break
        residual = [str(p.relative_to(install_dir)) for p in install_dir.rglob("*") if p.is_file()]             if install_dir.exists() else []
        evidence["uninstall"] = {"uninstaller_present": present, "exit_code": code,
                                 "residual_files": len(residual), "residual_sample": residual[:10]}
        shutil.rmtree(install_dir, ignore_errors=True)

    ok = "CN=Solvor GIS Test Signing" in (evidence["installer"]["signature"].get("subject") or "")
    if "installed_app_proofs" in evidence:
        ok = ok and all(r["passed"] == r["runs"] for r in evidence["installed_app_proofs"]["results"].values())
        ok = ok and evidence["uninstall"]["residual_files"] == 0
        ok = ok and evidence["install"]["dataset_bundled"] and evidence["offline_workflow_passed"]
        ok = ok and evidence["install"]["jpeg2000"]["passed"]
    evidence["passed"] = ok
    write_json(EVIDENCE, evidence)
    print(json.dumps(evidence, indent=1)[:5000])
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
