"""Upload Solvor GIS to the VM over SSH (infra/vm/README.md).

    pixi run python scripts/deploy_vm.py --host me@vm.example all
    pixi run python scripts/deploy_vm.py --host me@vm.example site downloads
    pixi run python scripts/deploy_vm.py --dry-run all          # only build the archives

Targets:
  source     the working tree (tracked and untracked, not ignored) -> /opt/solvor/src, for deploy-api.sh
  site       apps/site/dist                 -> /srv/solvor/site/<stamp>, then site/current
  web        apps/web/dist                  -> /srv/solvor/web/<content hash>, then web/current
  data       .build/datasets/<id>/<current> -> /srv/solvor/datasets/<version>, then datasets/current
  downloads  dist/release/<version>         -> /srv/solvor/downloads/<version>

Each archive goes to the VM's /tmp and is unpacked with sudo into a new folder; existing versioned
folders are never overwritten, and `current` links switch only after the copy is complete.
Uses the Windows OpenSSH client (ssh, scp); sudo on the VM may ask for your password.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shlex
import subprocess
import sys
import tarfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = Path.home() / ".solvor-build" / "deploy"


def tar_dir(src: Path, name: str, files: list[Path] | None = None) -> Path:
    OUT.mkdir(parents=True, exist_ok=True)
    out = OUT / f"{name}.tar.gz"
    with tarfile.open(out, "w:gz", compresslevel=6) as t:
        for p in files if files is not None else sorted(q for q in src.rglob("*") if q.is_file()):
            t.add(p, arcname=p.relative_to(src).as_posix(), recursive=False)
    print(f"  {out.name}: {out.stat().st_size / 1e6:.1f} MB")
    return out


def content_hash(src: Path) -> str:
    h = hashlib.sha256()
    for p in sorted(q for q in src.rglob("*") if q.is_file()):
        h.update(p.relative_to(src).as_posix().encode())
        h.update(hashlib.sha256(p.read_bytes()).digest())
    return h.hexdigest()[:12]


def release_version() -> str:
    pkg = json.loads((ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    return pkg["version"]


def build(target: str) -> tuple[Path, str]:
    """(archive, remote shell commands that install it from /tmp/<archive name>)."""
    stamp = time.strftime("%Y%m%d-%H%M%S", time.gmtime())
    if target == "source":
        names = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "-z"], cwd=ROOT,
                               capture_output=True, check=True).stdout.decode().split("\0")
        files = [ROOT / n for n in names if n and (ROOT / n).is_file()]
        a = tar_dir(ROOT, f"source-{stamp}", files)
        # Keep build outputs (.pixi, target) between deployments: unpack over the tree.
        return a, f"sudo install -d /opt/solvor/src && sudo tar -xzf /tmp/{a.name} -C /opt/solvor/src"
    if target == "site":
        src = ROOT / "apps" / "site" / "dist"
        if not (src / "index.html").exists():
            raise SystemExit("build the site first: pixi run pnpm --filter @solvor/site build")
        a = tar_dir(src, f"site-{stamp}")
        d = f"/srv/solvor/site/{stamp}"
        return a, (f"sudo install -d {d} && sudo tar -xzf /tmp/{a.name} -C {d} && sudo chmod -R a+rX {d} "
                   f"&& sudo ln -sfn {d} /srv/solvor/site/current")
    if target == "web":
        src = ROOT / "apps" / "web" / "dist"
        if not (src / "index.html").exists():
            raise SystemExit("build the web app first: pixi run pnpm --filter @solvor/web run build")
        digest = content_hash(src)
        a = tar_dir(src, f"web-{digest}")
        d = f"/srv/solvor/web/{digest}"
        return a, (f"if [ ! -d {d} ]; then sudo install -d {d} && sudo tar -xzf /tmp/{a.name} -C {d} "
                   f"&& sudo chmod -R a+rX {d}; fi && sudo ln -sfn {d} /srv/solvor/web/current")
    if target == "data":
        base = ROOT / ".build" / "datasets" / "solvor-delft"
        version = (base / "current").read_text(encoding="utf-8").strip()
        a = tar_dir(base / version, f"data-solvor-delft-{version}")
        d = f"/srv/solvor/datasets/solvor-delft-{version}"
        return a, (f"if [ ! -d {d} ]; then sudo install -d {d} && sudo tar -xzf /tmp/{a.name} -C {d} "
                   f"&& sudo chmod -R a+rX {d}; fi && sudo ln -sfn {d} /srv/solvor/datasets/current")
    if target == "downloads":
        version = release_version()
        src = ROOT / "dist" / "release" / version
        if not (src / "release.json").exists():
            raise SystemExit(f"build the release folder first: pixi run release ({src} is missing)")
        a = tar_dir(src, f"downloads-{version}")
        d = f"/srv/solvor/downloads/{version}"
        return a, (f"if [ -d {d} ]; then echo '{d} exists; published versions are never overwritten' >&2; exit 1; fi "
                   f"&& sudo install -d {d}.tmp && sudo tar -xzf /tmp/{a.name} -C {d}.tmp && sudo chmod -R a+rX {d}.tmp "
                   f"&& sudo mv {d}.tmp {d}")
    raise SystemExit(f"unknown target {target}")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("targets", nargs="+", choices=["all", "source", "site", "web", "data", "downloads"])
    ap.add_argument("--host", help="SSH destination, for example me@203.0.113.10")
    ap.add_argument("--dry-run", action="store_true", help="build the archives and print the commands only")
    args = ap.parse_args()
    targets = ["source", "site", "web", "data", "downloads"] if "all" in args.targets else args.targets
    if not args.dry_run and not args.host:
        ap.error("--host is required unless --dry-run")
    for t in targets:
        print(f"== {t}")
        archive, install = build(t)
        remote = f"set -e; {install}; rm -f /tmp/{archive.name}; echo '{t}: done'"
        if args.dry_run:
            print(f"  scp {archive} {args.host or '<host>'}:/tmp/\n  ssh -t {args.host or '<host>'} {shlex.quote(remote)}")
            continue
        subprocess.run(["scp", str(archive), f"{args.host}:/tmp/{archive.name}"], check=True)
        subprocess.run(["ssh", "-t", args.host, remote], check=True)
        archive.unlink()
    if not args.dry_run and "source" in targets:
        print("Source uploaded. On the VM: cd /opt/solvor/src && sudo bash infra/vm/deploy-api.sh")
    return 0


if __name__ == "__main__":
    sys.exit(main())
