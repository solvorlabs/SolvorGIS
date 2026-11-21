# Phase 6 evidence — search, routing and demographics (Windows 11 x64)

Phase 6 covers **LOCATION-01–04**. Every result below comes from a repeatable command, and its
output is recorded next to this file. Run date: 2026-11-22, on the reference machine from
[0009](../../decisions/0009-platform-matrix-and-budgets.md). Decision:
[0021](../../decisions/0021-search-routing-demographics.md).

| Command | Writes |
| --- | --- |
| `pixi run dataset` | [dataset-build.json](dataset-build.json): products, OSM snapshot, search counts, graph, WorldPop totals |
| `pixi run test` | console; includes the `location` suite and the normalization, coordinate and optimizer unit tests |
| `pixi run exit-gate-phase6 --db native` | [exit-gate.json](exit-gate.json), exports and Playwright reports in `tests/proof-output/phase6/` |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Versioned OSM preprocessing job: coverage, timestamp validation, three independently downloadable outputs, boundary buffer, manifest check before promotion | `build_dataset.py` (`validate_timestamp`, `build_search`, `build_routing`, `verify_products`), `build_graphs.py --region`, catalogue `products` | Gate: manifests match the files, snapshot = the extract's replication time (2026-11-18T21:21:02Z) in all three products, routing coverage = region + 2 km, licences ODbL / CC BY | **Pass** |
| 2 | Forward geocoding and place search: names, aliases, address tags, POI categories, normalization, ranking, partial-address labels, provenance, region-only download | `location/{index,search,normalize}.rs`, `solvor-location-index` | `location.rs` tests on the OSM fixture; gate: a POI, an address against the building that carries it, a partial address, an accented alias, a category, an out-of-region query | **Pass** |
| 3 | R-tree reverse lookup (address, facility, administrative area), straight-line vs route nearest, categories, units, no-result; coordinate input (DD, DMS, UTM) with ambiguity and datum conversion | `search.rs` (`reverse`, `admin_at`), `mod.rs` (`reverse` by route), `coords.rs` | Gate: reverse address, admin hierarchy vs OGR point-in-polygon, nearest pharmacy in km and by walking route, outside the region; DMS and UTM vs PROJ, UTM input, two readings for ambiguous input, ED50 point equal to PROJ's | **Pass** |
| 4 | Route worker and form: directed edges, access by mode, one-way, turn restrictions, distance and static-time objectives, ordered stops, separate optimizer with fixed ends, bounded optimizer, unreachable legs, minutes, data age | `location/routing.rs`, `optimize.rs`, Directions panel | Phase 0 restriction oracle through the routing client; gate: one-way streets from the data set, time vs distance pairs, multi-stop = sum of single legs, three modes, exact optimizer, data age in every answer | **Pass** |
| 5 | O–D matrices (bounded, chunked, input order, distinct unreachable cells); service areas and isochrones (labelled approximation, coverage); route elevation profile with gaps | `analysis/location.rs` (`od_matrix`, `service_area`, `isochrone`), profile API | Gate: matrix cells = single routes, `out_of_coverage` cells empty; isochrones contain the origin and grow; 72 profile samples = bilinear DEM values | **Pass** |
| 6 | WorldPop year and field selectors, count and density styles, population in polygon, buffer and service-area footprints with the Phase 4 rule and metadata; age and sex fields | `location/population.rs`, Population panel, `population` and `populationMap` tools | Gate: catchment totals = OGR fractional oracle; count map = raster sum; density / count = 1 / cell area; 2020 has total only and refuses "female"; female, male and age 0–14 totals = raster sums | **Pass** |
| 7 | Licensed graph reuse, update tooling, packaged local routing, search parity, coverage at region edges, restrictive-route fixtures vs a reference graph, all route actions under network denial | `package.rs` (`includeSearch/Routing/Population`), `package.py` (worker in `routing/`), desktop session | Package estimate lists the search, routing and population roles; restrictive fixtures pass; desktop session with networking blocked: every action, no external request; web = desktop | **Pass** |

## Exit gate

