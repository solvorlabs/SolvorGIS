"""Environment for building Rust crates that link pixi-provided native libraries.

Rust's pkg-config crate splits flags on whitespace, so a checkout path containing
spaces breaks native linking. We therefore (1) expose the pixi environment through
a space-free junction/symlink and (2) generate rewritten .pc files whose prefix
points at that alias. See docs/setup.md ("Paths with spaces").
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

from toolenv import BUILD_ROOT, ROOT, library_prefix, spaceless


def native_env(env_name: str = "default") -> dict[str, str]:
    real = ROOT / ".pixi" / "envs" / env_name
    if not real.exists():
        raise SystemExit(f"pixi environment '{env_name}' missing; run `pixi install -e {env_name}`")
    alias = spaceless(real, f"env-{env_name}")
    lib_real, lib_alias = library_prefix(real), library_prefix(alias)
    pc_out = BUILD_ROOT / f"pkgconfig-{env_name}"
    pc_out.mkdir(parents=True, exist_ok=True)
    real_posix = lib_real.as_posix()
    for src_dir in (lib_real / "lib" / "pkgconfig", lib_real / "share" / "pkgconfig"):
        if not src_dir.is_dir():
            continue
        for pc in src_dir.glob("*.pc"):
            text = pc.read_text(encoding="utf-8", errors="replace")
            text = text.replace(real_posix, lib_alias.as_posix()).replace(str(lib_real), str(lib_alias))
            if sys.platform == "win32":
                # conda-forge's Windows pkg-config always expands private (static) closures;
                # we link import libraries of shared DLLs, so drop them.
                kept = [ln for ln in text.splitlines()
                        if not ln.startswith(("Libs.private:", "Requires.private:"))]
                text = "\n".join(kept) + "\n"
            (pc_out / pc.name).write_text(text, encoding="utf-8")

    env = dict(os.environ)
    pc_paths = [str(pc_out)]
    if sys.platform.startswith("linux"):
        # The desktop shell links the system WebKitGTK/GTK stack (apt packages), which is not in
        # the pixi environment. The pixi .pc files come first, so GDAL/PROJ/GEOS stay pinned.
        pc_paths += [d for d in ("/usr/lib/x86_64-linux-gnu/pkgconfig", "/usr/lib/aarch64-linux-gnu/pkgconfig",
                                 "/usr/lib/pkgconfig", "/usr/share/pkgconfig") if Path(d).is_dir()]
        # One SQLite per process. rusqlite's "bundled" SQLite is linked statically into each
        # executable, and on Linux an executable exports the sqlite3_* symbols that libgdal and
        # libproj reference, so GDAL ends up calling two different SQLite copies at once (spatialite
        # crashes on GeoPackage create) and two copies on one file break POSIX locking. Windows DLLs
        # bind imports to their own DLL, so the bundled copy stays there. Here rusqlite links the
        # pixi libsqlite3 (3.54, FTS5 and R-tree enabled) that GDAL and PROJ already use.
        env["LIBSQLITE3_SYS_USE_PKG_CONFIG"] = "1"
    env["PKG_CONFIG_PATH"] = os.pathsep.join(pc_paths)
    env["PKG_CONFIG_ALLOW_SYSTEM_CFLAGS"] = "1"
    # Link conda-forge shared libraries; never pull Libs.private (static) closures.
    env["PKG_CONFIG_ALL_DYNAMIC"] = "1"
    env["SYSTEM_DEPS_LINK"] = "dylib"
    env["SOLVOR_NATIVE_PREFIX"] = str(lib_alias)
    if sys.platform == "win32":
        env["GDAL_INCLUDE_DIR"] = str(lib_alias / "include")
        env["GDAL_LIB_DIR"] = str(lib_alias / "lib")
        env.pop("GDAL_HOME", None)
        env["LIBCLANG_PATH"] = str(lib_alias / "bin")
        env["GDAL_VERSION"] = gdal_version(lib_real)
        env["PATH"] = os.pathsep.join([str(lib_alias / "bin"), env.get("PATH", "")])
    else:
        env["LIBCLANG_PATH"] = str(lib_alias / "lib")
        env["LD_LIBRARY_PATH"] = os.pathsep.join([str(lib_alias / "lib"), env.get("LD_LIBRARY_PATH", "")])
        env["DYLD_FALLBACK_LIBRARY_PATH"] = str(lib_alias / "lib")
    env["GDAL_DATA"] = str(lib_alias / "share" / "gdal")
    env["PROJ_DATA"] = str(lib_alias / "share" / "proj")
    env["PROJ_NETWORK"] = "OFF"
    return env


def gdal_version(lib: Path) -> str:
    header = (lib / "include" / "gdal_version.h").read_text()
    m = re.search(r'#\s*define\s+GDAL_RELEASE_NAME\s+"([0-9.]+)', header)
    if not m:
        raise SystemExit("cannot read GDAL_RELEASE_NAME from gdal_version.h")
    return m.group(1)
