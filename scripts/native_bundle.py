"""Assemble the versioned native bundle for this target triple and measure pack sizes.

    pixi run python scripts/native_bundle.py [--out DIR]

* core bundle: gdal.dll (or libgdal), cairo.dll and freetype.dll (map print and export)
  and their non-system shared-library closure, GDAL_DATA, and PROJ data (proj.db) — shipped with
  the desktop shell.
* optional packs: the GDAL plugins for Arrow/Parquet and OpenJPEG plus whatever they add
  beyond the core closure — measured to decide pack boundaries (decision 0002).
Writes <out>/bundle-manifest.json and .build/evidence/proofs/native-sizes.json.
"""

from __future__ import annotations

import argparse
import io
import json
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import ROOT, conda_prefix, library_prefix, msvc_environment, sha256_file, target_triple, write_json  # noqa: E402

SYSTEM_PREFIXES = ("api-ms-win-", "ext-ms-", "kernel32", "user32", "advapi32", "ws2_32", "ole32", "oleaut32",
                   "shell32", "gdi32", "crypt32", "bcrypt", "ntdll", "msvcrt", "ucrtbase", "secur32", "wldap32",
                   "normaliz", "comdlg32", "winmm", "version", "shlwapi", "rpcrt4", "iphlpapi", "dbghelp",
                   "psapi", "userenv", "setupapi", "cfgmgr32", "wintrust", "imm32", "comctl32", "winspool",
                   "msimg32", "dwrite", "d2d1", "windowscodecs", "opengl32", "dnsapi", "mswsock", "netapi32",
                   "powrprof", "dxgi", "d3d11", "ncrypt", "mpr")


def deps_windows(dll: Path, env) -> list[str]:
    dumpbin = shutil.which("dumpbin", path=env.get("PATH") or env.get("Path"))
    out = subprocess.check_output([dumpbin, "/nologo", "/dependents", str(dll)], text=True, env=env)
    return [l.strip() for l in out.splitlines() if l.strip().lower().endswith(".dll")]


def closure(roots: list[Path], bindir: Path, env) -> dict[str, Path]:
    found: dict[str, Path] = {}
    pending = list(roots)
    while pending:
        cur = pending.pop()
        key = cur.name.lower()
        if key in found:
            continue
        found[key] = cur
        for name in deps_windows(cur, env):
            low = name.lower()
            if low.startswith(SYSTEM_PREFIXES) or low in found:
                continue
            cand = bindir / name
            if cand.exists():
                pending.append(cand)
    return found


def zipped_size(paths: list[Path]) -> int:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for p in paths:
            z.write(p, p.name)
    return buf.tell()


def summarize(files: dict[str, Path]) -> dict:
    paths = sorted(files.values(), key=lambda p: p.name.lower())
    return {"files": len(paths), "bytes": sum(p.stat().st_size for p in paths), "zip_bytes": zipped_size(paths),
            "names": [p.name for p in paths]}


# --- Linux -----------------------------------------------------------------------------------
# The desktop shell links the system WebKitGTK/GTK stack. Their libraries (and anything they load)
# must stay the system copies: one copy per soname is loaded per process, and a conda-forge build
# of glib, fontconfig or cairo would replace the ones GTK was built against. So the closure keeps a
# pixi library unless the system stack already loads a library of the same soname that defines
# every symbol (and symbol version) the app and the bundled libraries import from it; then the
# system copy is used and the package depends on it through WebKitGTK.
LINUX_ALWAYS_SYSTEM = ("linux-vdso.so", "ld-linux", "libc.so", "libm.so", "libdl.so", "libpthread.so",
                       "librt.so", "libresolv.so", "libutil.so", "libanl.so")
LINUX_DESKTOP_STACK = ("libwebkit2gtk-4.1.so.0", "libjavascriptcoregtk-4.1.so.0", "libgtk-3.so.0",
                       "libgdk-3.so.0", "libsoup-3.0.so.0", "libcairo.so.2", "libfreetype.so.6")


