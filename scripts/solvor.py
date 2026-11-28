"""Root automation targets for Solvor GIS.

Run through pixi so the pinned native toolchain is active:

    pixi run bootstrap | dev-web | dev-desktop | test | fixture-sync | bench | package-desktop
    pixi run python scripts/solvor.py cargo <cargo args>   # cargo with the native env
    pixi run python scripts/solvor.py help

Each target is documented in docs/setup.md.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from nativeenv import native_env  # noqa: E402
from toolenv import ROOT  # noqa: E402

TARGETS = {
    "bootstrap": "Install JS deps (frozen lockfile), fetch Rust crates, verify fixtures (no network after this)",
    "dev-web": "Run the hosted web app dev server (Vite, development config)",
    "dev-desktop": "Run the Tauri desktop shell in development mode",
    "test": "Lint, type-check, contract/schema tests, Rust tests, offline fixture + toolchain tests",
    "fixture-sync": "Verify small fixtures; fetch and verify large fixtures from the signed manifest",
    "bench": "Run the toolchain proofs and write evidence to .build/evidence/proofs",
    "package-desktop": "Build and test-sign the desktop installer for this OS",
    "gate-release": "Release gate (tests/gates/release/gate.py)",
    "release": "Assemble the release folder dist/release/<version>/ (scripts/release.py)",
    "dataset": "Build the signed public data set (network; writes .build/datasets/<id>/<version>)",
    "dev-api": "Start PostGIS (docker compose) and the hosted API on 127.0.0.1:8787 (development config)",
    "gate-core": "Core gate: hosted web + offline desktop end-to-end tests and parity",
    "gate-data": "Data gate: imports per driver, services, editing, packages with interrupted download",
    "gate-analysis": "Analysis gate: analysis chain vs an independent oracle on web and desktop, cancel/retry trial",
    "gate-terrain": "Terrain gate: contours, profile, hillshade/slope and drainage vs oracles; 3D offline; parity",
    "gate-location": "Location gate: products, search, routing oracles, catchment population vs WorldPop; offline desktop; parity",
    "gate-cartography": "Cartography gate: linked comparison, chart filter, styles, print and every export format; clean offline install; readers; parity",
    "gate-imagery": "Imagery gate: STAC online/offline, cloud-masked NDVI, change, stations, zonal vs oracles; web/desktop parity",
    "gate-linux-desktop": "Linux desktop gate: installed .deb/AppImage, core workflow offline (network namespace) and online",
    "cargo": "Run cargo with the native GDAL/Cairo environment (e.g. `cargo build -p solvor-gis-engine`)",
}


def sh(cmd: list[str], env: dict | None = None, cwd: Path | None = None) -> None:
    exe = shutil.which(cmd[0], path=(env or os.environ).get("PATH")) or cmd[0]
    print("+", " ".join(cmd), flush=True)
    r = subprocess.run([exe, *cmd[1:]], env=env, cwd=cwd or ROOT)
    if r.returncode != 0:
        raise SystemExit(r.returncode)


def offline_env(env: dict) -> dict:
    """Best-effort network denial for tools that honour it (cargo, pnpm, GDAL, PROJ)."""
    env = dict(env)
    env.update({"CARGO_NET_OFFLINE": "true", "npm_config_offline": "true", "PROJ_NETWORK": "OFF",
                "GDAL_HTTP_TIMEOUT": "1", "CPL_VSIL_CURL_ALLOWED_EXTENSIONS": "none",
                "SOLVOR_FORCE_OFFLINE": "1"})
    return env


def bootstrap() -> None:
    sh(["pnpm", "install", "--frozen-lockfile"])
    sh(["cargo", "fetch", "--locked"], env=native_env())
    sh([sys.executable, "pipelines/public-data/fixture_manifest.py", "sync"])
    print("bootstrap complete: contract and fixture tests now run with networking disabled")


def test() -> None:
    env = native_env()
    off = offline_env(env)
    off["SOLVOR_PYTHON"] = sys.executable  # the services suite starts tests/services/fixture_server.py
    sh(["pnpm", "run", "lint"], env=off)
    sh(["pnpm", "run", "typecheck"], env=off)
    sh(["pnpm", "run", "test"], env=off)
    sh(["cargo", "fmt", "--all", "--check"], env=off)
    sh(["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"], env=off)
    sh(["cargo", "test", "--workspace", "--locked"], env=off)
    sh([sys.executable, "pipelines/public-data/fixture_manifest.py", "verify"], env=off)
    sh(["cargo", "run", "--locked", "-q", "-p", "solvor-gis-engine", "--bin", "solvor-gis-selftest", "--",
        "--fixtures", "fixtures"], env=off)
    sh([sys.executable, "-m", "pytest", "-q", "tests/proofs"], env=off)


def main() -> None:
    if len(sys.argv) < 2 or sys.argv[1] in ("help", "-h", "--help"):
        print(__doc__)
        for k, v in TARGETS.items():
            print(f"  {k:<16} {v}")
        return
    target, rest = sys.argv[1], sys.argv[2:]
    if target == "bootstrap":
        bootstrap()
    elif target == "dev-web":
        sh(["pnpm", "--filter", "@solvor/web", "run", "dev", *rest])
    elif target == "dev-desktop":
        sh(["pnpm", "--filter", "@solvor/desktop", "run", "tauri", "dev", *rest], env=native_env())
    elif target == "test":
        test()
    elif target == "fixture-sync":
        sh([sys.executable, "pipelines/public-data/fixture_manifest.py", "sync"])
    elif target == "bench":
        sh([sys.executable, "tests/proofs/run_all.py", *rest], env=native_env())
    elif target == "package-desktop":
        sh([sys.executable, "apps/desktop/package.py", *rest], env=native_env())
    elif target == "dataset":
        sh([sys.executable, "pipelines/public-data/build_dataset.py", *rest], env=native_env())
    elif target == "dev-api":
        sh(["docker", "compose", "-f", "infra/docker-compose.dev.yml", "up", "-d"])
        env = native_env()
        env.setdefault("SOLVOR_DATABASE_URL", "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor")
        env.setdefault("SOLVOR_ENV", "development")
        sh(["cargo", "run", "--locked", "-p", "solvor-web-api", *rest], env=env)
    elif target == "gate-core":
        sh([sys.executable, "tests/gates/core/gate.py", *rest], env=native_env())
    elif target == "gate-data":
        sh([sys.executable, "tests/gates/data/gate.py", *rest], env=native_env())
    elif target == "gate-terrain":
        sh([sys.executable, "tests/gates/terrain/gate.py", *rest], env=native_env())
    elif target == "gate-location":
        sh([sys.executable, "tests/gates/location/gate.py", *rest], env=native_env())
    elif target == "gate-cartography":
        sh([sys.executable, "tests/gates/cartography/gate.py", *rest], env=native_env())
    elif target == "gate-release":
        sh([sys.executable, "tests/gates/release/gate.py", *rest], env=native_env())
    elif target == "release":
        sh([sys.executable, "scripts/release.py", *rest], env=native_env())
    elif target == "gate-imagery":
        sh([sys.executable, "tests/gates/imagery/gate.py", *rest], env=native_env())
    elif target == "gate-linux-desktop":
        sh([sys.executable, "tests/gates/core/linux_desktop.py", *rest], env=native_env())
    elif target == "gate-analysis":
        sh([sys.executable, "tests/gates/analysis/gate.py", *rest], env=native_env())
    elif target == "cargo":
        sh(["cargo", *rest], env=native_env())
    else:
        raise SystemExit(f"unknown target {target}; run `python scripts/solvor.py help`")


if __name__ == "__main__":
    main()
