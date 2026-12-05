"""Linux desktop packages: build, bundle, install, test offline and online, uninstall.

    pixi run package-desktop [--skip-build] [--no-install-test] [--no-online]

Called by apps/desktop/package.py on Linux. Produces a .deb and an AppImage (x86_64) under
target/release/bundle/{deb,appimage}/:

1. `tauri build --no-bundle` in the native environment (the binary's RUNPATH points at
   usr/lib/Solvor GIS/native/lib, see src-tauri/build.rs).
2. scripts/native_bundle.py walks the binary's library closure: pixi GDAL/PROJ/GEOS and their
   dependencies ship in native/lib; libraries the system WebKitGTK/GTK stack already loads are
   used from the system when they provide every symbol needed, and pinned or isolated otherwise.
   GDAL data and proj.db ship in native/share.
3. `tauri bundle --bundles deb,appimage` with the resources: native/, the signed example data set
   (data/<id>/<version>/) and the routing worker (routing/bin, routing/lib). With the updater key
   (~/.solvor-build/keys/updater.key) the AppImage gets a signed update artifact (.sig).
4. Checks of the packages' contents, then (unless --no-install-test) `apt install` of the .deb,
   the Linux desktop gate (tests/gates/core/linux_desktop.py) on the installed app and on the
   AppImage, offline in a network namespace and online, and `apt remove`, checking that nothing
   of the package is left and that the user's projects are kept.
Writes .build/evidence/linux/package.json.
"""

from __future__ import annotations

import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from native_bundle import Elf, ldd  # noqa: E402
from nativeenv import native_env  # noqa: E402
from toolenv import BUILD_ROOT, desktop_dataset_root as dataset_root, sha256_file, target_triple, write_json  # noqa: E402

