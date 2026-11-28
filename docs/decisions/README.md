# Decision records

Each record states the decision, the evidence behind it (benchmark or delivery reason) and
what would make us revisit it. Measurements were taken with the proofs
in `tests/proofs` (`pixi run bench`) and the end-to-end gates in `tests/gates` (`pixi run gate-<area>`);
rerunning them writes fresh results to `.build/evidence/`.

The records were written during development, which ran in numbered phases (Phase 0 toolchain
proofs through Phase 8 release hardening); some records mention the phase they belong to.

| # | Decision | Status |
| --- | --- | --- |
| [0001](0001-repository-and-pinning.md) | Repository layout, pinned toolchains and root targets | Accepted |
| [0002](0002-native-gis-toolchain.md) | Native GIS toolchain from conda-forge via pixi; driver set and pack boundaries | Accepted (Windows measured) |
| [0003](0003-fixtures.md) | Fixture set, signed large-file manifest, live canaries | Accepted |
| [0004](0004-routing.md) | Valhalla library worker; Linux-built graphs; exact matrix; isochrone semantics | Accepted (Windows measured) |
| [0005](0005-hydrology.md) | GRASS r.watershed as an optional, separately distributed tool pack | Accepted with conditions |
| [0006](0006-print-export.md) | Cairo print scene renderer; bounded-band raster output | Accepted (Windows measured) |
| [0007](0007-scratch-and-recovery.md) | Workspace layout, scratch disposal and crash recovery | Accepted (design) |
| [0008](0008-desktop-shell.md) | Tauri 2 + system webview; native raster tile path; offline enforcement; signing | Accepted for Windows; Linux/macOS pending |
| [0009](0009-platform-matrix-and-budgets.md) | Target OS matrix, floors and budget ratification | Partially ratified |
| [0010](0010-offline-packs.md) | Download pack model and source delivery paths | Accepted (design + measured sources) |
| [0011](0011-public-data-pipeline.md) | Minimal public data pipeline; one immutable, signed data set per region; stable feature IDs | Accepted (Windows measured) |
| [0012](0012-hosted-projects-and-publishing.md) | Hosted API on PostGIS; cookie sessions; consent-based publishing of committed revisions; unpublish | Accepted |
| [0013](0013-workspace-state-and-selection.md) | Shared workspace and transports; project file v2 and migrations; render hit-test vs exact selection | Accepted |
| [0014](0014-responsive-and-keyboard.md) | Responsive layouts and keyboard access | Accepted; navigation test pending |
| [0015](0015-working-data-and-ingestion.md) | One working-data crate for desktop and hosted; probe → staged import; reversible patches; exact predicates in Rust; PROJ pipelines | Accepted |
| [0016](0016-services-and-refresh.md) | Live tile/WMS layers vs editable snapshots (WFS, OGC API, REST, STAC); conditional refresh that never drops the last verified data | Accepted |
| [0017](0017-project-packages.md) | Project packages: exact tile plans, content-addressed resumable transfer, `.sgispack` files, deduplicated storage | Accepted |
| [0018](0018-analysis-and-jobs.md) | One analysis engine on files (in-process or isolated worker); typed jobs with leases, chains, recipes; explicit result-changing choices | Accepted |
| [0019](0019-rasters-imagery-weather-time.md) | Raster/EO tools in the job engine on one explicit grid; asked-for resampling and reflectance scaling; STAC search saved for offline; display styles never change values; UTC half-open frames; labelled weather products | Accepted |
| [0020](0020-terrain-water-3d.md) | Elevation source registry and Terrain-RGB tiles from the analysis file; Horn surfaces with halos and asked-for units; native Priority-Flood/D8 hydrology with disk-backed grids (GRASS results as oracle); 3D terrain and labelled building heights | Accepted |
| [0021](0021-search-routing-demographics.md) | One OSM preprocessing job with three products (tiles, search index, routing graph) checked against their manifests; Rust-built FTS5/R-tree search with shared normalization and labelled partial matches; leg-by-leg routing with typed coverage errors, an own exact/heuristic stop optimizer, chunked exact matrices, exact service-area catchments; WorldPop fields per year with the count-preserving rule | Accepted |
| [0022](0022-comparison-cartography-charts-print.md) | Project schema v4 with typed styles, labels, comparison, layouts, charts and dashboards; one styling rule set in TS and Rust with shared cases; linked panes by origin tag per frame; explicit chart cross-filter; one versioned print scene for preview and every export, staged and read back | Accepted |
| [0023](0023-basemaps-online-offline-custom.md) | Online basemaps from free providers by default (OpenFreeMap, VersaTiles, EOX 2016, AWS Terrain Tiles) merged under the project's layers; offline areas downloaded within provider limits with style, fonts and sprite; your own basemaps (style/XYZ/PMTiles links, PMTiles/MBTiles files, images); project schema v5; how-to guides | Accepted |
| [0024](0024-works-anywhere.md) | Outside the installed region (online, never in test sessions): Photon place search and reverse lookup; start location for new projects; identify basemap features; elevation, profiles and 3D from AWS Terrain Tiles and basemap buildings; every data set layer for the view (OpenStreetMap via Overpass, imagery search, Terrain basemap); directions, stop order, drive-time areas and travel matrices via the FOSSGIS Valhalla server; nearby places; Copernicus DEM for the view (terrain tools); WorldPop population; the basemap inside offline packages; the on-screen basemap printed as an image for the exact frame | Accepted |
| [0025](0025-release-hardening.md) | Windows-only first release; per-capability test assertions; region packs for any area and a country pack; signed tool packs and signed, on-request updates; newer-format projects open read-only; offline installer; production-like staging (separate data plane, least-privilege accounts, TLS edge with CDN cache rules, backup/restore drill), metrics and alerts, per-user quotas; outage simulations; budgets measured in the real app | Accepted (open items listed) |
| [0026](0026-linux-desktop.md) | Linux desktop: `.deb` and AppImage (x86_64); pixi GIS libraries bundled by symbol checks against the system WebKitGTK stack (system, bundled, pinned or isolated); one SQLite per process; no build-machine paths at run time; AppImage-only in-app updates; tested over WebDriver in a network namespace with an online check | Accepted for Ubuntu 24.04 x64 |
