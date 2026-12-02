"""Assemble the release folder: dist/release/<version>/ (everything that ships).

    pixi run python scripts/release.py [--offline-installer] [--repro] [--base-url URL] [--merge DIR]

Collects what is already built and verified, never rebuilds silently. Run it on the platform
whose desktop packages it should collect (each platform's release folder is assembled there):
  desktop/   Windows: signed NSIS installer + updater signature (.sig); with --offline-installer
             also the installer that carries the WebView2 runtime (built here with
             apps/desktop/package.py). Linux: the .deb and the AppImage + the AppImage's updater
             signature (only the AppImage updates itself).
             latest.json  the signed update manifest the in-app updater reads (this platform only)
  tool-packs/  signed .sgistool packs (scripts/tool_pack.py)
  data/      region packs (.sgispack) built by pipelines/public-data (pack_region.py)
             Packs and tool packs already published in an earlier release folder (same file name;
             the name carries the data or tool version) are not copied again: the website keeps
             linking the earlier copy.
  web/       the hosted web app build (immutable; deployable as one versioned folder)
  server/    solvor-web-api for Windows x64 with its native libraries, configs, migrations
             (embedded), staging scripts and the alert rules (not built on Linux: the self-hosting
             guide builds the server from source)
  docs/      release notes, platform support, data provenance, offline workflow, known gaps,
             third-party notices
  sbom.json  every Rust crate and npm package with its version (CycloneDX 1.5 JSON)
  SHA256SUMS.txt  digests of every file above
With --merge DIR (the same version's release folder assembled on the other platform), that
folder's desktop packages and platform tool packs are added, and the two update manifests are
combined into one desktop/latest.json listing both platforms. Publish only the merged folder:
installed apps of every platform read the same latest.json.
With --repro, the desktop executable is rebuilt and compared with the released one (Authenticode
signature excluded) to show the build is reproducible on this machine.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import struct
import subprocess
import sys
import time
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import ROOT, sha256_file  # noqa: E402

CONF = json.loads((ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
VERSION = CONF["version"]
NSIS = ROOT / "target" / "release" / "bundle" / "nsis"


def copy(src: Path, dst_dir: Path, name: str | None = None) -> Path:
    dst_dir.mkdir(parents=True, exist_ok=True)
    out = dst_dir / (name or src.name)
    shutil.copy2(src, out)
    return out


def zip_dir(src: Path, out: Path, prefix: str = "", only: list[Path] | None = None) -> Path:
    out.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED) as z:
        for p in only if only is not None else sorted(src.rglob("*")):
            if p.is_file():
                z.write(p, f"{prefix}{p.relative_to(src).as_posix()}")
    return out


def pe_digest_without_signature(path: Path) -> str:
    """SHA-256 of a PE file with the checksum and the Authenticode certificate table blanked."""
    b = bytearray(path.read_bytes())
    pe = struct.unpack_from("<I", b, 0x3C)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", b, opt)[0]
    checksum = opt + 64
    dirs = opt + (96 if magic == 0x10B else 112)
    sec_entry = dirs + 4 * 8
    cert_off, cert_len = struct.unpack_from("<II", b, sec_entry)
    b[checksum:checksum + 4] = b"\0\0\0\0"
    b[sec_entry:sec_entry + 8] = b"\0" * 8
    if cert_off and cert_len:
        del b[cert_off:cert_off + cert_len]
    return hashlib.sha256(b).hexdigest()


def sbom() -> dict:
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT, capture_output=True, text=True,
                                     encoding="utf-8").stdout or "{}")
    comps = [{"type": "library", "name": p["name"], "version": p["version"], "purl": f"pkg:cargo/{p['name']}@{p['version']}",
              **({"licenses": [{"expression": p["license"]}]} if p.get("license") else {})} for p in meta.get("packages", [])]
    lock = (ROOT / "pnpm-lock.yaml").read_text(encoding="utf-8") if (ROOT / "pnpm-lock.yaml").exists() else ""
    import re

    seen = set()
    for m in re.finditer(r"^  '?(@?[^@\s'][^@\s']*)@([0-9][^:'\s(]*)", lock, re.M):
        k = (m.group(1), m.group(2))
        if k not in seen:
            seen.add(k)
            comps.append({"type": "library", "name": k[0], "version": k[1], "purl": f"pkg:npm/{k[0].replace('@', '%40')}@{k[1]}"})
    return {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
            "metadata": {"timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "component": {"type": "application", "name": "Solvor GIS", "version": VERSION}},
            "components": sorted(comps, key=lambda c: (c["purl"]))}


BUNDLE = ROOT / "target" / "release" / "bundle"


def desktop_linux(out: Path, base_url: str, record: dict) -> None:
    """The .deb and the AppImage built by apps/desktop/package.py on Linux, and the update manifest.

    Only the AppImage updates itself (the Tauri updater replaces the AppImage file); a .deb is
    updated by installing the next .deb. latest.json therefore lists linux-x86_64 -> the AppImage.
    """
    deb = sorted((BUNDLE / "deb").glob(f"*_{VERSION}_*.deb"))
    app = sorted((BUNDLE / "appimage").glob(f"*_{VERSION}_*.AppImage"))
    if not deb or not app:
        raise SystemExit(f"no .deb or AppImage for {VERSION} under {BUNDLE}: run pixi run package-desktop")
    d = copy(deb[-1], out / "desktop", deb[-1].name.replace(" ", "-"))
    ai = copy(app[-1], out / "desktop", app[-1].name.replace(" ", "-"))
    ai.chmod(0o755)
    sig = app[-1].with_name(app[-1].name + ".sig")
    if sig.exists():
        copy(sig, out / "desktop", ai.name + ".sig")
        (out / "desktop" / "latest.json").write_text(json.dumps({
            "version": VERSION, "notes": f"Solvor GIS {VERSION}. See release-notes.md.", "pub_date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "platforms": {"linux-x86_64": {"signature": sig.read_text(encoding="utf-8").strip(), "url": f"{base_url}/{ai.name}"}},
        }, indent=1) + "\n", encoding="utf-8")
    record["desktop"] = {"deb": d.name, "appimage": ai.name, "updateSigned": sig.exists(),
                         "updates": "AppImage: in-app, signed; .deb: install the next package"}


def merge_platform(out: Path, other: Path, record: dict) -> None:
    """Add the other platform's desktop packages and tool packs, and combine the update manifests."""
    theirs = json.loads((other / "release.json").read_text(encoding="utf-8"))
    if theirs.get("version") != VERSION:
        raise SystemExit(f"--merge: {other} is version {theirs.get('version')}, this release is {VERSION}")
    # Check the other folder against its own checksums before taking anything from it.
    for line in (other / "SHA256SUMS.txt").read_text(encoding="utf-8").splitlines():
        h, rel = line.split("  ", 1)
        if sha256_file(other / rel) != h:
            raise SystemExit(f"--merge: {other / rel} does not match {other / 'SHA256SUMS.txt'}")
    added = []
    for sub in ("desktop", "tool-packs"):
        for p in sorted((other / sub).glob("*")) if (other / sub).is_dir() else []:
            if p.name == "latest.json" or (out / sub / p.name).exists():
                continue
            copy(p, out / sub)
            if p.suffix.lower() == ".appimage":
                (out / sub / p.name).chmod(0o755)
            added.append(f"{sub}/{p.name}")
    mine_f, theirs_f = out / "desktop" / "latest.json", other / "desktop" / "latest.json"
    if theirs_f.exists():
        theirs_m = json.loads(theirs_f.read_text(encoding="utf-8"))
        mine_m = json.loads(mine_f.read_text(encoding="utf-8")) if mine_f.exists() else {**theirs_m, "platforms": {}}
        if theirs_m.get("version") != mine_m.get("version"):
            raise SystemExit("--merge: the two latest.json files are for different versions")
        clash = set(mine_m["platforms"]) & set(theirs_m["platforms"])
        if clash:
            raise SystemExit(f"--merge: both folders sign updates for {sorted(clash)}")
        mine_m["platforms"] = dict(sorted({**mine_m["platforms"], **theirs_m["platforms"]}.items()))
        mine_f.write_text(json.dumps(mine_m, indent=1) + "\n", encoding="utf-8")
    record["merged"] = {"from": other.as_posix(), "desktop": theirs.get("desktop"), "files": added,
                        "updatePlatforms": sorted(json.loads(mine_f.read_text(encoding="utf-8"))["platforms"]) if mine_f.exists() else []}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--offline-installer", action="store_true")
    ap.add_argument("--repro", action="store_true")
    ap.add_argument("--base-url", default=f"https://github.com/solvorlabs/SolvorGIS/releases/download/v{VERSION}")
    ap.add_argument("--merge", type=Path, help="the same version's release folder from the other platform")
    a = ap.parse_args()
    if a.merge and not (a.merge / "release.json").exists():
        raise SystemExit(f"--merge: {a.merge} is not a release folder (no release.json)")
    out = ROOT / "dist" / "release" / VERSION
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    record: dict = {"version": VERSION, "generated": time.strftime("%Y-%m-%dT%H:%M:%S%z")}

    # Desktop installers and the update manifest.
    if sys.platform.startswith("linux"):
        if a.offline_installer or a.repro:
            raise SystemExit("--offline-installer and --repro apply to the Windows installer")
        desktop_linux(out, a.base_url, record)
    else:
        inst = NSIS / f"Solvor GIS_{VERSION}_x64-setup.exe"
        if not inst.exists():
            raise SystemExit(f"no installer at {inst}: run pixi run package-desktop")
        d = copy(inst, out / "desktop", f"Solvor-GIS_{VERSION}_x64-setup.exe")
        sig = inst.with_name(inst.name + ".sig")
        if sig.exists():
            copy(sig, out / "desktop", d.name + ".sig")
            (out / "desktop" / "latest.json").write_text(json.dumps({
                "version": VERSION, "notes": f"Solvor GIS {VERSION}. See release-notes.md.", "pub_date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                "platforms": {"windows-x86_64": {"signature": sig.read_text(encoding="utf-8").strip(), "url": f"{a.base_url}/{d.name}"}},
            }, indent=1) + "\n", encoding="utf-8")
        record["desktop"] = {"installer": d.name, "updateSigned": sig.exists()}
        if a.offline_installer:
            env = None
            r = subprocess.run([sys.executable, str(ROOT / "scripts" / "solvor.py"), "package-desktop", "--offline-installer", "--no-install-test"],
                               cwd=ROOT, env=env)
            if r.returncode == 0:
                copy(inst, out / "desktop", f"Solvor-GIS_{VERSION}_x64-offline-setup.exe")
                record["desktop"]["offlineInstaller"] = True
            # The offline build replaced the standard installer under the same name: put it back, so
            # the next run collects the standard one.
            shutil.copy2(d, inst)
            if sig.exists():
                shutil.copy2(out / "desktop" / (d.name + ".sig"), sig)
            if r.returncode != 0:
                raise SystemExit("the offline installer build failed")
        if a.repro:
            exe = ROOT / "target" / "release" / "solvor-desktop.exe"
            before = pe_digest_without_signature(exe)
            subprocess.run([sys.executable, str(ROOT / "scripts" / "solvor.py"), "cargo", "clean", "--release", "-p", "solvor-desktop"], cwd=ROOT, check=True)
            import shutil as sh
            from nativeenv import native_env  # type: ignore

            env = native_env()
            subprocess.run([sh.which("pnpm", path=env["PATH"]), "--filter", "@solvor/desktop", "run", "tauri", "build", "--no-bundle"], cwd=ROOT, env=env,
                           check=True, capture_output=True)
            after = pe_digest_without_signature(exe)
            record["reproducible"] = {"desktopExe": {"first": before, "rebuilt": after, "identical": before == after,
                                                      "method": "clean rebuild of solvor-desktop; PE checksum and Authenticode table excluded"}}

    # Tool packs and region packs, unless an earlier release already published the same file.
    earlier = {q.name for q in (ROOT / "dist" / "release").glob("*/*/*")
               if q.is_file() and q.parent.parent.name != VERSION and q.parent.name in ("tool-packs", "data")}
    for src, sub, pattern in ((ROOT / ".build" / "tool-packs", "tool-packs", "*.sgistool"), (ROOT / ".build" / "packs", "data", "*.sgispack")):
        for p in sorted(src.glob(pattern)):
            if p.name in earlier:
                record.setdefault("alreadyPublished", []).append(p.name)
                continue
            copy(p, out / sub)
            if p.with_suffix(".json").exists():
                copy(p.with_suffix(".json"), out / sub)

    if a.merge:
        merge_platform(out, a.merge, record)

    # Web app and server.
    zip_dir(ROOT / "apps" / "web" / "dist", out / "web" / f"solvor-web-{VERSION}.zip")
    if sys.platform.startswith("linux"):
        # Not built for Linux yet: the self-hosting guide (infra/vm/README.md) builds the server
        # from source on Ubuntu, and a binary bundle needs a database-backed smoke test first.
        record["server"] = None
    else:
        api = ROOT / "target" / "release" / "solvor-web-api.exe"
        native = ROOT / "apps" / "desktop" / "src-tauri" / "native"
        srv = out / "server" / f"solvor-web-api-{VERSION}-windows-x86_64.zip"
        srv.parent.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(srv, "w", compression=zipfile.ZIP_DEFLATED) as z:
            z.write(api, "solvor-web-api.exe")
            for p in sorted(native.rglob("*")):
                if p.is_file() and p.name != "bundle-manifest.json":
                    rel = p.relative_to(native).as_posix()
                    z.write(p, rel if p.suffix.lower() == ".dll" else f"native/{rel}")
            for p in sorted((ROOT / "config").glob("*.toml")):
                z.write(p, f"config/{p.name}")
            for p in sorted((ROOT / "infra" / "staging").glob("*")):
                z.write(p, f"infra/staging/{p.name}")
            z.write(ROOT / "scripts" / "staging.py", "scripts/staging.py")
        record["server"] = srv.name

    # Documents.
    docs = out / "docs"
    for p in [ROOT / "docs" / "release" / n for n in ("release-notes.md", "platform-support.md", "data-provenance.md", "offline-workflow.md",
                                                   "known-gaps.md")] + [ROOT / "docs" / "licences" / "THIRD_PARTY_NOTICES.md"]:
        if p.exists():
            copy(p, docs)
    (out / "sbom.json").write_text(json.dumps(sbom(), indent=1) + "\n", encoding="utf-8")

    # Checksums last.
    files = sorted(p for p in out.rglob("*") if p.is_file())
    (out / "SHA256SUMS.txt").write_text("".join(f"{sha256_file(p)}  {p.relative_to(out).as_posix()}\n" for p in files), encoding="utf-8",
                                        newline="\n")  # LF, so `sha256sum -c` works on Linux
    record["files"] = [{"path": p.relative_to(out).as_posix(), "bytes": p.stat().st_size} for p in files]
    record["totalMiB"] = round(sum(p.stat().st_size for p in files) / 1048576, 1)
    (out / "release.json").write_text(json.dumps(record, indent=1) + "\n", encoding="utf-8")
    ev = ROOT / ".build" / "evidence" / "release" / "release.json"
    ev.parent.mkdir(parents=True, exist_ok=True)
    ev.write_text(json.dumps(record, indent=1) + "\n", encoding="utf-8")
    print(json.dumps({k: v for k, v in record.items() if k != "files"}, indent=1))
    print(f"{len(files)} files, {record['totalMiB']} MiB in {out.relative_to(ROOT).as_posix()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