def ldd(path: Path, env: dict) -> dict[str, Path | None]:
    out = subprocess.run(["ldd", str(path)], capture_output=True, text=True, env=env, check=True).stdout
    deps: dict[str, Path | None] = {}
    for ln in out.splitlines():
        ln = ln.strip()
        if "=>" in ln:
            name, rest = (s.strip() for s in ln.split("=>", 1))
            target = rest.split(" (")[0].strip()
            deps[name] = None if target == "not found" or not target else Path(target)
    return deps


def needed(path: Path) -> list[str]:
    out = subprocess.run(["readelf", "-d", "-W", str(path)], capture_output=True, text=True, check=True).stdout
    return [ln.split("[", 1)[1].split("]", 1)[0] for ln in out.splitlines() if "(NEEDED)" in ln]


def dyn_symbols(path: Path) -> tuple[dict[str, set[str | None]], set[tuple[str, str | None]]]:
    """(defined: name -> versions, undefined: {(name, version)}) of an ELF file's dynamic symbols."""
    out = subprocess.run(["readelf", "--dyn-syms", "-W", str(path)], capture_output=True, text=True, check=True).stdout
    defined: dict[str, set[str | None]] = {}
    undefined: set[tuple[str, str | None]] = set()
    for ln in out.splitlines():
        parts = ln.split()
        if len(parts) < 8 or not parts[0].endswith(":") or parts[4] not in ("GLOBAL", "WEAK", "UNIQUE"):
            continue
        name, _, ver = parts[7].replace("@@", "@").partition("@")
        if parts[6] == "UND":
            undefined.add((name, ver or None))
        elif parts[6] != "ABS":  # ABS entries are version-node markers, not code or data
            defined.setdefault(name, set()).add(ver or None)
    return defined, undefined


def has_versions(path: Path) -> bool:
    out = subprocess.run(["readelf", "-V", "-W", str(path)], capture_output=True, text=True, check=True).stdout
    return "Version definition section" in out


def system_library(name: str) -> Path | None:
    out = subprocess.run(["ldconfig", "-p"], capture_output=True, text=True, check=True).stdout
    for ln in out.splitlines():
        ln = ln.strip()
        if ln.startswith(name + " ") and ("x86-64" in ln or "AArch64" in ln):
            return Path(ln.rsplit("=>", 1)[1].strip())
    return None


def desktop_stack_sonames() -> dict[str, Path]:
    """Every library the system WebKitGTK/GTK stack loads into the app process (soname -> file)."""
    clean = {"PATH": "/usr/bin:/bin"}
    found: dict[str, Path] = {}
    for name in LINUX_DESKTOP_STACK:
        p = system_library(name)
        if p is None:
            raise SystemExit(f"{name} is missing: install the Tauri Linux prerequisites (docs/setup.md)")
        found[name] = p
        for dep, path in ldd(p, clean).items():
            if path is not None:
                found.setdefault(dep, path)
    return {k: v for k, v in found.items() if not k.startswith(LINUX_ALWAYS_SYSTEM)}


class Elf:
    """Cached NEEDED entries and dynamic symbols per file."""

    def __init__(self) -> None:
        self._needed: dict[Path, list[str]] = {}
        self._syms: dict[Path, tuple[dict, set]] = {}

    def needed(self, p: Path) -> list[str]:
        p = p.resolve()
        if p not in self._needed:
            self._needed[p] = needed(p)
        return self._needed[p]

    def defined(self, p: Path) -> dict[str, set[str | None]]:
        return self._sym(p)[0]

    def undefined(self, p: Path) -> set[tuple[str, str | None]]:
        return self._sym(p)[1]

    def _sym(self, p: Path):
        p = p.resolve()
        if p not in self._syms:
            self._syms[p] = dyn_symbols(p)
        return self._syms[p]


