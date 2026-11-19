"""Offline Phase 0 checks run by `pixi run test` (no network needed after bootstrap).

Slow or GUI proofs (shell, installer, hydrology pack) run through `pixi run bench`.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "pipelines" / "public-data"))
sys.path.insert(0, str(Path(__file__).resolve().parent))


def test_fixture_manifests_verify_offline():
    r = subprocess.run([sys.executable, str(ROOT / "pipelines/public-data/fixture_manifest.py"), "verify"],
                       capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr


def test_synthetic_routing_oracle_is_reproducible():
    import build_fixtures

    stored = json.loads((ROOT / "fixtures/small/osm/synthetic-restrictions.expected.json").read_text())
    assert build_fixtures.synthetic_oracle() == stored


def test_oracle_has_distinct_shortest_and_fastest():
    stored = json.loads((ROOT / "fixtures/small/osm/synthetic-restrictions.expected.json").read_text())
    fast = stored["routes"]["fastest_A_B_auto"]["result"]
    short = stored["routes"]["shortest_A_B_auto"]["result"]
    assert fast["distance_m"] > short["distance_m"]
    assert fast["nodes"] != short["nodes"]


@pytest.mark.skipif(not (ROOT / ".build/graphs/synthetic/tiles.tar").exists(),
                    reason="graphs not built (pipelines/public-data/build_graphs.py)")
def test_routing_worker_matches_oracle():
    import routing_proof

    if not routing_proof.worker_exe().exists():
        pytest.skip("routing worker not built (workers/routing/build.py)")
    assert routing_proof.main() == 0


def test_print_export_proof():
    import print_proof

    assert print_proof.main() == 0
