"""Signed manifest for large fixture payloads, and fixture verification/sync.

    pixi run python pipelines/public-data/fixture_manifest.py sign     # maintainers: re-sign after updates
    pixi run python pipelines/public-data/fixture_manifest.py sync     # everyone: verify + fetch (fixture-sync)
    pixi run python pipelines/public-data/fixture_manifest.py verify   # offline check, no network

The large manifest is signed with Ed25519 over its canonical JSON (sorted keys,
no whitespace, `signature` removed). The trusted public key is checked in at
fixtures/large/signing-key.pub; a manifest signed by any other key is rejected.
The signing key is a development key kept outside the repository
(~/.solvor-build/keys/fixture-signing.ed25519); see docs/decisions/0003-fixtures.md.
"""

from __future__ import annotations

import base64
import json
import sys
from pathlib import Path

import requests
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import BUILD_ROOT, ROOT, sha256_file, write_json  # noqa: E402

FIX = ROOT / "fixtures"
LARGE_MANIFEST = FIX / "large" / "manifest.json"
PUBKEY_FILE = FIX / "large" / "signing-key.pub"
KEY_FILE = BUILD_ROOT / "keys" / "fixture-signing.ed25519"


def canonical(manifest: dict) -> bytes:
    body = {k: v for k, v in manifest.items() if k != "signature"}
    return json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def load_private_key() -> Ed25519PrivateKey:
    if not KEY_FILE.exists():
        KEY_FILE.parent.mkdir(parents=True, exist_ok=True)
        key = Ed25519PrivateKey.generate()
        KEY_FILE.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                               serialization.NoEncryption()))
        print(f"generated development signing key at {KEY_FILE}")
    return serialization.load_pem_private_key(KEY_FILE.read_bytes(), password=None)


def sign() -> None:
    from build_fixtures import LARGE, LARGE_SOURCES, TODAY

    key = load_private_key()
    pub = base64.b64encode(key.public_key().public_bytes(serialization.Encoding.Raw,
                                                         serialization.PublicFormat.Raw)).decode()
    entries = []
    for name, meta in sorted(LARGE_SOURCES.items()):
        p = LARGE / name
        entries.append({"path": f"large/data/{name}", "bytes": p.stat().st_size, "sha256": sha256_file(p),
                        "kind": meta["kind"], "source": meta["source"], "sourceUrl": meta["url"],
                        "retrieved": TODAY, "redistribution": meta["redistribution"],
                        "attribution": meta["attribution"]})
    manifest = {"schemaVersion": 1, "generatedBy": "pipelines/public-data/fixture_manifest.py", "fixtures": entries}
    sig = key.sign(canonical(manifest))
    manifest["signature"] = {"algorithm": "ed25519", "publicKey": pub, "value": base64.b64encode(sig).decode()}
    write_json(LARGE_MANIFEST, manifest)
    PUBKEY_FILE.write_text(pub + "\n", encoding="utf-8")
    print(f"signed {len(entries)} large fixtures")


def verify_signature(manifest: dict) -> None:
    trusted = PUBKEY_FILE.read_text().strip()
    sig = manifest.get("signature") or {}
    if sig.get("publicKey") != trusted:
        raise SystemExit("large fixture manifest is not signed by the trusted fixture key")
    pub = Ed25519PublicKey.from_public_bytes(base64.b64decode(trusted))
    try:
        pub.verify(base64.b64decode(sig["value"]), canonical(manifest))
    except InvalidSignature:
        raise SystemExit("large fixture manifest signature is INVALID") from None


def check_entries(entries: list[dict], fetch_missing: bool) -> list[str]:
    problems = []
    for e in entries:
        p = FIX / e["path"]
        ok = p.exists() and p.stat().st_size == e["bytes"] and sha256_file(p) == e["sha256"]
        if ok:
            continue
        if fetch_missing and e.get("sourceUrl"):
            print(f"fetching {e['path']} from {e['sourceUrl']}")
            p.parent.mkdir(parents=True, exist_ok=True)
            tmp = p.with_suffix(p.suffix + ".part")
            with requests.get(e["sourceUrl"], stream=True, timeout=600,
                              headers={"User-Agent": "SolvorFixtureSync/0.1"}) as r:
                r.raise_for_status()
                with open(tmp, "wb") as f:
                    for chunk in r.iter_content(1 << 20):
                        f.write(chunk)
            if tmp.stat().st_size == e["bytes"] and sha256_file(tmp) == e["sha256"]:
                tmp.replace(p)
                continue
            tmp.unlink()
            problems.append(f"{e['path']}: upstream bytes no longer match the pinned digest")
        else:
            problems.append(f"{e['path']}: missing or digest mismatch")
    return problems


def main() -> None:
    cmd = sys.argv[1] if len(sys.argv) > 1 else "verify"
    if cmd == "sign":
        sign()
        return
    small = json.loads((FIX / "manifest.json").read_text())
    problems = check_entries(small["fixtures"], fetch_missing=False)
    large = json.loads(LARGE_MANIFEST.read_text())
    verify_signature(large)
    problems += check_entries(large["fixtures"], fetch_missing=(cmd == "sync"))
    if problems:
        print("\n".join(problems))
        raise SystemExit(1)
    print(f"verified {len(small['fixtures'])} small fixtures and {len(large['fixtures'])} signed large fixtures")


if __name__ == "__main__":
    main()
