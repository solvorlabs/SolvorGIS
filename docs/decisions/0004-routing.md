# 0004 — Routing: Valhalla library worker, Linux-built graphs

**Status:** Accepted (Windows measured) · 2026-11-19

## Decision

1. **Worker.** `workers/routing` links **Valhalla 3.9.3's library** (`tyr::actor_t`) into a small
   C++20 executable that speaks JSON lines over stdio. Actions: route, optimized_route, matrix,
   isochrone, expansion, locate, status. It does not use the upstream HTTP daemon or
   prime_server, so every OS runs the same code path. All Valhalla logging goes to stderr,
   because stdout carries the protocol.
2. **Windows build without vcpkg.** Valhalla is configured library-only (no tools, data
   tools, services, HTTP, bindings, tests or GeoTIFF). It builds against conda-forge Boost
   1.92 headers, Protobuf 7.35, zlib and lz4 from the pixi `routing` environment, using MSVC
   (VS 2026 Build Tools, toolset 14.51), CMake 4.1 and Ninja. The worker bundle is 10.6 MiB:
   a 6.3 MiB executable plus Protobuf-lite, Abseil, zlib and the VC runtime. A clean build takes
   about 10 minutes on 16 threads.
3. **Graphs are built on Linux** with the pinned `ghcr.io/valhalla/valhalla:3.9.3` image
   (`pipelines/public-data/build_graphs.py`) as one-file tile extracts. Windows loads those
   bytes unchanged: tile portability is verified.
4. **Matrices use `timedistancematrix` (exact one-to-many Dijkstra).** Stock **CostMatrix
   failed the oracle**. For A→B it returned the direct residential path (cost 102, 1.0 km),
   while route and the oracle found the faster primary-road path (cost 77.4, 2.2 km). The worker
   forces `thor.source_to_target_algorithm = timedistancematrix`. Large matrices will be
   chunked (Phase 6), and any approximate algorithm used for them must be disclosed to the user.
5. **Isochrone semantics.**
   - **Service areas use edge `expansion`.** It returns exact per-edge durations and distances
     and matches the oracle's reachable set.
   - **Polygon isochrones are labelled approximations.** On the oracle graph the 30 s and
     0.8 km polygons fall 263 m and 225 m short of the exact reach, because of grid contouring.
     Tests check robust interior and exterior points and record the shortfall.
6. **Distance and time objectives.** Stock `auto` costing with `shortest: true` reproduces the
   distance-optimal oracle route exactly. A custom costing extension is **not** needed.

## Evidence (measured by `pixi run bench`; `.build/evidence/proofs/routing-proof.json`, `graph-build.json`)

Synthetic oracle, all on Windows using Linux-built tiles:

| Case | Expected | Got |
| --- | --- | --- |
| fastest A→B (auto) | 2200 m via C, D | 2202 m via C, D (79.3 s) |
| shortest A→B (auto, `shortest`) | 1000 m direct | 1000 m (120 s) |
| one-way F→E auto / walk | 1800 m via H, G / 800 m | 1802 m / 800 m |
| no-left-turn J→L auto / walk | 1406 m via M / 1300 m via K | 1407 m via M / 1301 m via K |
| walk / bike P→Q | 600 m footway / 1600 m via R, S | 600 m / 1602 m |
| island A→U | no path | error 442 |
| outside coverage | error | error 171 |
| matrix A,E × B,F | [[2200, ∅], [∅, 800]] | [[2202, null], [null, 800]] |
| optimize A,{B,C},D | A,C,B,D | A,C,B,D |
| service area 30 s / 0.8 km | reaches C, not D or B | reaches C, not D or B |

On the Delft OSM graph (2 tiles, 460 KB), warm route p50 is 1.4 ms (auto), 1.6 ms (walk) and
1.4 ms (bike). The worker is ready 3.1 ms after the actor loads, or 19 ms after process spawn.

## Revisit when

- Large country graphs show CostMatrix is needed for performance. If so, validate it against
  `timedistancematrix` on sampled cells and disclose the approximation.
- macOS or Linux builds diverge (the same recipe should work against conda-forge there; not
  yet run).