def provides(elf: Elf, lib: Path, importers: list[Path], source: Path) -> list[str]:
    """Symbols the importers take from `source` (by name) that `lib` does not define (missing list)."""
    src_def, lib_def = elf.defined(source), elf.defined(lib)
    lib_versioned = has_versions(lib)
    missing = set()
    for imp in importers:
        for n, v in elf.undefined(imp):
            if n not in src_def:
                continue
            # A versioned import from a library without version information still binds, but
            # glibc warns on every start ("no version information available"): treat it as missing.
            if n not in lib_def or (v is not None and (not lib_versioned or v not in lib_def[n])):
                missing.add(f"{n}@{v}" if v else n)
    return sorted(missing)


def closure_linux(roots: list[Path], envlib: Path, elf: Elf | None = None) -> dict:
    """Decide, for every pixi library the roots reach, whether it ships or the system copy is used.

    Returns {"bundled": soname -> file, "system": soname -> reason, "pinned": [soname],
    "isolate": soname -> [symbol]}:
    * system: the desktop stack already loads this soname and that copy defines every symbol (and
      version) the roots and the bundled libraries import from it;
    * pinned: bundled and also loaded by the desktop stack under the same soname. Only one copy can
      be loaded, so the app binary lists it directly (loaded before the stack's dependencies), after
      checking that the bundled copy also defines everything the stack imports from it;
    * isolate: symbols a bundled library shares with a different-soname stack library (pixi
      libxml2.so.16 against the system libxml2.so.2, for example). They are renamed in the bundled
      library and its bundled importers, so neither side can bind to the other's copy.
    """
    elf = elf or Elf()
    env = {"PATH": "/usr/bin:/bin", "LD_LIBRARY_PATH": str(envlib)}
    envlib_s = str(envlib.resolve())
    stack = desktop_stack_sonames()
    where: dict[str, Path | None] = {}
    for r in roots:
        where.update(ldd(r, env))
    missing = [n for n, p in where.items() if p is None]
    if missing:
        raise SystemExit(f"not found while walking the native closure: {', '.join(missing)}")
    pixi = {n for n, p in where.items() if p is not None and str(p.resolve()).startswith(envlib_s)
            and not n.startswith(LINUX_ALWAYS_SYSTEM)}
    system: dict[str, str] = {}
    while True:
        # The bundled set: pixi libraries reachable from the roots through bundled libraries.
        bundled: dict[str, Path] = {}
        queue = [n for r in roots for n in elf.needed(r)]
        while queue:
            n = queue.pop(0)
            if n in bundled or n not in pixi or n in system:
                continue
            bundled[n] = where[n].resolve()
            queue += elf.needed(bundled[n])
        changed = False
        for n in sorted(set(bundled) & set(stack)):
            importers = [*roots, *(p for b, p in bundled.items() if n in elf.needed(p))]
            if not provides(elf, stack[n].resolve(), importers, bundled[n]):
                system[n] = f"the desktop stack loads {stack[n]}, which defines every symbol imported from it"
                changed = True
        if not changed:
            break
    for n, p in where.items():
        if p is not None and n not in pixi and n not in system and not n.startswith(LINUX_ALWAYS_SYSTEM):
            system[n] = f"system library {p}"
    pinned = []
    for n in sorted(set(bundled) & set(stack)):
        stack_importers = [p.resolve() for s, p in stack.items() if n in elf.needed(p)]
        lacks = provides(elf, bundled[n], stack_importers, stack[n].resolve())
        if lacks:
            raise SystemExit(f"{n}: the bundled copy is needed (the system one is too old) but lacks "
                             f"{', '.join(lacks[:5])} that the desktop stack imports; cannot ship both")
        pinned.append(n)
    stack_names: set[str] = set()
    for s, p in stack.items():
        stack_names |= set(elf.defined(p))
    isolate = {}
    for n, p in bundled.items():
        if n in stack:
            continue
        clash = sorted(set(elf.defined(p)) & stack_names)
        if clash:
            isolate[n] = clash
    return {"bundled": bundled, "system": system, "pinned": pinned, "isolate": isolate}


ISOLATION_PREFIX = "sgis_"


