"""Build the Solvor routing worker against a pinned Valhalla source tree.

Usage (from the repository root):
    pixi run -e routing python workers/routing/build.py [--jobs N]

Outputs workers/routing/dist/<target-triple>/ containing the worker executable,
its runtime DLLs/shared libraries and a native bundle manifest.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import (  # noqa: E402
    BUILD_ROOT, conda_prefix, library_prefix, msvc_environment, run, sha256_file, spaceless,
    target_triple, write_json,
)

HERE = Path(__file__).resolve().parent
PIN = json.loads((HERE / "valhalla.pin.json").read_text())


def ensure_source() -> Path:
    src = BUILD_ROOT / f"valhalla-{PIN['tag']}"
    if not src.exists():
        BUILD_ROOT.mkdir(parents=True, exist_ok=True)
        run(["git", "clone", "--depth", "1", "--branch", PIN["tag"], "--recurse-submodules",
             "--shallow-submodules", PIN["repository"], str(src)])
    head = subprocess.check_output(["git", "-C", str(src), "rev-parse", "HEAD"], text=True).strip()
    if head != PIN["commit"]:
        raise SystemExit(f"Valhalla checkout {head} does not match pinned commit {PIN['commit']}")
    return src


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    args = ap.parse_args()

    triple = target_triple()
    src = ensure_source()
    prefix = spaceless(conda_prefix(), "env-" + conda_prefix().name)
    lib = library_prefix(prefix)
    build = BUILD_ROOT / f"routing-worker-{triple}"
    dist = HERE / "dist" / triple
    env = msvc_environment()
    env["PKG_CONFIG_PATH"] = os.pathsep.join([str(lib / "lib" / "pkgconfig"), str(lib / "share" / "pkgconfig")])

    t0 = time.time()
    cfg = [
        "cmake", "-G", "Ninja", "-S", str(HERE), "-B", str(build),
        "-DCMAKE_BUILD_TYPE=Release",
        f"-DVALHALLA_SOURCE_DIR={src}",
        f"-DCMAKE_PREFIX_PATH={lib}",
        f"-DCMAKE_INSTALL_PREFIX={dist}",
        "-DProtobuf_USE_STATIC_LIBS=OFF",
        f"-DPKG_CONFIG_ARGN=--define-variable=prefix={lib.as_posix()};--define-variable=exec_prefix={lib.as_posix()}",
    ]
    if sys.platform == "win32":
        cfg += ["-DCMAKE_C_COMPILER=cl", "-DCMAKE_CXX_COMPILER=cl",
                "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreadedDLL"]
    run(cfg, env=env)
    run(["cmake", "--build", str(build), "--target", "solvor-routing-worker", "-j", str(args.jobs)], env=env)
    if dist.exists():
        shutil.rmtree(dist)
    run(["cmake", "--install", str(build)], env=env)
    build_seconds = round(time.time() - t0, 1)

    # Collect runtime shared libraries from the pinned environment.
    exe = dist / "bin" / ("solvor-routing-worker.exe" if sys.platform == "win32" else "solvor-routing-worker")
    runtime = collect_runtime(exe, lib, env)
    files = sorted(p for p in dist.rglob("*") if p.is_file())
    manifest = {
        "component": "routing-worker",
        "target": triple,
        "valhalla": PIN,
        "toolchain": {"cmake": cmake_version(env)},
        "build_seconds": build_seconds,
        "runtime_libraries": runtime,
        "files": [
            {"path": p.relative_to(dist).as_posix(), "bytes": p.stat().st_size, "sha256": sha256_file(p)}
            for p in files
        ],
        "total_bytes": sum(p.stat().st_size for p in files),
    }
    write_json(dist / "bundle-manifest.json", manifest)
    print(json.dumps({"exe": str(exe), "total_bytes": manifest["total_bytes"], "build_seconds": build_seconds}))


def cmake_version(env) -> str:
    return subprocess.check_output(["cmake", "--version"], text=True, env=env).splitlines()[0]


def collect_runtime(exe: Path, lib: Path, env) -> list[str]:
    """Copy non-system DLL dependencies next to the executable (Windows) and return their names."""
    if sys.platform != "win32":
        return []
    bindir = lib / "bin"
    copied: list[str] = []
    pending = [exe]
    seen: set[str] = set()
    while pending:
        cur = pending.pop()
        dumpbin = shutil.which("dumpbin", path=env.get("PATH") or env.get("Path"))
        out = subprocess.check_output([dumpbin, "/nologo", "/dependents", str(cur)], text=True, env=env)
        for line in out.splitlines():
            name = line.strip()
            if (not name.lower().endswith(".dll") or name.lower() in seen
                    or name.lower().startswith(("api-ms-win-", "ucrtbase"))):
                continue
            seen.add(name.lower())
            cand = bindir / name
            if cand.exists():
                shutil.copy2(cand, exe.parent / name)
                copied.append(name)
                pending.append(cand)
    return sorted(copied)


if __name__ == "__main__":
    main()