The independent oracles are OGR/GDAL/PROJ/NumPy code in `tests/phase6/exit_gate.py`, not the
Solvor engine.

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Offline place search linked to a correctly constrained route | ✅ Desktop with networking blocked: the top search finds *Stadhuis Delft*. *Directions to* fills the destination, typed coordinates fill the origin, and the route is 744 m in the UI, equal to the API answer. Web: same | ⏳ | ⏳ |
| Drive-time catchment and a reproducible WorldPop total | ✅ Exact service area by car from the Stadhuis, as a 50 m footprint, then WorldPop 2025. Within 5 min: 68,334.824 people; within 10 min: 261,697.115. Both equal the OGR fractional-coverage oracle. Two runs give the same digest | ⏳ | ⏳ |
| Hosted repeat with the same graph and population version | ✅ Same digest (`719f8f80…`), the same totals and the same 2,112 m multi-stop route on web and desktop; the same search order | ⏳ | ⏳ |
| Directed graph | ✅ Four one-way streets picked from the data set (Donkerstraat, Koepoortstraat, Simonsstraat, Oostsingel). Against the one-way, cars detour (943, 680, 478, 414 m); walking goes straight (125, 104, 104, 79 m). Synthetic oracle: one-way and no-left-turn cases as in Phase 0 | ⏳ | ⏳ |
| Multi-stop | ✅ Three stops: legs 744 m + 1,368 m = 2,112 m, each equal to its own route. Optimizer over five stops with fixed ends: exact, 917 s → 768 s, order 1 → 3 → 4 → 2 → 5 | ⏳ | ⏳ |
| Cost matrix | ✅ 3 × 2 in input order. Reachable cells equal single routes within 1 m. The out-of-coverage origin gives two `out_of_coverage` cells with no numbers. Synthetic oracle: `unreachable` cells for the one-way and the island | ⏳ | ⏳ |
| Time vs distance | ✅ Four pairs. Shortest is never longer, fastest never slower. One pair differs strongly: 7,297 m in 430 s against 5,456 m in 486 s. See finding 1 | ⏳ | ⏳ |
| Out of coverage | ✅ A stop in Amsterdam: `offline_coverage`, "outside the routing graph (Delft, Netherlands, including a 2 km boundary buffer)", with the action to download coverage. Search: "not covered" message naming the region | ⏳ | ⏳ |

**Phase 6 is complete for Windows, and the automated gate passes.** Linux and macOS desktop
builds remain open, as in earlier phases; the Linux routing worker build is in CI (experimental).
In CI, the `phase6` job runs this gate. It needs the `graphs` job (region graph) and the
`routing` job (worker artifact).

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| LOCATION-01 | Known addresses and places, reverse one coordinate, an administrative unit, parse and convert coordinates, nearby and nearest facilities; readable coverage response for a missing region | Gate search, reverse, admin, coordinate and coverage checks; `location.rs` fixture tests |
| LOCATION-02 | Different shortest and fastest routes, blocked one-way and restricted turns for cars, distinct walk and cycle permissions | Gate time-vs-distance pairs and data set one-ways; Phase 0 restriction oracle through the routing client (turns, walk vs bike footway) |
| LOCATION-03 | Ordered stops, improved stop order, service areas and drive-time contours, matrix order and unreachable cells, route elevation | Gate multi-stop, exact optimizer, service area and isochrones, matrix, route profile against the DEM |
| LOCATION-04 | Map the selected field and year, a documented catchment estimate over a known raster, units, source and age–sex fields | Gate population maps (count, density), catchment totals vs oracle, field refusal for 2020, female/male/age totals |

## Notes and findings

1. **Valhalla's default "fastest" is not the fastest.** Stock auto costing adds route-preference
   penalties: maneuvers, gates, service roads and living streets. On 2 of the 4 Delft pairs, its
   "fastest" route took longer than the shortest route (494 s against 397 s). `fastest` is now
   the static travel-time objective: those preference penalties are neutral, and penalties for
   legal access limits (destination-only, private) stay. The Phase 0 oracle still passes.
2. **City names crowd out streets.** Every address in Delft contains "delft", so a single
   all-columns candidate query cut at 600 rows dropped the street needed for "Oude Delft 9999".
   Candidates now also come from name and alias matches alone. A test on the data set guards it.
3. **GDAL's OSM driver and per-layer reading.** Reading layer by layer from Rust resets the
   reader and silently loses the polygon layer (no administrative areas). The index builder uses
   `GDALDatasetGetNextFeature`.
4. **WorldPop serves no range requests.** Clipping through `/vsicurl` fails, so the pipeline
   downloads 14 national files (about 18.5 MB each) once and pins their digests.
5. **The search index is 49 MB** for Delft: 124,838 entries, of which 118,759 are addresses.
   Country regions will need address shards (decision 0021).