def main_linux(args) -> None:
    lib = library_prefix(conda_prefix()) / "lib"
    exe = args.exe or ROOT / "target" / "release" / "solvor-desktop"
    if exe.exists():
        roots = [exe]
    else:
        # No release binary yet (the `sizes` proof): the libraries the shell links.
        roots = [p for pat in ("libgdal.so.*", "libproj.so.*", "libsqlite3.so.0", "libcairo.so.2", "libfreetype.so.6")
                 for p in sorted(lib.glob(pat))[:1]]
    elf = Elf()
    res = closure_linux(roots, lib, elf)
    core = res["bundled"]
    if not any(n.startswith("libgdal") for n in core):
        raise SystemExit(f"libgdal is not in the closure of {roots}")
    # Decision 0002: the OpenJPEG (JPEG2000) GDAL plugin is core (too small to split); it ships in
    # native/lib/gdalplugins, where the app points GDAL_DRIVER_PATH (src-tauri/src/tiles.rs).
    jp2_roots = sorted((lib / "gdalplugins").glob("*JP2OpenJPEG*.so"))
    jp2 = closure_linux(jp2_roots, lib, elf) if jp2_roots else {"bundled": {}, "pinned": [], "isolate": {}, "system": {}}
    for n, path in jp2["bundled"].items():
        core.setdefault(n, path)
    for n, names in jp2["isolate"].items():
        res["isolate"].setdefault(n, names)
    res["pinned"] = sorted(set(res["pinned"]) | set(jp2["pinned"]))
    plugin_sets = {}
    for label, pattern in (("arrow-parquet", "*arquet*.so"), ("jpeg2000-openjpeg", "*JP2OpenJPEG*.so")):
        proots = sorted((lib / "gdalplugins").glob(pattern))
        if label == "arrow-parquet":
            proots += sorted((lib / "gdalplugins").glob("*Arrow*.so"))
        full = closure_linux(proots, lib, elf)["bundled"] if proots else {}
        extra = {k: v for k, v in full.items() if k not in core}
        plugin_sets[label] = {"plugins": [p.name for p in proots], **summarize(extra)}

    proj_db = lib.parent / "share" / "proj" / "proj.db"
    gdal_data = lib.parent / "share" / "gdal"
    out = args.out
    if out.exists():
        shutil.rmtree(out)
    (out / "lib").mkdir(parents=True)
    (out / "share" / "proj").mkdir(parents=True)
    patchelf = shutil.which("patchelf")
    if not patchelf:
        raise SystemExit("patchelf is missing: sudo apt install patchelf (docs/setup.md)")
    for name, p in core.items():
        dst = out / "lib" / name  # named by soname, as the loader looks them up
        shutil.copy2(p, dst)
        dst.chmod(0o755)
        # Each bundled library finds its neighbours, never the build machine's pixi environment.
        subprocess.run([patchelf, "--set-rpath", "$ORIGIN", str(dst)], check=True)
    for p in jp2_roots:
        (out / "lib" / "gdalplugins").mkdir(exist_ok=True)
        dst = out / "lib" / "gdalplugins" / p.name
        shutil.copy2(p, dst)
        dst.chmod(0o755)
        subprocess.run([patchelf, "--set-rpath", "$ORIGIN/..", str(dst)], check=True)
    # Isolate symbols shared with a different-soname system library (see closure_linux).
    renamed: dict[str, int] = {}
    for name, names in res["isolate"].items():
        mapping = out / f".rename-{name}.txt"
        mapping.write_text("".join(f"{n} {ISOLATION_PREFIX}{n}\n" for n in names), encoding="utf-8")
        targets = [out / "lib" / name] + [out / "lib" / b for b, bp in core.items()
                                          if b != name and name in elf.needed(bp)]
        targets += [out / "lib" / "gdalplugins" / p.name for p in jp2_roots if name in elf.needed(p)]
        for t in targets:
            subprocess.run([patchelf, "--rename-dynamic-symbols", str(mapping), str(t)], check=True)
        if any(name in elf.needed(r) for r in roots):
            raise SystemExit(f"the app binary imports from {name}, whose symbols must be isolated; not supported")
        mapping.unlink()
        renamed[name] = len(names)
    # Pinned libraries: the binary lists them directly, so they load before the desktop stack's.
    if args.patch_exe and exe.exists():
        have = set(needed(exe))
        for n in res["pinned"]:
            if n not in have:
                subprocess.run([patchelf, "--add-needed", n, str(exe)], check=True)
    libraries = sorted(p for p in (out / "lib").rglob("*") if p.is_file())
    # Discard debug information and local symbols after relocation and symbol isolation.
    # The dynamic symbols used by GDAL drivers and by the loader stay in the bundle.
    subprocess.run(["strip", "--strip-unneeded", "--preserve-dates", *libraries], check=True)
    shutil.copy2(proj_db, out / "share" / "proj" / "proj.db")
    shutil.copytree(gdal_data, out / "share" / "gdal")
    files = sorted(p for p in out.rglob("*") if p.is_file())
    manifest = {
        "component": "native-core",
        "target": target_triple(),
        "gdal_closure_root": exe.name if exe.exists() else "libgdal",
        "closure_roots": [r.name for r in roots],
        "gdal_plugins": [p.name for p in jp2_roots],
        "pinned": res["pinned"],
        "isolated_symbols": {k: {"prefix": ISOLATION_PREFIX, "count": v} for k, v in renamed.items()},
        "system_libraries": dict(sorted(res["system"].items())),
        "files": [{"path": p.relative_to(out).as_posix(), "bytes": p.stat().st_size, "sha256": sha256_file(p)}
                  for p in files],
        "total_bytes": sum(p.stat().st_size for p in files),
    }
    write_json(out / "bundle-manifest.json", manifest)
    core_files = {p.name: p for p in libraries}
    data_bytes = proj_db.stat().st_size + sum(p.stat().st_size for p in gdal_data.rglob("*") if p.is_file())
    report = {
        "target": target_triple(),
        "source_environment": "pixi default (conda-forge), see pixi.lock",
        "core_gdal_closure": summarize(core_files),
        "system_libraries": sorted(res["system"]),
        "pinned": res["pinned"],
        "isolated_symbols": renamed,
        "core_data_bytes": data_bytes,
        "optional_increments": plugin_sets,
        "core_bundle_total_bytes": manifest["total_bytes"],
    }
    write_json(ROOT / ".build" / "evidence" / "proofs" / "native-sizes.json", report)
    mib = lambda b: round(b / 1048576, 1)  # noqa: E731
    print(json.dumps({"core_libs_mib": mib(report["core_gdal_closure"]["bytes"]),
                      "core_libs_zip_mib": mib(report["core_gdal_closure"]["zip_bytes"]),
                      "core_bundle_mib": mib(manifest["total_bytes"]), "bundled": len(core),
                      "pinned": res["pinned"], "isolated": renamed,
                      **{k: {"mib": mib(v["bytes"]), "zip_mib": mib(v["zip_bytes"]), "files": v["files"]}
                         for k, v in plugin_sets.items()}}, indent=1))


