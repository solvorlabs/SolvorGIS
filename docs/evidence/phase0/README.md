# Phase 0 evidence — Windows 11 x64

Every risk proof has a repeatable command and recorded output. `pixi run bench` reruns all of
them and updates `summary.json`. The machine is described in
[0009](../../decisions/0009-platform-matrix-and-budgets.md#reference-machine-phase-0-measurement).
Run date: 2026-11-19.

## Build items

| # | Plan item | Command | Evidence | Result |
| --- | --- | --- | --- | --- |
| 1 | Repository, scripts, CI targets, schema validation, static checks, environments, setup walkthrough | `pixi run test` | console; [setup.md](../../setup.md); `.github/workflows/*.yml` | **Pass** (Windows). CI workflows written, not executed |
| 2 | Fixtures with hashes, metadata, redistribution and expected values; signed manifest for large files; scheduled live canary | `pixi run fixture-sync`; `pipelines/public-data/build_fixtures.py`; `tests/proofs/source_probes.py` | [manifest.json](../../../fixtures/manifest.json), [large/manifest.json](../../../fixtures/large/manifest.json), [source-probes.json](source-probes.json) | **Pass**. Signature verification and tamper detection tested |
| 3 | Tauri shell in the real webview: public PMTiles/COG with network ranges, identical verified local bytes offline, terrain + extrusions, synchronized split view; startup, frames, memory, transfer | `pixi run python tests/proofs/shell_proof.py --build --runs 3` | [shell-proof.json](shell-proof.json) | **Pass** 3/3 online, 3/3 offline. No Chromium fallback needed |
| 3 | Signed (test) installer opens online and offline fixture projects | `pixi run package-desktop` | [installer.json](installer.json) | **Pass** on this machine (not a clean VM) |
| 4 | GDAL/PROJ/GEOS toolchain: driver self-test, JPEG2000/COG/GeoParquet/XLSX/zipped SHP/KML/KMZ/GPKG, offline CRS grids, raster round-trips, Arrow/OpenJPEG size | `pixi run python scripts/solvor.py cargo run -p solvor-gis-engine --bin solvor-gis-selftest`; `scripts/native_bundle.py` | [gis-selftest.json](gis-selftest.json), [native-sizes.json](native-sizes.json) | **Pass** 16/16. Parquet +64.3 MiB becomes a tool pack; OpenJPEG +0.7 MiB stays in core |
| 5 | Graph tiles built on Linux and loaded by the packaged C++ worker; route, optimize, matrix and isochrone vs fixture answers; restricted turns; coverage edges; distance vs time | `pipelines/public-data/build_graphs.py`; `workers/routing/build.py`; `tests/proofs/routing_proof.py` | [graph-build.json](graph-build.json), [routing-proof.json](routing-proof.json) | **Pass** after pinning the exact matrix algorithm (CostMatrix failed the oracle) |
| 6 | GRASS disk-backed watershed; pack installable without GRASS; D8, upstream count, basin area, stream geometry | `workers/hydrology/run_watershed.py --pack-test` | [hydrology-proof.json](hydrology-proof.json) | **Pass**. The pack is too large (1.36 GiB installed): trim before Phase 5 |
| 6 | Cairo PDF/SVG with vector path, embedded text, clipped raster, north arrow; PNG/JPEG memory at A3 and one large export | `tests/proofs/print_proof.py` | [print-proof.json](print-proof.json) | **Pass**. Banded: 45 MiB peak for 180 MP |
| 7 | OS matrix and floors, pack model, benchmark settings, source treatment, scratch disposal and recovery, native licences, build recipes | — | [decisions](../../decisions/README.md), [licences](../../licences/README.md) | **Done** |

## Exit gate status

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Signed or test-signed installer opens online and offline fixture projects | ✅ test-signed NSIS; online and offline proofs from the installed app | ⏳ | ⏳ |
| …on a **clean machine** | ⚠️ development machine only. Clean-VM run is `installer-smoke.yml` (fresh GitHub runner) | ⏳ | ⏳ |
| Every risk proof has a repeatable command and recorded output | ✅ | ⏳ | ⏳ |
| Country workload budgets ratified | ⚠️ desktop interaction, memory, size and export budgets ratified; country-scale workloads deferred to the Phase 1 pipeline (0009) | ⏳ | ⏳ |
| Dependencies portable | ✅ conda-forge lock resolves all four triples; Valhalla tiles portable Linux → Windows | ⏳ build | ⏳ build |
| Optional pack boundaries known | ✅ Arrow/Parquet, GRASS, CRS grids, routing worker (0002, 0005, 0010) | — | — |

**Phase 0 is complete for Windows, the only platform in scope for this run.** The gate stays
open for Linux and macOS until their proofs run.

## Key findings that changed the design

1. **Browser COG display needs EPSG:3857 COGs, and key providers lack CORS.** The desktop
   renders raster tiles natively with GDAL; the hosted path publishes derivatives (0008, 0010).
2. **Valhalla CostMatrix returned a non-optimal cell** on the oracle graph. The worker pins
   the exact `timedistancematrix`. Polygon isochrones fall 225–263 m short of the exact reach at
   small contours, so exact service areas use edge expansion (0004).
3. **r.watershed treats region-boundary cells as draining out.** Jobs buffer the region and
   report clipped upstream areas (0005).
4. **GDAL caches coordinate operations per process.** CRS grid packs must be configured when a
   worker starts (0002).
5. **mozjpeg's default profile buffers the whole image.** Baseline mode keeps banded export
   memory bounded (0006).
6. **Memory does not return to the 2D baseline after 3D or split view** (about 900 MiB versus
   297 MiB). This is open for Phase 5 (0008).

## Not yet verified

- Linux and macOS: every proof above, webviews (WebKitGTK and WKWebView), packaging
  (AppImage/DEB, notarized .app/.dmg), and the routing worker build.
- A clean-VM install. It needs either Windows Sandbox (an admin feature toggle) or the
  `installer-smoke.yml` runner.
- An OS-firewall network block. It needs admin; the run used WebView2 proxy and resolver blocks
  plus transport-level refusal instead.
- Keyboard shortcuts and screen-reader behaviour in WebView2 (manual check in Phase 1).
- Country-scale benchmarks (Netherlands and France manifests) and all hosted budgets.
- GitHub Actions workflows: authored only, never executed.
