# Phase 3 evidence — vector analysis and job backbone (Windows 11 x64)

Phase 3 covers **ANALYSIS-01–03** and **ANALYSIS-05**. Every result below comes from a
repeatable command, and its output is recorded next to this file. Run date: 2026-11-21, on the
reference machine from [0009](../../decisions/0009-platform-matrix-and-budgets.md).
Decision: [0018](../../decisions/0018-analysis-and-jobs.md).

| Command | Writes |
| --- | --- |
| `pixi run test` (with `SOLVOR_TEST_DATABASE_URL`) | console; includes `analysis`, `jobs` and the hosted `jobs` suites |
| `pixi run exit-gate-phase3 --db native` | [exit-gate.json](exit-gate.json), Playwright reports in `tests/proof-output/phase3/` |
| `pixi run dataset` | the data set, now with `osm.boundaries` (8 municipalities, 13 lower administrative areas) |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Job runner end to end: typed ids, queued / running / cancel requested / cancelled / failed / succeeded. Hosted: short PostgreSQL row locks (`FOR UPDATE SKIP LOCKED`), expiring leases, heartbeats outside the claim, commits fenced by the lease token. Desktop: rehydration of queued and interrupted work. Staging per job and generation; registration after validation; staging garbage collection | `workspace-data/src/jobs/` (`local.rs`, `pg.rs`, `runner.rs`, `worker.rs`); migration `0003_jobs.sql` | `jobs.rs` (state machine, fencing, reaping, rehydrate); `web-api/tests/jobs.rs` (two parallel claims get different rows; a stale token cannot heartbeat, report or commit; an expired lease is re-queued; stale staging is collected at start-up) | **Pass** |
| 2 | Cancellation between batches and inside dense bands; isolated worker processes killed after a grace period; slow and interactive pools; progress by work done (or indeterminate); memory class (GDAL cache) and scratch budgets; typed errors with actions | `runner.rs` (`supervise`, kill-on-close job object), `analysis/mod.rs` (`Ctx`, `JobError`) | `jobs.rs`: mid-run cancel; a hung worker killed after 1 s of grace; a 1 MiB budget stops a density job with `disk_space`; `offline_coverage` and `missing_resource` at submission | **Pass** |
| 3 | Buffer, dissolve, clip, intersection, difference, polygon overlay, point in polygon; R-tree prefiltering; subdivision of large polygons; snap grid; explicit choices for boundary points, invalid geometries and collapse; output validation | `analysis/overlay.rs`, `join.rs`, `io.rs`, `geom.rs` | `analysis.rs` (closed-form answers below) | **Pass** |
| 4 | Spatial and attribute joins, nearest neighbour, proximity, centroids; documented cardinality, duplicates and NULLs; index-assisted exact k-nearest | `analysis/join.rs`, `geodesic.rs` | `analysis.rs`: join cardinalities, duplicate prompt, NULL keys, geodesic nearest at 80° N | **Pass** |
| 5 | DBSCAN with tile borders reconciled globally; kernel density with band overlaps, units and masks | `analysis/cluster.rs`, `density.rs` | unit test: tiled equals untiled, with a cluster across a partition edge; `analysis.rs`: kernel peak, integral and mask | **Pass** |
| 6 | Batch and chained processing with dependencies; run history; reproducible recipes pinning dataset revisions, data-set version and engine; resolution before replay; chain concurrency bound; completed outputs kept when a later step fails | `jobs/mod.rs` (`prepare`, `resolve_recipe`, `recipe_from_chain`); `AnalyzePanel.tsx` | `jobs.rs` (replay gives identical digests; an edit makes the pinned revision unresolved until "use current" is chosen); e2e chain, batch and recipe | **Pass** |

## Engine tests against independent answers (`rust/workspace-data/tests/analysis.rs`)

| Case | Expected (independent) | Result |
| --- | --- | --- |
| 100 m point buffer, 64 segments per quarter circle | regular 256-gon: n/2·r²·sin(2π/n) = 31 412.7 m², width 200 m | within 0.1 %, width ±0.5 m |
| Dissolve two adjacent 10 m squares by class | one 200 m² polygon; sum 4.0, mean 2.0; NULL ignored by mean | exact |
| Clip a line crossing a 10 m square | 10 m inside; one feature outside dropped; edge-only polygon prompts `options.collapse` | exact; prompt, then "drop" keeps 25 m² |
| Intersect / difference / union overlay of offset squares | 25 m² overlap; 84 m² with one hole; pieces 25 + 75 + 75 m² with the right attributes | exact |
| Point in polygon with a point on an edge | prompt for `options.boundary`; "include" puts it in Z1; summary counts 1 / 1 | exact |
| Spatial join, two districts over a block (70 % / 30 %) | one-to-one takes the larger overlap (D1); summary sum of population 30 | exact |
| Attribute join with duplicate and NULL keys | prompt for `options.duplicates`; text "5" matches integer 5; NULL never matches | exact |
| Nearest at 80° N (0.08° east versus 0.02° north) | the east point is nearer: N·cos φ·Δλ ≈ 1 552 m and M·Δφ ≈ 2 235 m (closed formulas on the ellipsoid) | the east point is chosen; both distances within 0.5 m and 1 m |
| Proximity (3, 4 and 50 m) | 2 within 10 m; nearest 3 m | exact |
| Centroid of an L-shape | geometric centroid outside; point on surface inside | as expected |
| Kernel density, one point, quartic, h = 100 m | peak 3/(πh²) per m² = 95.5 per km²; integral 1; half-mask about 0.5 | within 1 %; 1.00; 0.50 |
| Bow-tie polygon | prompt for `options.invalid`; "repair" counted; "fail" gives `invalid_geometry` | as expected |
| Same inputs twice / changed distance | same digest / different digest | as expected |