TAURI = ROOT / "apps" / "desktop" / "src-tauri"
NATIVE = TAURI / "native"
UPDATER_KEY = BUILD_ROOT / "keys" / "updater.key"
EVIDENCE = ROOT / ".build" / "evidence" / "linux" / "package.json"
CONF = json.loads((TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
PRODUCT, VERSION = CONF["productName"], CONF["version"]
EXE = ROOT / "target" / "release" / "solvor-desktop"
BUNDLE = ROOT / "target" / "release" / "bundle"
INSTALL_DIR = Path("/usr/lib") / PRODUCT  # Tauri's resource folder for a .deb
WORKSPACE = Path.home() / ".local" / "share" / CONF["identifier"]


def sh(cmd: list, **kw) -> subprocess.CompletedProcess:
    print("+", " ".join(str(c) for c in cmd), flush=True)
    return subprocess.run([str(c) for c in cmd], **kw)


def config_override(*, appimage: bool) -> Path:
    resources: dict[str, str] = {}
    for p in sorted(NATIVE.rglob("*")):
        if p.is_file():
            resources[p.as_posix()] = f"native/{p.relative_to(NATIVE).as_posix()}"
    # AppImage serves files from its compressed filesystem. Debian extracts its payload to disk.
    ds = dataset_root(prefer_plain=appimage)
    for p in sorted(ds.rglob("*")):
        if p.is_file():
            resources[p.as_posix()] = f"data/{ds.parent.name}/{ds.name}/{p.relative_to(ds).as_posix()}"
    worker = ROOT / "workers" / "routing" / "dist" / target_triple()
    if not (worker / "bin" / "solvor-routing-worker").exists():
        raise SystemExit(f"routing worker not built ({worker}): pixi run -e routing python workers/routing/build.py")
    # bin/ and lib/ keep the worker's RUNPATH ($ORIGIN/../lib); `routing::worker_exe` looks in
    # usr/lib/Solvor GIS/routing/bin.
    for sub in ("bin", "lib"):
        for p in sorted((worker / sub).iterdir()):
            if p.is_file():
                resources[p.as_posix()] = f"routing/{sub}/{p.name}"
    cfg: dict = {"bundle": {"resources": resources}}
    if not UPDATER_KEY.exists():
        cfg["bundle"]["createUpdaterArtifacts"] = False
    kind = "appimage" if appimage else "deb"
    out = BUILD_ROOT / f"tauri-package-override-linux-{kind}.json"
    out.write_text(json.dumps(cfg, indent=1))
    return out


def readelf(path: Path, *flags: str) -> str:
    return subprocess.run(["readelf", *flags, "-W", str(path)], capture_output=True, text=True, check=True).stdout


def binary_checks(exe: Path) -> dict:
    """The packaged binary: where it looks for libraries, and one SQLite (see scripts/nativeenv.py)."""
    dyn = readelf(exe, "-d")
    needed = [ln.split("[", 1)[1].rstrip("]") for ln in dyn.splitlines() if "(NEEDED)" in ln]
    runpath = next((ln.split("[", 1)[1].rstrip("]") for ln in dyn.splitlines() if "RUNPATH" in ln or "(RPATH)" in ln), "")
    exported_sqlite = [ln.split()[-1] for ln in readelf(exe, "--dyn-syms").splitlines()
                       if " sqlite3_" in ln and " UND " not in ln]
    return {"needed": needed, "runpath": runpath, "exported_sqlite_symbols": len(exported_sqlite),
            "ok": f"$ORIGIN/../lib/{PRODUCT}/native/lib" in runpath and not exported_sqlite}


def appimage_dependency_probe(shims: Path) -> None:
    manifest = json.loads((NATIVE / "bundle-manifest.json").read_text(encoding="utf-8"))
    if not manifest["pinned"]:
        return
    pinned = shims / "pinned-libraries"
    pinned.mkdir()
    for name in manifest["pinned"]:
        (pinned / name).symlink_to(NATIVE / "lib" / name)
    # Resolve same-soname dependencies to the compatible bundled build when linuxdeploy
    # examines system GTK libraries. Keep the system loader environment for other tools.
    wrapper = shims / "ldd"
    wrapper.write_text(f'#!/bin/sh\nLD_LIBRARY_PATH={shlex.quote(str(pinned))}${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}} '
                       'exec /usr/bin/ldd "$@"\n', encoding="utf-8")
    wrapper.chmod(0o755)


def deb_contents(deb: Path) -> dict:
    info = subprocess.run(["dpkg-deb", "-f", str(deb)], capture_output=True, text=True, check=True).stdout
    listing = subprocess.run(["dpkg-deb", "-c", str(deb)], capture_output=True, text=True, check=True).stdout.splitlines()
    files = {"/" + ln.split(None, 5)[5].lstrip("./"): ln.split()[0] for ln in listing if not ln.startswith("d")}
    res = f"/usr/lib/{PRODUCT}"
    ds = dataset_root(prefer_plain=False)
    want = {
        "binary": "/usr/bin/solvor-desktop",
        "libgdal": f"{res}/native/lib/" + next(p.name for p in (NATIVE / "lib").glob("libgdal.so.*")),
        "proj_db": f"{res}/native/share/proj/proj.db",
        "gdal_data": f"{res}/native/share/gdal/gdalvrt.xsd",
        "dataset_catalog": f"{res}/data/{ds.parent.name}/{ds.name}/catalog.json",
        "routing_worker": f"{res}/routing/bin/solvor-routing-worker",
        "desktop_entry": "/usr/share/applications/Solvor GIS.desktop",
    }
    present = {k: v in files for k, v in want.items()}
    fields = dict(ln.split(": ", 1) for ln in info.splitlines() if ": " in ln and not ln.startswith(" "))
    return {"file": deb.name, "bytes": deb.stat().st_size, "sha256": sha256_file(deb), "package": fields.get("Package"),
            "version": fields.get("Version"), "depends": fields.get("Depends"), "installed_size_kib": fields.get("Installed-Size"),
            "files": len(files), "present": present, "worker_mode": files.get(want["routing_worker"]),
            "ok": all(present.values()) and (files.get(want["routing_worker"], "")[3:4] == "x")}


def appimage_contents(app: Path) -> dict:
    out = BUILD_ROOT / "appimage-extract"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    subprocess.run([str(app), "--appimage-extract"], cwd=out, capture_output=True, check=True)
    root = out / "squashfs-root"
    res = root / "usr" / "lib" / PRODUCT
    ds = dataset_root()
    present = {
        "binary": (root / "usr" / "bin" / "solvor-desktop").is_file(),
        "libgdal": any((res / "native" / "lib").glob("libgdal.so.*")),
        "proj_db": (res / "native" / "share" / "proj" / "proj.db").is_file(),
        "dataset_catalog": (res / "data" / ds.parent.name / ds.name / "catalog.json").is_file(),
        "routing_worker": os.access(res / "routing" / "bin" / "solvor-routing-worker", os.X_OK),
        "webkit_helpers": any(root.rglob("WebKitWebProcess")),
    }
    program = root / "usr" / "bin" / "solvor-desktop"
    exe = binary_checks(program)
    manifest = json.loads((res / "native" / "bundle-manifest.json").read_text(encoding="utf-8"))
    resolved = ldd(program, {"PATH": "/usr/bin:/bin"})
    elf = Elf()
    pins = {name: name in resolved and resolved[name] is not None
            and elf.defined(resolved[name]) == elf.defined(res / "native" / "lib" / name)
            for name in manifest["pinned"]}
    sig = app.with_name(app.name + ".sig")
    size = sum(p.stat().st_size for p in root.rglob("*") if p.is_file() and not p.is_symlink())
    shutil.rmtree(out, ignore_errors=True)
    return {"file": app.name, "bytes": app.stat().st_size, "sha256": sha256_file(app), "extracted_bytes": size,
            "present": present, "binary": exe, "pinned_libraries": pins,
            "update_signature": sig.name if sig.exists() else None, "ok": all(present.values()) and all(pins.values())}


def installed_checks() -> dict:
    exe = Path("/usr/bin/solvor-desktop")
    env = {"PATH": "/usr/bin:/bin"}
    out = subprocess.run(["ldd", str(exe)], capture_output=True, text=True, env=env).stdout
    missing = [ln.strip() for ln in out.splitlines() if "not found" in ln]
    # ldd prints the RUNPATH as expanded ("/usr/bin/../lib/Solvor GIS/..."): normalise before comparing.
    resolved = {ln.split("=>")[0].strip(): os.path.normpath(ln.split("=>")[1].split(" (")[0].strip())
                for ln in out.splitlines() if "=>" in ln}
    from_bundle = sorted(n for n, t in resolved.items() if t.startswith(str(INSTALL_DIR) + "/"))
    worker = INSTALL_DIR / "routing" / "bin" / "solvor-routing-worker"
    wout = subprocess.run(["ldd", str(worker)], capture_output=True, text=True, env=env).stdout
    return {"binary": exe.exists(), "missing_libraries": missing, "libraries_from_package": len(from_bundle),
            "libgdal_from_package": any(n.startswith("libgdal") for n in from_bundle),
            "worker_executable": os.access(worker, os.X_OK),
            "worker_missing_libraries": [ln.strip() for ln in wout.splitlines() if "not found" in ln],
            "build_env_paths": [ln.strip() for ln in (out + wout).splitlines() if "/.pixi/" in ln],
            "ok": exe.exists() and not missing and any(n.startswith("libgdal") for n in from_bundle)
            and os.access(worker, os.X_OK) and "not found" not in wout and "/.pixi/" not in out + wout}


def package_name(deb: Path) -> str:
    return subprocess.run(["dpkg-deb", "-f", str(deb), "Package"], capture_output=True, text=True, check=True).stdout.strip()


def compress_deb(deb: Path) -> None:
    """Repack Tauri's root-owned payload with XZ and retain the Debian control files."""
    with tempfile.TemporaryDirectory(prefix="solvor-deb-", dir=deb.parent) as staging:
        directory = Path(staging)
        contents = directory / "contents"
        packed = directory / deb.name
        sh(["dpkg-deb", "--raw-extract", deb, contents], check=True)
        sh(["dpkg-deb", "--root-owner-group", "--no-uniform-compression", "-Zxz", "-z6",
            "--build", contents, packed], check=True)
        packed.replace(deb)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--no-install-test", action="store_true")
    ap.add_argument("--no-online", action="store_true", help="skip the online part of the gate")
    ap.add_argument("--no-appimage-test", action="store_true")
    args = ap.parse_args()
    env = native_env()
    evidence: dict = {"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "version": VERSION, "target": target_triple()}
    if UPDATER_KEY.exists():
        env["TAURI_SIGNING_PRIVATE_KEY"] = str(UPDATER_KEY)
        env["TAURI_SIGNING_PRIVATE_KEY_PASSWORD"] = ""
    pnpm = shutil.which("pnpm", path=env["PATH"])

    if not args.skip_build:
        t0 = time.time()
        sh([pnpm, "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], check=True, env=env, cwd=ROOT)
        sh([sys.executable, ROOT / "scripts" / "native_bundle.py", "--exe", EXE, "--patch-exe"], check=True, env=env)
        # Bundle with the system toolchain only: the AppImage tool (linuxdeploy and its GTK plugin)
        # resolves libraries and asks pkg-config for GTK/GIO folders itself, and must find the
        # bundled libraries through the binary's RUNPATH and the system's for the rest, never the
        # pixi environment (whose bin/ comes last on PATH, for node and pnpm only).
        keep = ("HOME", "USER", "LOGNAME", "LANG", "TERM", "TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD")
        benv = {k: v for k, v in env.items() if k in keep}
        shims = BUILD_ROOT / "bundle-shims"
        shutil.rmtree(shims, ignore_errors=True)
        shims.mkdir(parents=True)
        for tool in ("node", "pnpm"):
            (shims / tool).symlink_to(shutil.which(tool, path=env["PATH"]))
        appimage_dependency_probe(shims)
        cargo = Path(shutil.which("cargo", path=env["PATH"]) or Path.home() / ".cargo" / "bin" / "cargo").parent
        benv["PATH"] = os.pathsep.join([str(shims), "/usr/local/bin", "/usr/bin", "/bin", str(cargo)])
        pnpm = str(shims / "pnpm")
        for kind in ("deb", "appimage"):
            shutil.rmtree(BUNDLE / kind, ignore_errors=True)
            override = config_override(appimage=kind == "appimage")
            sh([pnpm, "--filter", "@solvor/desktop", "run", "tauri", "bundle", "--bundles", kind, "--config", override],
               check=True, env=benv, cwd=ROOT)

    deb = sorted((BUNDLE / "deb").glob("*.deb"))[-1]
    if not args.skip_build:
        compress_deb(deb)
        evidence["build_seconds"] = round(time.time() - t0, 1)
    appimage = sorted((BUNDLE / "appimage").glob("*.AppImage"))[-1]
    evidence["binary"] = binary_checks(EXE)
    evidence["deb"] = deb_contents(deb)
    evidence["appimage"] = appimage_contents(appimage)
    evidence["native_bundle"] = {k: v for k, v in json.loads((NATIVE / "bundle-manifest.json").read_text()).items()
                                 if k in ("pinned", "isolated_symbols", "total_bytes")}
    ok = evidence["binary"]["ok"] and evidence["deb"]["ok"] and evidence["appimage"]["ok"]

    if not args.no_install_test:
        sys.path.insert(0, str(ROOT / "tests" / "gates" / "core"))
        import linux_desktop  # noqa: E402

        pkg = package_name(deb)
        # A project the user made before must survive an upgrade and the uninstall.
        marker = WORKSPACE / "workspace" / "keep-me.txt"
        marker.parent.mkdir(parents=True, exist_ok=True)
        marker.write_text("projects in the data folder are kept when the app is removed\n", encoding="utf-8")
        t0 = time.time()
        r = sh(["sudo", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "--reinstall", str(deb)])
        evidence["install"] = {"exit": r.returncode, "seconds": round(time.time() - t0, 1), "package": pkg,
                               "installed_bytes": sum(p.stat().st_size for p in INSTALL_DIR.rglob("*") if p.is_file()),
                               **installed_checks()}
        gate = linux_desktop.run_gate("/usr/bin/solvor-desktop", "deb", online=not args.no_online)
        evidence["gate_deb"] = {k: gate[k].get("passed") for k in ("offline", "exports", "online") if k in gate}
        evidence["gate_deb"]["passed"] = gate["passed"]
        if not args.no_appimage_test:
            gate = linux_desktop.run_gate(str(appimage), "appimage", online=not args.no_online)
            evidence["gate_appimage"] = {k: gate[k].get("passed") for k in ("offline", "exports", "online") if k in gate}
            evidence["gate_appimage"]["passed"] = gate["passed"]
        r = sh(["sudo", "DEBIAN_FRONTEND=noninteractive", "apt-get", "remove", "-y", pkg])
        status = subprocess.run(["dpkg-query", "-W", "-f=${Status}", pkg], capture_output=True, text=True).stdout
        residual = [str(p) for p in (INSTALL_DIR.rglob("*") if INSTALL_DIR.exists() else []) if p.is_file()]
        evidence["uninstall"] = {"exit": r.returncode, "dpkg_status": status or "not installed",
                                 "binary_removed": not Path("/usr/bin/solvor-desktop").exists(),
                                 "residual_files": len(residual), "residual_sample": residual[:10],
                                 "user_workspace_kept": marker.exists()}
        marker.unlink(missing_ok=True)
        ok = ok and evidence["install"]["exit"] == 0 and evidence["install"]["ok"] and evidence["gate_deb"]["passed"]
        ok = ok and evidence.get("gate_appimage", {"passed": True})["passed"]
        ok = ok and evidence["uninstall"]["binary_removed"] and evidence["uninstall"]["residual_files"] == 0
        ok = ok and evidence["uninstall"]["user_workspace_kept"]
    evidence["passed"] = bool(ok)
    write_json(EVIDENCE, evidence)
    print(json.dumps(evidence, indent=1)[:6000])
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
