"""Native PostgreSQL + PostGIS for the hosted stack where Docker cannot run Linux images.

    pixi run python scripts/postgis_native.py start | stop | status

Windows CI runners (and Windows machines without Docker Desktop) cannot run the
`postgis/postgis` Linux image from infra/docker-compose.dev.yml. This script gives the same
database on the same port without a system install. It works like this:

1. It downloads the pinned EDB PostgreSQL binaries and the matching OSGeo PostGIS bundle
   (infra/postgis-native.pin.json), checks their SHA-256, and unpacks them under
   <build root>/postgres. Set SOLVOR_PG_ROOT to use an existing PostgreSQL 17 installation
   instead; the PostGIS bundle is then copied into it.
2. It initialises a private cluster (user `solvor`, password `solvor-dev`, scram-sha-256,
   listening on 127.0.0.1 only) and starts it on port 54329. Then it creates the database
   `solvor`.

The connection string matches the Docker setup:
postgres://solvor:solvor-dev@127.0.0.1:54329/solvor
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from toolenv import BUILD_ROOT, ROOT, sha256_file  # noqa: E402

PIN = json.loads((ROOT / "infra" / "postgis-native.pin.json").read_text(encoding="utf-8"))
HOME = BUILD_ROOT / "postgres"
DOWNLOADS = BUILD_ROOT / "downloads" / "postgis"
DATA = HOME / "data"
LOG = HOME / "postgres.log"
PORT = int(os.environ.get("SOLVOR_PG_PORT", "54329"))
USER, PASSWORD, DB = "solvor", "solvor-dev", "solvor"
URL = f"postgres://{USER}:{PASSWORD}@127.0.0.1:{PORT}/{DB}"


def fetch(entry: dict) -> Path:
    DOWNLOADS.mkdir(parents=True, exist_ok=True)
    out = DOWNLOADS / entry["file"]
    if out.exists() and sha256_file(out) == entry["sha256"]:
        return out
    tmp = out.with_suffix(".part")
    last: Exception | None = None
    for url in entry["urls"]:
        try:
            print(f"downloading {url}", flush=True)
            with urllib.request.urlopen(url, timeout=120) as r, open(tmp, "wb") as f:
                shutil.copyfileobj(r, f, 1 << 20)
            break
        except Exception as e:  # try the next mirror
            last = e
    else:
        raise SystemExit(f"could not download {entry['file']}: {last}")
    digest = sha256_file(tmp)
    if digest != entry["sha256"]:
        tmp.unlink()
        raise SystemExit(f"{entry['file']}: sha256 {digest} does not match the pin {entry['sha256']}")
    tmp.replace(out)
    return out


def merge_tree(src: Path, dst: Path) -> None:
    for p in src.rglob("*"):
        if p.is_file():
            t = dst / p.relative_to(src)
            t.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(p, t)


def pg_root() -> Path:
    """PostgreSQL installation with PostGIS available (installed on first use)."""
    if os.environ.get("SOLVOR_PG_ROOT"):
        root = Path(os.environ["SOLVOR_PG_ROOT"])
    else:
        root = HOME / "pgsql"
        if not (root / "bin" / "initdb.exe").exists():
            z = fetch(PIN["postgresql"])
            with tempfile.TemporaryDirectory(dir=BUILD_ROOT) as t:
                zipfile.ZipFile(z).extractall(t)
                shutil.rmtree(root, ignore_errors=True)
                shutil.move(str(Path(t) / PIN["postgresql"]["root"]), root)
    marker = root / "share" / "extension" / "postgis.control"
    if not marker.exists():
        z = fetch(PIN["postgis"])
        with tempfile.TemporaryDirectory(dir=BUILD_ROOT) as t:
            zipfile.ZipFile(z).extractall(t)
            merge_tree(Path(t) / PIN["postgis"]["root"], root)
    if not marker.exists():
        raise SystemExit(f"PostGIS was not installed into {root}")
    return root


def run(root: Path, exe: str, *args: str, check: bool = True, **kw) -> subprocess.CompletedProcess:
    env = dict(os.environ, PGPASSWORD=PASSWORD, PATH=os.pathsep.join([str(root / "bin"), os.environ.get("PATH", "")]))
    return subprocess.run([str(root / "bin" / f"{exe}.exe"), *args], env=env, check=check, **kw)


def running(root: Path) -> bool:
    return DATA.exists() and run(root, "pg_ctl", "status", "-D", str(DATA), check=False,
                                 capture_output=True).returncode == 0


def start() -> None:
    if sys.platform != "win32":
        raise SystemExit("use infra/docker-compose.dev.yml on Linux and macOS")
    root = pg_root()
    HOME.mkdir(parents=True, exist_ok=True)
    if not (DATA / "PG_VERSION").exists():
        pw = HOME / "pwfile"
        pw.write_text(PASSWORD + "\n", encoding="utf-8")
        try:
            run(root, "initdb", "-D", str(DATA), "-U", USER, f"--pwfile={pw}", "-A", "scram-sha-256",
                "-E", "UTF8", "--locale=C")
        finally:
            pw.unlink(missing_ok=True)
    if not running(root):
        # The server must not inherit this process's stdout/stderr: on Windows the inherited
        # handles keep the caller's pipes open (CI steps and pipes would never finish).
        run(root, "pg_ctl", "start", "-D", str(DATA), "-l", str(LOG), "-w", "-t", "60",
            "-o", f"-p {PORT} -c listen_addresses=127.0.0.1",
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(30):
        if run(root, "pg_isready", "-h", "127.0.0.1", "-p", str(PORT), "-U", USER, "-d", "postgres", check=False,
               capture_output=True).returncode == 0:
            break
        time.sleep(1)
    exists = run(root, "psql", "-h", "127.0.0.1", "-p", str(PORT), "-U", USER, "-d", "postgres", "-tAc",
                 f"SELECT 1 FROM pg_database WHERE datname = '{DB}'", capture_output=True, text=True).stdout.strip()
    if exists != "1":
        run(root, "psql", "-h", "127.0.0.1", "-p", str(PORT), "-U", USER, "-d", "postgres", "-c", f"CREATE DATABASE {DB}")
    ver = run(root, "psql", "-h", "127.0.0.1", "-p", str(PORT), "-U", USER, "-d", DB, "-tAc",
              "CREATE EXTENSION IF NOT EXISTS postgis; SELECT postgis_full_version()",
              capture_output=True, text=True).stdout.strip().splitlines()[-1]
    print(f"PostGIS ready at {URL}\n  {ver[:120]}")


def stop() -> None:
    root = pg_root()
    if running(root):
        run(root, "pg_ctl", "stop", "-D", str(DATA), "-m", "fast", "-w")
    print("stopped")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("action", choices=["start", "stop", "status"])
    a = ap.parse_args()
    if a.action == "start":
        start()
    elif a.action == "stop":
        stop()
    else:
        print("running" if running(pg_root()) else "stopped")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