## Exit gate

The reference chain:
1. buffer the primary, secondary and tertiary roads by 25 m;
2. clip the buffers to the Delft municipality (`admin_level = 8`), dropping lower-dimension pieces;
3. spatially join the result one-to-one with the municipal boundaries.

The oracle is an independent Python OGR/GEOS script working in EPSG:32631.

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Clipped road buffer and boundary join from the **browser**: built in the Analyze panel as a 3-step chain | ✅ 2 116 buffers → **951** clipped pieces, **5 086 145.7 m²**. The oracle gives 951 and 5 086 145.7 m² (difference 0.0 %). Every piece is joined to Delft | — | — |
| Same from the **desktop** target, with networking blocked | ✅ 951 pieces, 5 086 145.7 m². The output digests of all three steps are **identical** to the web run's | ⏳ | ⏳ |
| Match expected results within tolerance | ✅ count exact, area within 0.1 % (measured: 0.0 %) on both targets | ⏳ | ⏳ |
| Cancel a country-scale trial mid-run | ✅ density of every building centroid (about 94 000) on a 10 m grid over the Netherlands, 3 km kernel (minutes of work). Cancelled while running: web in 1.35 s, desktop in 0.85 s | ⏳ | ⏳ |
| The map stays responsive | ✅ The same pan/zoom sequence renders to idle in 4.42–4.45 s without the job and 4.46–4.62 s during it (web). Desktop: 4.51–4.62 s against 4.65–4.77 s, with IPC answering in 4 ms. Two animation frames take 6 ms during the job | ⏳ | ⏳ |
| Bounded scratch and clean-up | ✅ peak hosted staging 3.9 MB against a 4 GiB budget, desktop 16 MB. No staging bytes are left for the cancelled trial on either target. No worker process outlives the app: all workers sit in a kill-on-close job object | ⏳ | ⏳ |
| Retry behaviour | ✅ both targets: retry starts generation 2 in a fresh directory, and it is cancelled again cleanly. The desktop was closed with a trial running; after relaunch the job is `failed` / `interrupted` / retryable, and its retry runs | ⏳ | ⏳ |

**Phase 3 is complete for Windows, and the automated gate passes.** Linux and macOS remain open,
as in earlier phases. In CI, the `phase3` job of `.github/workflows/ci.yml` runs this gate.

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| ANALYSIS-01 | Buffer distance and area, dissolve groups, clip extent, intersect geometry, difference holes, overlay attributes, boundary point inclusion against small answers | `analysis.rs` (table above); the gate's clipped buffer against the oracle |
| ANALYSIS-02 | Spatial and attribute join keys and cardinality; nearest and centroid coordinates; proximity distance and units, including a high-latitude case | `analysis.rs` join, nearest (80° N, geodesic), proximity and centroid cases; the gate's boundary join |
| ANALYSIS-03 | Clusters against marked cluster ids and DBSCAN noise, including a partition boundary; kernel density samples and masking against a known surface | `cluster.rs` unit test (tiled equals untiled, noise -1); `analysis.rs` kernel peak, integral and mask |
| ANALYSIS-05 | Itemised batch and dependent chain; recorded history; rerun pinned inputs and parameters and compare outputs; interrupt a chain, then completed results and a clean retry | e2e batch (2 centroid jobs), chain (3 steps), recipe replay showing "identical results (same digests)"; `jobs.rs` failed step cancelling dependents while the completed output stays usable; desktop interrupted-job retry |

## Notes and findings

1. **The runner blocked inside the async runtime.** Start-up staging clean-up called the
   PostgreSQL store from the Tokio thread and panicked, but only when old staging existed. It now
   runs on the slow worker's first loop. `web-api/tests/jobs.rs` pre-creates stale staging to
   keep this covered.
2. **Orphaned workers on Windows.** Child processes survive their parent on Windows. Workers
   could run on after the app closed. Every worker now joins one job object with
   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and the gate checks that none remain.
3. **Metric projected inputs are not round-tripped.** When all inputs share one metric projected
   CRS (RD New, for example), work happens in it directly. A UTM round trip had moved a test
   point off a polygon edge.
4. **Public layers contain invalid polygons** (water, land use). Tools ask for
   `options.invalid` instead of silently repairing.
5. **A stale bundled data set** under `target/release/data/` (left by an installer build) shadowed
   the repository data set on the desktop. The gate now sets `SOLVOR_DATASET_DIR`.
6. **WebView2 debugging target detaches** on this machine after rendering the zoom-13 view of
   central Delft. The app and document live on, and it is reproducible without Phase 3 code and
   with the previous data set. The desktop spec re-attaches; this should be investigated with the
   desktop rendering budget work.
