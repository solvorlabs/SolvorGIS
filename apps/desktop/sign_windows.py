"""Authenticode-sign one file with the development *test* certificate (Tauri signCommand hook).

    python sign_windows.py <file>

The certificate is self-signed and NOT trusted by Windows; it proves the signing step of
the release pipeline. Release builds replace SOLVOR_SIGN_PFX with the production
certificate (or an HSM-backed signCommand). See docs/decisions/0008-desktop-shell.md.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path


def signtool() -> str:
    kits = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / "Windows Kits" / "10" / "bin"
    cands = sorted(kits.glob("10.*/x64/signtool.exe"))
    if not cands:
        raise SystemExit("signtool.exe not found (Windows SDK)")
    return str(cands[-1])


def main() -> None:
    target = sys.argv[1]
    build_root = Path(os.environ.get("SOLVOR_BUILD_ROOT", Path.home() / ".solvor-build"))
    pfx = os.environ.get("SOLVOR_SIGN_PFX") or str(build_root / "keys" / "test-signing.pfx")
    password = os.environ.get("SOLVOR_SIGN_PASSWORD", "solvor-test")
    base = [signtool(), "sign", "/f", pfx, "/p", password, "/fd", "SHA256", "/d", "Solvor GIS"]
    ts = os.environ.get("SOLVOR_TIMESTAMP_URL", "http://timestamp.digicert.com")
    r = subprocess.run(base + ["/tr", ts, "/td", "SHA256", target], capture_output=True, text=True)
    if r.returncode != 0:
        # Timestamping needs the network; an untimestamped test signature is acceptable offline.
        r = subprocess.run(base + [target], capture_output=True, text=True)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    raise SystemExit(r.returncode)


if __name__ == "__main__":
    main()
