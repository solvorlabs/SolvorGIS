"""Build a signed tool pack (.sgistool) for the desktop app (decision 0010).

    pixi run python scripts/tool_pack.py routing-worker [--out DIR]

Today's tool: the routing worker (Valhalla) with its runtime libraries. The pack is a zip with
`toolpack.json` (id, version, platform, licence, entry, every file's size and SHA-256) signed with
the tool-pack key (Ed25519, ~/.solvor-build/keys/toolpack-signing.ed25519; the public key is
rust/workspace-data/toolpack-signing-key.pub, built into the app). The executables inside are the
Authenticode-signed ones from the build. On the desktop, Offline → Tools → Install a tool pack
verifies the signature and every file before switching to it, keeping the previous version.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import BUILD_ROOT, ROOT, target_triple  # noqa: E402

KEY = BUILD_ROOT / "keys" / "toolpack-signing.ed25519"
PUB = ROOT / "rust" / "workspace-data" / "toolpack-signing-key.pub"
PLATFORM = {"x86_64-pc-windows-msvc": "windows-x86_64", "x86_64-unknown-linux-gnu": "linux-x86_64",
            "aarch64-apple-darwin": "macos-aarch64", "x86_64-apple-darwin": "macos-x86_64"}


def sha256(p: Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def sign(manifest: dict) -> dict:
    from cryptography.hazmat.primitives import serialization

    if not KEY.exists():
        raise SystemExit(f"no tool-pack signing key at {KEY}")
    key = serialization.load_pem_private_key(KEY.read_bytes(), password=None)
    pub = base64.b64encode(key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)).decode()
    if pub != PUB.read_text(encoding="utf-8").strip():
        raise SystemExit("the tool-pack signing key does not match the public key built into the app")
    body = {k: v for k, v in manifest.items() if k != "signature"}
    canon = json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    return {**manifest, "signature": {"algorithm": "ed25519", "publicKey": pub, "value": base64.b64encode(key.sign(canon)).decode()}}


def routing_worker() -> tuple[dict, Path]:
    triple = target_triple()
    dist = ROOT / "workers" / "routing" / "dist" / triple
    info = json.loads((dist / "bundle-manifest.json").read_text(encoding="utf-8"))
    bin_dir = dist / "bin"
    windows = triple.endswith("windows-msvc")
    exe = "solvor-routing-worker.exe" if windows else "solvor-routing-worker"
    files = sorted(p for p in bin_dir.iterdir() if p.is_file())
    # Windows: the DLLs sit next to the executable in bin/. Linux/macOS: the worker finds its
    # libraries in ../lib (its RUNPATH), so lib/ ships too.
    libs = [] if windows or not (dist / "lib").is_dir() else sorted(p for p in (dist / "lib").iterdir() if p.is_file())
    digest = hashlib.sha256("".join(f"{p.name}:{sha256(p)}" for p in files).encode()
                            + "".join(f"lib/{p.name}:{sha256(p)}" for p in libs).encode()).hexdigest()[:8]
    version = f"{info['valhalla']['tag']}+{digest}"
    runtime = ("Microsoft Visual C++ runtime redistributable" if windows
               else "GCC runtime libraries (GCC Runtime Library Exception), Abseil, Protobuf, zlib and LZ4")
    manifest = {
        "schemaVersion": 1,
        "id": "routing-worker",
        "version": version,
        "platform": PLATFORM[triple],
        "title": f"Routing worker (Valhalla {info['valhalla']['tag']})",
        "licence": f"Valhalla {info['valhalla']['licence']}; {runtime}; see THIRD_PARTY_NOTICES",
        "entry": f"bin/{exe}",
        "files": [{"path": f"bin/{p.name}", "bytes": p.stat().st_size, "sha256": sha256(p)} for p in files]
        + [{"path": f"lib/{p.name}", "bytes": p.stat().st_size, "sha256": sha256(p)} for p in libs],
    }
    return manifest, dist


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("tool", choices=["routing-worker"])
    ap.add_argument("--out", type=Path, default=ROOT / ".build" / "tool-packs")
    args = ap.parse_args()
    manifest, src = routing_worker()
    manifest = sign(manifest)
    args.out.mkdir(parents=True, exist_ok=True)
    out = args.out / f"{manifest['id']}-{manifest['version'].replace('+', '-')}-{manifest['platform']}.sgistool"
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED) as z:
        z.writestr("toolpack.json", json.dumps(manifest, indent=1, ensure_ascii=False))
        for f in manifest["files"]:
            z.write(src / f["path"], f["path"])
    summary = {"pack": str(out), "bytes": out.stat().st_size, "sha256": sha256(out), "id": manifest["id"],
               "version": manifest["version"], "platform": manifest["platform"], "files": len(manifest["files"])}
    out.with_suffix(".json").write_text(json.dumps(summary, indent=1) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