def main() -> None:
    if sys.platform.startswith("linux"):
        ap = argparse.ArgumentParser()
        ap.add_argument("--out", type=Path, default=ROOT / "apps" / "desktop" / "src-tauri" / "native")
        ap.add_argument("--exe", type=Path, default=None, help="built desktop binary (default target/release)")
        ap.add_argument("--patch-exe", action="store_true",
                        help="add the pinned libraries to the binary's NEEDED list (packaging)")
        main_linux(ap.parse_args())
        return
    if sys.platform != "win32":
        raise SystemExit("native_bundle.py implements the Windows and Linux closure walks; macOS is not done yet")
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=Path, default=ROOT / "apps" / "desktop" / "src-tauri" / "native")
    args = ap.parse_args()
    env = msvc_environment()
    lib = library_prefix(conda_prefix())
    bindir = lib / "bin"
    plugins = lib / "lib" / "gdalplugins"

    core = closure([bindir / "gdal.dll", bindir / "cairo.dll", bindir / "freetype.dll"], bindir, env)
    runtime_libraries = set(core.values())
    plugin_sets = {}
    jp2_extra: dict[str, Path] = {}
    for label, pattern in (("arrow-parquet", "*arquet*.dll"), ("jpeg2000-openjpeg", "*JP2OpenJPEG*.dll")):
        roots = sorted(plugins.glob(pattern))
        if label == "arrow-parquet":
            roots += sorted(plugins.glob("*Arrow*.dll"))
        full = closure(roots, bindir, env)
        runtime_libraries.update(full.values())
        extra = {k: v for k, v in full.items() if k not in core}
        plugin_sets[label] = {"plugins": [p.name for p in roots], **summarize(extra)}
        if label == "jpeg2000-openjpeg":
            jp2_extra = {k: v for k, v in extra.items() if v.parent != plugins}
    # Decision 0002: the OpenJPEG (JPEG2000) GDAL plugin is core (too small to split). It ships in
    # gdalplugins/ next to the executable, where the app points GDAL_DRIVER_PATH (src-tauri/src/tiles.rs);
    # its own libraries (openjp2) go next to the executable with the rest of the core.
    jp2_plugins = sorted(plugins.glob("*JP2OpenJPEG*.dll"))
    if not jp2_plugins:
        raise SystemExit(f"the JPEG2000 GDAL plugin is missing from {plugins}: pixi install --locked")

    proj_db = lib / "share" / "proj" / "proj.db"
    gdal_data = lib / "share" / "gdal"
    data_bytes = proj_db.stat().st_size + sum(p.stat().st_size for p in gdal_data.rglob("*") if p.is_file())

    # Assemble the core bundle for the desktop shell.
    out = args.out
    if out.exists():
        shutil.rmtree(out)
    (out / "share" / "proj").mkdir(parents=True)
    for p in [*core.values(), *jp2_extra.values()]:
        shutil.copy2(p, out / p.name)
    (out / "gdalplugins").mkdir()
    for p in jp2_plugins:
        shutil.copy2(p, out / "gdalplugins" / p.name)
    icu_report = None
    if target_triple() == "x86_64-pc-windows-msvc":
        from windows_icu import compact_icu_data

        icu_report = compact_icu_data(runtime_libraries, bindir, out, env)
    shutil.copy2(proj_db, out / "share" / "proj" / "proj.db")
    shutil.copytree(gdal_data, out / "share" / "gdal")
    files = sorted(p for p in out.rglob("*") if p.is_file())
    manifest = {
        "component": "native-core",
        "target": target_triple(),
        "gdal_closure_root": "gdal.dll",
        "closure_roots": ["gdal.dll", "cairo.dll", "freetype.dll"],
        "gdal_plugins": [p.name for p in jp2_plugins],
        "files": [{"path": p.relative_to(out).as_posix(), "bytes": p.stat().st_size, "sha256": sha256_file(p)}
                  for p in files],
        "total_bytes": sum(p.stat().st_size for p in files),
    }
    write_json(out / "bundle-manifest.json", manifest)

    report = {
        "target": target_triple(),
        "source_environment": "pixi default (conda-forge), see pixi.lock",
        "core_gdal_closure": summarize({name: out / dll.name for name, dll in core.items()}),
        "core_data_bytes": data_bytes,
        "optional_increments": plugin_sets,
        "core_bundle_total_bytes": manifest["total_bytes"],
        **({"icu_data": icu_report} if icu_report else {}),
    }
    write_json(ROOT / ".build" / "evidence" / "proofs" / "native-sizes.json", report)
    mib = lambda b: round(b / 1048576, 1)  # noqa: E731
    print(json.dumps({"core_dlls_mib": mib(report["core_gdal_closure"]["bytes"]),
                      "core_dlls_zip_mib": mib(report["core_gdal_closure"]["zip_bytes"]),
                      "core_bundle_mib": mib(manifest["total_bytes"]),
                      **{k: {"mib": mib(v["bytes"]), "zip_mib": mib(v["zip_bytes"]), "files": v["files"]}
                         for k, v in plugin_sets.items()}}, indent=1))


if __name__ == "__main__":
    main()
