"""Shared helpers for Solvor build/proof scripts.

Every script runs inside a pixi environment (``pixi run`` / ``pixi run -e <env>``),
so CONDA_PREFIX points at the pinned native toolchain.
"""

from __future__ import annotations

import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
from functools import lru_cache
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUILD_ROOT = Path(os.environ.get("SOLVOR_BUILD_ROOT", Path.home() / ".solvor-build"))


def target_triple() -> str:
    machine = platform.machine().lower()
    arch = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}.get(
        machine, machine
    )
    if sys.platform == "win32":
        return f"{arch}-pc-windows-msvc"
    if sys.platform == "darwin":
        return f"{arch}-apple-darwin"
    return f"{arch}-unknown-linux-gnu"


def conda_prefix(env: str | None = None) -> Path:
    if env:
        p = ROOT / ".pixi" / "envs" / env
        if not p.exists():
            raise SystemExit(f"pixi environment '{env}' is not installed; run `pixi install -e {env}`")
        return p
    prefix = os.environ.get("CONDA_PREFIX")
    if not prefix:
        raise SystemExit("run this script through `pixi run` so the native toolchain is active")
    return Path(prefix)


def library_prefix(prefix: Path) -> Path:
    """conda-forge installs native libraries under Library/ on Windows."""
    return prefix / "Library" if sys.platform == "win32" else prefix


def desktop_dataset_root(*, prefer_plain: bool = True) -> Path:
    """Choose the signed package variant for the currently selected public data set."""
    public = ROOT / ".build" / "datasets" / "solvor-delft"
    version = (public / "current").read_text().strip()
    if prefer_plain:
        bundled = ROOT / ".build" / "installer-datasets" / version / public.name
        pointer = bundled / "current"
        if pointer.is_file():
            candidate = bundled / pointer.read_text().strip()
            if (candidate / "catalog.json").is_file():
                return candidate
    return public / version


def spaceless(path: Path, name: str) -> Path:
    """Return a path without spaces that resolves to ``path``.

    pkg-config and several CMake modules emit unquoted include/library paths, so
    native builds break when the checkout lives under a directory with spaces.
    On Windows a directory junction (no admin rights needed) is created under
    BUILD_ROOT/links; elsewhere a symlink is used.
    """
    if " " not in str(path):
        return path
    link = BUILD_ROOT / "links" / name
    if link.exists():
        if link.resolve() == path.resolve():
            return link
        if sys.platform == "win32":
            os.rmdir(link)
        else:
            link.unlink()
    link.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "win32":
        subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(path)], check=True,
                       stdout=subprocess.DEVNULL)
    else:
        link.symlink_to(path, target_is_directory=True)
    return link


def sha256_file(path: Path, chunk: int = 1 << 20) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(chunk)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


@lru_cache(maxsize=1)
def msvc_environment() -> dict[str, str]:
    """Return os.environ augmented with the x64 MSVC developer environment (Windows only)."""
    env = dict(os.environ)
    if sys.platform != "win32" or shutil.which("cl", path=env.get("PATH")):
        return env
    vswhere = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / (
        "Microsoft Visual Studio/Installer/vswhere.exe"
    )
    if not vswhere.exists():
        raise SystemExit("Visual Studio Build Tools with the C++ workload are required (docs/setup.md)")
    install = subprocess.check_output(
        [
            str(vswhere), "-latest", "-products", "*",
            "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property", "installationPath",
        ],
        text=True,
    ).strip().splitlines()[0]
    vcvars = Path(install) / "VC/Auxiliary/Build/vcvars64.bat"
    out = subprocess.check_output(f'cmd /s /c ""{vcvars}" >nul && set"', text=True, env=env)
    for line in out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            env[k] = v
    return env


def run(cmd: list[str], **kw) -> subprocess.CompletedProcess:
    print("+", " ".join(str(c) for c in cmd), flush=True)
    return subprocess.run([str(c) for c in cmd], check=True, **kw)


def write_json(path: Path, data) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, sort_keys=False) + "\n", encoding="utf-8")
