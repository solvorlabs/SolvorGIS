# 0021 — Search, routing and demographics

**Status:** Accepted (Windows measured) · 2026-11-22

## Decision

1. **One OSM preprocessing job, three products.** `build_dataset.py` validates the regional
   extract's replication timestamp against the pin (to within a day). It refuses an undated
   snapshot, or one with objects newer than its replication time. From one snapshot it builds
   three products, listed in the catalogue's `products`, each downloadable on its own:
   - map tiles (`osm-<region>.pmtiles` plus the feature store);
   - the search index (`search/search-<region>.sqlite`);
   - the routing graph (`routing/graph-<region>.tar` plus `routing/valhalla.json`).

   Each product records the OSM revision and snapshot time, a digest, and its schema or builder
   version. Coverage:
   - The search index covers the region box.
   - The routing graph covers the region plus a documented **2 km boundary buffer**
     (`routing.bufferM`), so routes that leave the box near its edge still work.

   **Promotion check.** Before signing, the build re-reads the index's `meta` table and the
   graph tar, and stops if a manifest does not match: OSM revision, snapshot, schema version,
   digest, or the pinned Valhalla tag. Hosts repeat the check when they open the index; one
   built from another revision is refused.

   **Where the graph is built.** The routing graph needs the pinned Linux container. Windows
   builds reuse a graph from `build_graphs.py --region` (the CI `graphs` job) when its OSM data
   digest matches the buffered cut, and run Docker themselves otherwise.
2. **Search index.** SQLite with:
   - FTS5 over normalized name, aliases, address and category text;
   - an R-tree over entry boxes;
   - full administrative polygons and street lines;
   - a category synonym table (English and Dutch);
   - a `meta` table.

   **Builder and normalization.** The builder is Rust (`solvor-location-index`, GDAL's OSM
   driver read with `GDALDatasetGetNextFeature`), so index and queries share one normalization:
   NFKD, combining marks removed, `ß→ss` and similar, lower case, punctuation → space.
   Original spellings and aliases are stored for display:
   - `alt_name`, `old_name`, `official_name`, `short_name`, `loc_name`, `int_name`, `reg_name`;
   - `name:*`.

   **Entry kinds.** Entries are places, POIs, addresses (nodes and buildings with
   `addr:housenumber`), streets (named roads grouped by name and proximity) and administrative
   areas (levels 2–10). Feature IDs use the data set encoding and name the data set layer that
   holds the same feature, so a result can highlight it on the map.
3. **Ranking.** Candidates come from FTS5; every word must match, the last one as a prefix.

   Score = 0.6·match quality + 0.25·class prior + 0.15·vicinity (0.7·quality + 0.3·class prior
   without a vicinity point). The vicinity factor is 1 / (1 + d / 3 km).

   | Match | Quality |
   | --- | --- |
   | Exact name | 1.0 |
   | Exact alias | 0.95 |
   | Name prefix | 0.9 |
   | All words in the name | 0.8 |
   | All words across name and aliases | 0.75 |
   | Words across name and address | 0.7 |

   Query handling:
   - **Categories.** A query that is exactly a category term ("apotheek", "cafe") returns that
     category, nearest first.
   - **House numbers.** A query with a house number matches that number on the street. If the
     number is not mapped, the street is returned with `partial` set and quality 0.6; no point
     is ever invented.
   - **No answer.** The response names the installed region and says other places are not
     covered.
4. **Reverse lookup and coordinates.**

   Reverse lookup:
   - Distances are geodesic for points. Streets use the distance to the line (local
     equirectangular projection).
   - It takes a kind or category filter, a radius and a unit (m, km or mi).
   - The administrative hierarchy comes from exact point-in-polygon tests.
   - **Nearest by route** re-ranks the 10 nearest by straight line with an exact one-to-many
     matrix; the response says so (`rankedBy`).

   Coordinate parsing is separate from search, and every reading of ambiguous input is shown,
   latitude-first first:
   - decimal degrees, degrees and minutes, degrees, minutes and seconds, UTM, and RD New;
   - two bare numbers that are both valid latitudes give two readings;
   - a UTM letter that is both a hemisphere and a latitude band is checked against the band.

   **Datums.** ETRS89 and ED50 input is converted with PROJ, which may not use a ballpark
   operation. The transformation and the shift in metres are reported.
