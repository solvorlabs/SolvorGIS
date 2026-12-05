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
    if sys.platform != "win32":
        # The worker finds its bundled shared libraries in ../lib (copied by collect_runtime).
        origin = "@loader_path" if sys.platform == "darwin" else "$ORIGIN"
        cfg += [f"-DCMAKE_INSTALL_RPATH={origin}/../lib", "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON"]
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


def strip_elf_debug(files: list[Path]) -> None:
    """Remove debug sections from staged ELF files before creating the bundle manifest."""
    strip = shutil.which("strip") or shutil.which("llvm-strip")
    if strip is None:
        raise SystemExit("ELF release packaging requires strip from binutils")
    subprocess.run([strip, "--strip-debug", "--preserve-dates", *map(str, files)], check=True)


def collect_runtime(exe: Path, lib: Path, env) -> list[str]:
    """Copy non-system shared-library dependencies from the pinned environment into the bundle.

    Windows: DLLs next to the executable. Linux/macOS: into ../lib, found through the RPATH set at
    configure time. System libraries (outside the environment) are not bundled.
    """
    if sys.platform != "win32":
        dest = exe.parent.parent / "lib"
        copied = collect_runtime_unix(exe, lib / "lib", dest)
        if sys.platform.startswith("linux"):
            strip_elf_debug([exe, *(dest / name for name in copied)])
        return copied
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


def collect_runtime_unix(exe: Path, envlib: Path, dest: Path) -> list[str]:
    envlib_s = str(envlib.resolve())
    dest.mkdir(parents=True, exist_ok=True)
    copied: list[str] = []
    pending, seen = [exe], set()
    env = dict(os.environ, LD_LIBRARY_PATH=str(envlib), DYLD_FALLBACK_LIBRARY_PATH=str(envlib))
    while pending:
        cur = pending.pop()
        if sys.platform == "darwin":
            out = subprocess.check_output(["otool", "-L", str(cur)], text=True)
            deps = []
            for ln in out.splitlines()[1:]:
                name = ln.strip().split(" (")[0]
                if name.startswith("@rpath/"):
                    name = str(envlib / name.removeprefix("@rpath/"))
                deps.append(name)
        else:
            out = subprocess.check_output(["ldd", str(cur)], text=True, env=env)
            deps = [ln.split("=>")[1].split("(")[0].strip() for ln in out.splitlines() if "=>" in ln]
        for d in deps:
            p = Path(d)
            if not d or not p.exists():
                continue
            real = str(p.resolve())
            if not real.startswith(envlib_s) or p.name in seen:
                continue
            seen.add(p.name)
            shutil.copy2(p.resolve(), dest / p.name)
            copied.append(p.name)
            pending.append(p.resolve())
    return sorted(copied)


if __name__ == "__main__":
    main()
