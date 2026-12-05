"""Trim ICU data for the two ICU consumers in the Windows native GIS closure."""

from __future__ import annotations

import os
import re
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path


# libxml2 uses ICU for conversion, and libpsl uses conversion, casing and IDNA.
# Keep every converter, the root locale resources and Unicode normalization data.
# The installed and optional GDAL plugins must keep using this same API surface.
COMMON_IMPORTS = {
    "libxml2.dll": {
        "ucnv_open", "ucnv_close", "ucnv_convertEx", "ucnv_setFromUCallBack", "ucnv_setToUCallBack",
        "UCNV_FROM_U_CALLBACK_STOP", "UCNV_TO_U_CALLBACK_STOP",
    },
    "psl-5.dll": {
        "u_strToLower", "u_strFromUTF8", "u_strToUTF8", "ucnv_open", "ucnv_close", "ucnv_toUChars",
        "uidna_openUTS46", "uidna_nameToASCII", "uidna_close",
    },
}
UNUSED_TREES = {"brkitr", "coll", "curr", "lang", "rbnf", "region", "translit", "unit", "zone"}


def _capture(cmd: list[str], env: dict) -> str:
    return subprocess.check_output(cmd, env=env, text=True, encoding="utf-8", errors="replace")


def _imported_symbols(dumpbin: str, binary: Path, dependency: str, env: dict) -> set[str]:
    output = _capture([dumpbin, "/nologo", f"/imports:{dependency}", str(binary)], env)
    lines = output.splitlines()
    for i, line in enumerate(lines):
        if line.strip().lower() == dependency:
            return set(re.findall(r"(?m)^\s+[0-9A-F]+[ \t]+([A-Za-z_]\w*)[ \t]*$", "\n".join(lines[i + 1:])))
    return set()


def _package_bytes(binary: Path, rva: int) -> bytes | None:
    image = binary.read_bytes()
    pe, = struct.unpack_from("<I", image, 0x3C)
    if image[pe:pe + 4] != b"PE\0\0":
        return None
    sections, = struct.unpack_from("<H", image, pe + 6)
    optional_size, = struct.unpack_from("<H", image, pe + 20)
    for i in range(sections):
        section = pe + 24 + optional_size + i * 40
        virtual_size, address, size, start = struct.unpack_from("<IIII", image, section + 8)
        offset = rva - address
        if 0 <= offset < min(size, virtual_size):
            data = image[start + offset:start + min(size, virtual_size)]
            if data[2:4] == b"\xda\x27" and data[12:16] == b"CmnD":
                return data
            return None
    return None


_ICU_CHECK = r"""
import ctypes, os, sys
folder, major = sys.argv[1], sys.argv[2]
os.add_dll_directory(folder)
icu = ctypes.CDLL(os.path.join(folder, f"icuuc{major}.dll"))
def call(name, *args):
    fn = getattr(icu, f"{name}_{major}")
    status = ctypes.c_int(0)
    result = fn(*args, ctypes.byref(status))
    if status.value > 0:
        sys.exit(f"{name}: ICU error {status.value}")
    return result
for name, fn in (("ucnv_open", "ucnv_open"), ("uidna_openUTS46", "uidna_openUTS46")):
    getattr(icu, f"{fn}_{major}").restype = ctypes.c_void_p
for converter in (b"UTF-8", b"ISO-8859-1", b"windows-1252", b"Shift_JIS", b"GB18030"):
    icu[f"ucnv_close_{major}"](ctypes.c_void_p(call("ucnv_open", converter)))
text = ctypes.create_unicode_buffer("STRASSE Ünïcode", 32)
out = ctypes.create_unicode_buffer(64)
call("u_strToLower", out, 64, text, -1, b"")
if out.value != "strasse ünïcode":
    sys.exit("u_strToLower gave " + repr(out.value))
idna = call("uidna_openUTS46", 0)
info = (ctypes.c_byte * 16)()
ctypes.memmove(info, ctypes.byref(ctypes.c_int16(16)), 2)
name = ctypes.create_unicode_buffer("bücher.example", 64)
ascii_name = ctypes.create_unicode_buffer(64)
call("uidna_nameToASCII", ctypes.c_void_p(idna), name, -1, ascii_name, 64, info)
if ascii_name.value != "xn--bcher-kva.example":
    sys.exit("uidna_nameToASCII gave " + repr(ascii_name.value))
"""