5. **Routing client.** One routing-worker process per graph, with JSON lines over stdio, a
   reader thread, a 120 s call timeout and one restart.
   - **Coverage first.** A stop outside the graph's coverage box fails with
     `offline_coverage`, naming the region and the buffer, before the worker is asked.
   - **Legs.** Routes are computed leg by leg. An impossible leg (island, one-way, access rule,
     turn restriction) is reported as unreachable with a reason, while the other legs still
     show. Totals cover the reachable legs and say so.
   - **Objectives.** `fastest` minimises **static travel time**. Valhalla's route-preference
     penalties are set neutral: maneuvers, gates, the service-road penalty and factor, and
     living-street avoidance. Penalties for legal access limits (destination-only, private) stay.
     With stock preferences, the "fastest" route took longer than the shortest one on 2 of the
     4 Delft gate pairs (for example 494 s against 397 s). With neutral preferences it never
     does. `shortest` is the costing's `shortest` flag (decision 0004).
   - **Modes.** car = `auto`, walk = `pedestrian`, bike = `bicycle`.
   - **Data age.** Every answer carries the OSM snapshot, graph version and Valhalla version.
6. **Optimize, matrix and reach.**
   - **Stop-order optimization** is separate from routing. It keeps the first and/or last stop
     fixed:
     - exact Held–Karp up to 9 movable stops;
     - beyond that, nearest neighbour then 2-opt and or-opt local search, up to 50 stops,
       labelled as a heuristic;
     - never worse than the given order;
     - more than 50 stops is refused.
   - **Matrices** run as jobs:
     - `timedistancematrix` (exact), chunked into 50 × 50 calls, at most 250 × 250 per job;
     - unroutable points are pre-checked with `locate`;
     - rows keep input order;
     - cells are `ok`, `unreachable`, `out_of_coverage` or `no_road_nearby`, with empty numbers
       when not `ok`.
   - **Service areas** are exact edge expansion: edges whose far end is reached within the
     limit. An optional buffer turns them into a footprint polygon per contour; this is the
     catchment shape for population.
   - **Isochrone polygons** are Valhalla grid contours, labelled approximate, with the Phase 0
     measured shortfall.
7. **Population.**

   The product:
   - WorldPop Global2 R2025A, constrained, 100 m, clipped to the routing coverage.
   - 2025: total, female, male, age 0–14, age 15–64 and age 65+. Age 15–64 is female + male −
     0–14 − 65+, all from the age-sex product.
   - 2020: total only.
   - A field missing from a year is refused, with the available fields listed. Nothing is
     borrowed from another year.

   Estimates:
   - They use the Phase 4 fractional rule (count-preserving).
   - They record the product, year, units, rule, grid and licence.
   - They flag footprints that extend past the grid.
   - Per-zone values are reported for display.

   Maps: a population map is either people per cell or people per km². Density divides by each
   cell's ellipsoidal area.
8. **Packages.** Package requests can include or leave out the search index, the routing graph
   and the population rasters (`includeSearch`, `includeRouting`, `includePopulation`). These
   are copied whole when their coverage meets the area, so their manifests stay valid. The
   planner warns that they are not cut to the area. **Desktop installers** ship the routing
   worker and its DLLs in `<install dir>/routing/`.

## Why

**Search.** A Rust builder shares the query code, so build and query cannot drift on
normalization. FTS5 and R-tree are built into the SQLite we already ship.

**Routing.** Routing leg by leg is the only way to report one bad leg without losing the whole
route; Valhalla fails the entire request otherwise. An own optimizer gives the distance
objective, fixed endpoints and an honest "exact vs heuristic" label; Valhalla's
`optimized_route` only optimizes time.

**Catchments.** Footprints of exact service areas give a reproducible catchment, so the WorldPop
total of a drive-time area is the same every run and on both hosts. Isochrone polygons stay
available but are labelled approximate.

## Consequences

- The search index for Delft is 49 MB (124,838 entries; 118,759 are addresses). Addresses
  dominate the size. Country-scale regions will need per-municipality address shards.
- The routing graph is built on Linux only. Windows CI depends on the `graphs` job's artifact
  when the data set cache misses.
- Search coverage is the region box, while routing covers the box plus 2 km. A place in the
  buffer can be routed to by coordinates but not found by name.

## Revisit when

- More than one region is packaged (per-region product selection in the planner).
- A traffic or time-dependent speed source becomes part of the pinned inputs.
- Linux and macOS desktop builds run the routing worker (same recipe, not yet run).
