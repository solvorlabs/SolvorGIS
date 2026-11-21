# Phase 5 evidence — terrain, water and 3D (Windows 11 x64)

Phase 5 covers **TERRAIN-01–04**. Every result below comes from a repeatable command, and its
output is recorded next to this file. Run date: 2026-11-21, on the reference machine from
[0009](../../decisions/0009-platform-matrix-and-budgets.md). Decision:
[0020](../../decisions/0020-terrain-water-3d.md).

| Command | Writes |
| --- | --- |
| `pixi run test` | console; includes the `terrain` suite and the hydrology/surface unit tests |
| `pixi run exit-gate-phase5 --db native` | [exit-gate.json](exit-gate.json), exports and Playwright reports in `tests/proof-output/phase5/` |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Elevation source registry (native spacing, vertical units, datum, bounds, documentation); raster-dem tiles for display with native grids kept for analysis; line elevation at explicit intervals with interpolation and gaps; contours with real horizontal and vertical units | `terrain.rs` (`public_sources`, `user_sources`, `terrain_tile`, `profile`), `analysis/terrain/contour.rs`, Terrain panel | `terrain.rs` tests (interval sampling on the ellipsoid; profile exact on a plane, gaps past the edge; Terrain-RGB decodes to DEM heights; contour lengths); gate: contours and profile against GDAL/NumPy | **Pass** |
| 2 | Slope, aspect and hillshade on aligned projected windows with halos; flat-cell aspect, degrees or percent, sun angles, NoData propagation; checked against a plane and a known DEM | `analysis/terrain/surface.rs`, `mod.rs` (`open_dem`, `strip_with_halo`) | `terrain.rs`: 600-row plane (rows 255/256 identical, edges NoData), flats (−1), NoData neighbours, units in feet; gdaldem on the Fiesole DEM (hillshade ≤ 1 grey level, slope < 0.001°) | **Pass** |
| 3 | Hydrology on a conditioned grid with the flow algorithm and edge assumption recorded; disk-backed mode for large grids; outlet snapping, stream thresholds, clipped upstream areas; direction, accumulation, basin and stream outputs with conservation checks; an outlet turned into an explicit bounded region | `analysis/terrain/hydro.rs` | `terrain.rs`: synthetic valley against the Phase 0 GRASS results (D8 codes, 21·(r+1), basin 441 cells = 44 100 m², stream 200 m on x = 600105, 441 cells flagged), memory budget 0 → disk-backed with the same digest, pit filled to its spill level, conservation | **Pass** |
| 4 | 3D mode: terrain, orbit/pan/tilt, exaggeration; buildings from public footprints with mapped heights or labelled storey estimates, unknown kept distinguishable; LOD threshold; shared tile cache; GPU resources dropped when leaving 3D | `style.ts` (`terrain`, `u3d-buildings`, `BUILDING_HEIGHT`), `MapView.tsx`, `Terrain.tsx`, `FeaturePopup.tsx` | gate (web and desktop): local terrain tiles, extrusions from zoom 15, mapped and estimated heights against the data set, frame times, memory, style after leaving | **Pass** |

## Exit gate