def _icu_works(icuuc: Path, data_dll: Path, major: str, folder: Path) -> bool:
    """Load ICU with the trimmed data in a separate process and use the consumers' APIs."""
    shutil.copy2(icuuc, folder / icuuc.name)
    shutil.copy2(data_dll, folder / data_dll.name)
    import sys

    result = subprocess.run([sys.executable, "-I", "-c", _ICU_CHECK, str(folder), major],
                            capture_output=True, text=True, timeout=60)
    if result.returncode != 0:
        print(f"[native] trimmed ICU data rejected: {(result.stderr or result.stdout).strip()[-300:]}")
    return result.returncode == 0


def compact_icu_data(libraries: set[Path], bindir: Path, out: Path, env: dict) -> dict | None:
    """Repackage a data DLL only when the installed consumers use the known APIs."""
    candidates = [p for p in libraries if re.fullmatch(r"icudt\d+\.dll", p.name, re.I)]
    if len(candidates) != 1:
        return None
    original = candidates[0]
    stem = original.stem.lower()
    major = stem.removeprefix("icudt")
    common = f"icuuc{major}.dll"
    if any(p.name.lower().startswith(f"icuin{major}") for p in libraries):
        return None
    path = env.get("PATH") or env.get("Path")
    dumpbin = shutil.which("dumpbin", path=path)
    linker = shutil.which("link", path=path)
    icupkg = bindir / "icupkg.exe"
    genccode = bindir / "genccode.exe"
    if not (dumpbin and linker and icupkg.is_file() and genccode.is_file()):
        return None
    consumers = set()
    for binary in sorted(libraries):
        name = binary.name.lower()
        symbols = _imported_symbols(dumpbin, binary, common, env)
        if symbols:
            if symbols != {f"{api}_{major}" for api in COMMON_IMPORTS.get(name, ())}:
                return None
            consumers.add(name)
        if name != common and _imported_symbols(dumpbin, binary, original.name.lower(), env):
            return None
    if consumers != COMMON_IMPORTS.keys():
        return None

    entry = stem + "_dat"
    exports = _capture([dumpbin, "/nologo", "/exports", str(original)], env)
    match = re.search(rf"(?m)^\s+\d+\s+\w+\s+([0-9A-F]+)\s+{entry}\s*$", exports)
    if match is None:
        return None
    package = _package_bytes(original, int(match[1], 16))
    if package is None:
        return None

    tool_env = dict(env, PATH=os.pathsep.join((str(bindir), path or "")))
    with tempfile.TemporaryDirectory(prefix="solvor-icu-") as temp:
        work = Path(temp)
        source = work / f"{stem}l.dat"
        source.write_bytes(package)
        items = _capture([str(icupkg), "-l", str(source)], tool_env).splitlines()
        removed = [name for name in items if name.partition("/")[0] in UNUSED_TREES]
        if not removed:
            return None
        listing = work / "remove.txt"
        listing.write_text("\n".join(removed) + "\n", encoding="ascii")
        (work / "trimmed").mkdir()
        compact = work / "trimmed" / source.name
        subprocess.run([str(icupkg), "-r", str(listing), str(source), str(compact)], env=tool_env, check=True)
        retained = _capture([str(icupkg), "-l", str(compact)], tool_env).splitlines()
        if set(retained) != set(items) - set(removed):
            return None
        subprocess.run(
            [str(genccode), "-o", "-c", "x64", "-e", stem, "-f", "icu-data", "-d", str(work), str(compact)],
            env=tool_env, check=True, capture_output=True,
        )
        new_dll = work / original.name
        subprocess.run(
            [linker, "/NOLOGO", "/DLL", "/NOENTRY", "/MACHINE:X64", f"/OUT:{new_dll}", str(work / "icu-data.obj")],
            env=env, check=True, capture_output=True,
        )
        # Ship it only if it still exports the data entry with the trimmed package and ICU works
        # with it for what the consumers use: converters, case mapping and IDNA (normalisation).
        exports = _capture([dumpbin, "/nologo", "/exports", str(new_dll)], env)
        match = re.search(rf"(?m)^\s+\d+\s+\w+\s+([0-9A-F]+)\s+{entry}\s*$", exports)
        rebuilt = _package_bytes(new_dll, int(match[1], 16)) if match else None
        if rebuilt is None:
            return None
        check = work / "check"
        check.mkdir()
        (check / source.name).write_bytes(rebuilt)
        if set(_capture([str(icupkg), "-l", str(check / source.name)], tool_env).splitlines()) != set(retained):
            return None
        icuuc = next((p for p in libraries if p.name.lower() == common), None)
        if icuuc is None or not _icu_works(icuuc, new_dll, major, check):
            return None
        shutil.copy2(new_dll, out / original.name)
        return {
            "input_bytes": original.stat().st_size,
            "output_bytes": new_dll.stat().st_size,
            "omitted_resource_trees": sorted({name.split("/", 1)[0] for name in removed}),
        }