The independent oracles are GDAL/NumPy/OGR code in `tests/phase5/exit_gate.py`, not the Solvor
engine.

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Contour lengths on a benchmark area | ✅ Fiesole DEM (Copernicus GLO-30, 41.5–705.1 m) at 25 m: 27 levels, 50–700 m, 490 787.634 m in total. Every level's line count and length equals the GDAL contour oracle measured in UTM 32N (web and desktop) | — | — |
| Elevation ranges and profiles | ✅ a 30 m profile across the DEM: every sample equals bilinear interpolation of the stored values (< 0.001 m); steps are exactly 30 m; the chart shows gaps as dashed lines | ⏳ | ⏳ |
| Analytic hillshade | ✅ plane z = 100 + 0.2x + 0.1y: hillshade 188.409 (sun 315°/45°) and slope 12.604° as computed by hand. On the real DEM, max 0.50 grey levels from gdaldem over 107 228 cells | ⏳ | ⏳ |
| Known drainage on fixture data | ✅ synthetic valley: floor accumulation 21, 42, … 441; basin 441 cells = 44 100 m²; one stream link of 200 m; the whole AOI flagged as possibly clipped upstream (441, as GRASS); conservation balanced; disk-backed run gives an identical digest | ⏳ | ⏳ |
| 3D terrain with local-only building resources | ✅ desktop, networking blocked: terrain from `solvor.localhost/terrain/…` (Copernicus DEM on the device), 5 497 extruded buildings at zoom 16, no external request. Web: same origin, 4 728 extrusions | ⏳ | ⏳ |
| Building heights | ✅ "Height 21 m (mapped)" for an OSM building with `height = 21`; "Height about 18 m (estimated: storeys × 3 m)" for one with 6 storeys and no height; unknown heights drawn flat in grey | ⏳ | ⏳ |
| 3D interaction budget | ✅ orbiting 120° over 3 s at zoom 16, pitch 60°: p50 8.3 ms, p95 8.5 ms per frame (desktop); p95 8.5 ms (web, headless) | ⏳ | ⏳ |
| Memory recovery after switching views | ✅ desktop process tree (app, WebView2 and GPU processes, private bytes, after garbage collection, same 2D view): 482 MB before 3D, 1 664 MB in 3D, 767 MB after leaving (about 900 MB released). Terrain, its source and the extrusion layer are removed from the style. Web JS heap: 19 → 66 → 64 MB; the heap keeps tile caches and does not show GPU memory | ⏳ | ⏳ |
| Web/desktop parity | ✅ digests equal for hillshade, slope, accumulation, watershed and streams | ⏳ | ⏳ |

**Phase 5 is complete for Windows, and the automated gate passes.** Linux and macOS desktop builds
remain open, as in earlier phases. In CI, the `phase5` job of `.github/workflows/ci.yml` runs this
gate.

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| TERRAIN-01 | Load a public DEM, render it as relief, sample a line with known elevations, generate contours at expected heights; verify CRS and elevation units | Terrain panel lists the data set DEM (metres, EGM2008, 1 arc-second) and imported DEMs (units asked when not recorded); 3D relief from Terrain-RGB; profile vs bilinear oracle; contours vs the GDAL oracle |
| TERRAIN-02 | Analytic plane: slope, aspect and hillshade at window boundaries; documented output for flats and NoData | `terrain.rs` plane across three strips; flats −1; NoData neighbours; gate plane values and gdaldem comparison |
| TERRAIN-03 | Expected D8 directions, cell counts, drainage polygon and stream links on a conditioned DEM; outlet behaviour, spill to disk and clipped contributing area | `terrain.rs` valley and pit tests; gate valley numbers from the exported accumulation raster; disk-backed digest equality; `clipped_upstream` flag and warning |
| TERRAIN-04 | Open the 3D scene, camera controls, terrain, known mapped or estimated building heights and extrusions; repeat fully offline | gate 3D on web and on the desktop with networking blocked |

## Notes and findings

1. **GDAL contours reach the grid edge.** Contour lines run to the outer edge of the raster
   (pixel-is-area), so a ramp of 31 rows gives 310 m lines, not 300 m. The test's hand answer
   uses that convention.
2. **Native hydrology replaces the GRASS pack** for watersheds, flow and streams (decision 0005's
   conditions are no longer on the critical path). It matches every GRASS number on the
   synthetic valley.
3. **The JS heap is not a GPU memory measure.** Memory recovery is judged on the desktop process
   tree, which includes the WebView2 GPU process.
4. **Concurrent writes to a project GeoPackage could fail with "database is locked".** Two jobs
   registering results at once, or a job writing while the UI reads, could hit SQLite's lock. A
   deferred transaction that upgrades from read to write is refused at once, and GDAL's own
   connection had no busy timeout. Store transactions now start `IMMEDIATE`, and GDAL connections
   use `busy_timeout=15000`. This is the likely cause of the intermittent desktop table read
   noted in Phase 4 (finding 6 there).
