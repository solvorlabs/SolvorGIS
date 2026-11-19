# Phase 2 evidence — ingestion, downloads and local data management (Windows 11 x64)

Phase 2 covers **ING-01–06**, **EDIT-01–05** and **OUT-05**. Every result below comes from a
repeatable command, and its output is recorded next to this file. Run date: 2026-11-19, on the
reference machine from [0009](../../decisions/0009-platform-matrix-and-budgets.md).

| Command | Writes |
| --- | --- |
| `pixi run test` (with `SOLVOR_TEST_DATABASE_URL` for the hosted tests) | console; includes the `solvor-workspace-data` suites |
| `pixi run exit-gate-phase2 --db native` | [exit-gate.json](exit-gate.json), Playwright reports in `tests/proof-output/phase2/` |
| `pixi run python tests/phase2/samples.py` | the import samples (the gate also writes them) |

Decisions: [0015](../../decisions/0015-working-data-and-ingestion.md) (working data, import,
editing, lineage), [0016](../../decisions/0016-services-and-refresh.md) (services and refresh),
[0017](../../decisions/0017-project-packages.md) (project packages).

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Content probing, driver allowlist, and an import preview (layers, CRS authority, coordinate columns, geometry type, invalid/empty counts, destination). Batch reads, per-file isolation, row-level issues, Shapefile component resolution, archive scope, and complete output before registration | `workspace-data/src/probe.rs`, `import.rs`; `AddData.tsx` | `ingest.rs` (6 tests); e2e *ING-01*; gate API sweep | **Pass** |
| 2 | Format adapters, in order: GeoJSON, GeoPackage, GeoTIFF → Shapefile, CSV/Excel, KML/KMZ → COG, JPEG2000, GeoParquet (plus GeoJSONSeq and FlatGeobuf). NoData and field types are preserved | same; rasters become COGs in the blob store | gate: one real sample per driver (table below); `ingest.rs` value checks | **Pass** |
| 3 | Raster and vector tiles, WMS GetMap, WFS paging and axis order, OGC API next links, a REST adapter, and STAC search. Conditional refresh state is kept apart from the data; refresh runs on a schedule or on request, rate limited | `services/` ([0016](../../decisions/0016-services-and-refresh.md)) | `services.rs`; gate API sweep; e2e *ING-02..05* (an upstream REST change gives a new revision) | **Pass** |
| 4 | Package planner with exact tile sizes; installer; `.solvorpack` file import; verified ranged resume; corruption repair; storage controls; deduplication across projects | `package.rs`, `pmtiles.rs`, `blobs.rs` ([0017](../../decisions/0017-project-packages.md)); `OfflinePanel`, `ProjectPicker` | `packages.rs`; e2e *OUT-05*; desktop `@pkg-start` / `@pkg-resume` | **Pass** |
| 5 | Attribute table (keyset paging), typed edits, and a restricted expression AST for the calculator. Create, delete, move, reshape, split, merge, explode, vertex edit, snapping, validation, repair and simplify. Reversible patches with revision checks, one transaction per bulk edit, and history written before the tiles refresh | `edit.rs`, `expr.rs`, `store/`; `AttributeTable`, `EditTools`, `editing.ts` | `editing.rs` (4 tests); `expr.rs` unit tests; e2e *EDIT-01..05*; desktop `@offline-edit` | **Pass** |
| 6 | Query builder (attribute and spatial), CRS transformation with recorded PROJ pipelines, and a provenance inspector fed by lineage. Public originals are immutable. The same filters give the same results on GeoPackage and PostGIS | `query.rs`, `crs.rs`, `derive.rs`; `DetailsPanel` | `editing.rs` (filters, reprojection, lineage); `web-api/tests/userdata.rs` (hosted and local IDs are identical) | **Pass** |

## Import sample per driver (gate API sweep, hosted PostGIS store)

| File (source) | Driver (probed) | Kind | Features / stored | Imported / read | EPSG |
| --- | --- | --- | --- | --- | --- |
| delft-roads.geojson (OSM) | GeoJSON | vector | 1,291 | 1,291 / 1,291 | 4326 |
| delft-buildings.geojsons (OSM) | GeoJSONSeq | vector | 4,775 | 4,775 / 4,775 | 4326 |
| delft.gpkg (OSM) | GPKG | vector | 1,570 | 1,570 / 1,570 | 4326 |
| delft-buildings-rd.zip (OSM in RD New) | ESRI Shapefile | vector | 4,775 | 4,775 / 4,775 | 28992 |
| ne_110m_admin_0_countries.zip (Natural Earth) | ESRI Shapefile | vector | 177 | 177 / 177 | 4326 |
| coordinates.csv | CSV | vector | 4 | 4 / 5 (row 5 has no latitude and is reported) | 4326, assumed from the lon/lat columns |
| coordinates.xlsx | XLSX | vector | 4 | 4 / 5 | 4326 |
| places.kml, places.kmz | LIBKML | vector | 4, 4 | 4 / 4 each | 4326 (altitudes dropped: stores are 2D) |
| overture_buildings_delft.parquet (Overture) | Parquet | vector | 5,860 | 5,860 / 5,860 | 4326 |
| delft-roads.fgb (OSM) | FlatGeobuf | vector | 1,291 | 1,291 / 1,291 | 4326 |
| worldpop_delft_2025.tif (WorldPop) | GTiff | raster | 14 KB COG | — | 4326 |
| s2-firenze-tci-cog.tif (Sentinel-2) | GTiff (COG) | raster | 978 KB COG | — | 32632 |
| s2-firenze-tci.jp2 (Sentinel-2) | JP2OpenJPEG | raster | 931 KB COG | — | 32632 |

The same sweep covered every service type:

* WMS: live layer.
* WFS: 2,500 features over several pages, with lat/lon axis order detected.
* OGC API Features: 2,500 features.
* REST feed: mapped to a layer.
* STAC search by bounds and date: 2 items.
* XYZ tiles and PMTiles: live layers.

## Readable recovery (exit-gate condition)

| Case | Answer | Recovery |
| --- | --- | --- |
| Shapefile without `.prj` | 422 `invalid_crs`: "the coordinate reference system of delft_roads.shp is unknown; choose one (for example EPSG:28992) and import again" | The action says "Choose the coordinate reference system…". Importing again with EPSG:28992 succeeds, through the API and in the UI |
| Non-spatial file (`notes.docx`) | 422 `unsupported_format`: "…is not a supported vector format" | Nothing is imported; other files in the batch are unaffected |
| Shapefile without `.dbf` | 422 `unsupported_format`: "the Shapefile is missing .dbf and cannot be read" | Add the missing file |
| WMS layer without Web Mercator | 422 `invalid_crs`: "…not offered in Web Mercator (EPSG:3857), which the map needs. It offers: EPSG:4326, EPSG:28992" | Choose another layer or service |
| REST feed addressed as WFS | 400: "…did not return WFS capabilities (is this a WFS address?)" | Choose the right service type |
| WFS with GML output only | 422 `unsupported_format`: "…no GeoJSON output (only GML)… Use the provider's OGC API Features or GeoJSON endpoint" | Use another endpoint |
| Upstream answering 500 | 502 `upstream_unavailable`: "…answered HTTP 500 (the service had an internal error)" | A failed refresh keeps the last verified revision (`services.rs`) |
| Tile URL answering HTML | 400: "the tile service returned text/html instead of images" | Correct the URL |
| Services while offline (desktop) | The Add Data panel says "Working offline: services are not available." | Use installed packages |

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| ING-01 | Import pinned format examples and compare counts, coordinates, fields and raster values; round trips; CSV and XLSX coordinate mapping | Sweep table above. `ingest.rs` (`geojson_gpkg_shapefile_kml_kmz`, `csv_and_xlsx_coordinate_mapping`, `geotiff_jpeg2000_cog_and_parquet`). Export round trips in `editing.rs`: GPKG, GeoJSON, Shapefile, CSV, KML, GeoParquet, FlatGeobuf and XLSX are exported and re-imported with equal counts |
| ING-02 | Several files including a bad one; independent results; CRS from authoritative metadata; target schema and CRS | `bad_files_fail_independently_with_readable_errors`. e2e *ING-01*: CSV, an unsupported file, and a missing `.prj` with recovery. The RD New Shapefile keeps EPSG:28992 |
| ING-03 | Field and geometry failures with row details; bounds, CRS, resolution and dates compared with metadata, including missing metadata | Row-level issue table (e2e: "1 issue(s)"). `ingest.rs` checks CRS method, NoData and bounds. A missing `.prj` gives "unknown" |
| ING-04 | COG windows read through verified ranges; Sentinel JPEG2000; partitioned and AOI-filtered GeoParquet; the same from local packs offline | `services.rs`: a remote COG window, where only the AOI is stored. JP2 sample. GeoParquet AOI in `ingest.rs`. Offline reopen of a package (desktop `@offline-edit`) |
| ING-05 | Raster and vector tile sets; WMS GetMap projection; WFS paging; OGC API paging with complete IDs | `services.rs`; the sweep; e2e *ING-02..05*: a WMS layer on the map, WFS 2,500 features, OGC API 2,500 features |
| ING-06 | REST payload mapped to a layer; an upstream change refreshes URL and feed; STAC by bounds and date; packaged records | e2e: a REST snapshot of 3 stations, then an upstream change gives "2 features" and a new revision. `services.rs`: ETag gives `not_modified`, and `packaged_query` answers the same as the live search |
| EDIT-01 | Page and sort; change one and several typed values; add a field; calculate for selected records; edits persist; the source revision stays intact | e2e *EDIT-01..05*: inline edit, calculator into a new `area_ha` field. After a reload the layer is at revision 6 with the edit kept, and public "Water bodies" stays at `osm-zh-261118` with the same query count. Bulk edits in `editing.rs` |
| EDIT-02 | Create, delete, reshape, split, merge, move; shift a vertex; snapping; flag self-intersections; undo and redo; tile invalidation | `geometry_editing_validation_undo_redo`. e2e: a polygon drawn with the edit toolbar, and undo/redo in the table. Tile URLs carry `?rev=` |
| EDIT-03 | Repair a self-intersection; keep multipart parts; simplify to a tolerance | `repair_multipart_and_simplify` |
| EDIT-04 | UI query with spatial and attribute conditions; stable IDs; reproject with expected coordinates and metadata | `spatial_and_attribute_filters_reprojection_lineage_export`; hosted and GeoPackage IDs are identical (`userdata.rs`); e2e attribute filter |
| EDIT-05 | Provider, version, source and the chain of transformations after reprojecting, deriving and reopening | Lineage panel (e2e: `copy` then `export` steps); `editing.rs` lineage chain with the PROJ pipeline |
| OUT-05 | Download an area and zoom range; resume interrupted transfers; import on a clean instance; open offline with styles and credits; deduplicate across two projects | e2e *OUT-05*: estimate, build, anonymous link, ranged responses (206). Desktop sessions below. `packages.rs`: container import on a clean store, deduplication across two packages, repair |

## Exit gate status

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Import one real sample per driver | ✅ 14/14 samples across 11 drivers, into the hosted PostGIS store. The same formats import into the desktop GeoPackage store in `ingest.rs` | ⏳ | ⏳ |
| Build a project package | ✅ built in the hosted UI: 30 entries, 15.0 MiB (zoom 12–15, imagery, 6 user layers) | — | — |
| Interrupt and resume the download | ✅ The desktop app was closed at 34% (5.4 MB), leaving a 2.6 MB partial file. After relaunch, the same link resumed with `Range` (HTTP 206). 5.6 MB were kept and not downloaded again, and every file was verified by SHA-256 before install | ⏳ | ⏳ |
| Reopen with networking blocked | ✅ WebView2 with a dead proxy and DNS failure, a GDAL proxy, and `SOLVOR_FORCE_OFFLINE`. The canary request was blocked, and no other request left the app | ⏳ | ⏳ |
| Edit, undo, export and reload a working layer while preserving the pinned public source | ✅ Hosted: edit, undo, redo, calculator, draw, export, reload. Desktop offline: edit, undo, redo, then export to a GeoPackage, which GDAL reads back with both the hosted and the offline edit. After a relaunch the edit and revision persist; the public layer still shows revision `osm-zh-261118` and cannot be edited | ⏳ | ⏳ |
| Readable recovery for an unsupported service, format or CRS | ✅ 8 cases in the API sweep and 3 in the hosted UI, plus the offline service notice | — | — |

**Phase 2 is complete for Windows, and the automated gate passes.** Linux and macOS runs remain
open, as in Phase 1. In CI, the `phase2` job of `.github/workflows/ci.yml` runs this gate on
`windows-2025`.

## Notes and findings

1. **Cargo kept a stale release build of `solvor-contracts`.** It still had project schema 2 after
   the schema moved to 3, and cargo reported it as fresh. The hosted API then refused v3 documents.
   The fix was `cargo clean --release -p solvor-contracts`. If it recurs, look for "newer than
   this build supports" in `web-api.log`.
2. **KML altitudes broke the PostGIS store** ("Geometry has Z dimension but column does not").
   All write paths now store 2D (`import::iso_wkb`), as decision 0015 specifies.
3. **Packages dropped the low-zoom overview archive.** Its zooms (0–8) were below the requested
   range. The style then referenced a missing source, and MapLibre never became idle. Overview
   archives are now packaged in full, clipped to the area. The style compiler also drops layers
   whose source is missing, so a package that has no tiles for some source still renders.
4. **Resumed downloads reported progress from zero.** Progress now counts the bytes kept from the
   interrupted attempt.
5. **Publishing excludes non-public layers.** The v3 example project has a user layer and a live
   WMS layer. Publishing leaves both out and lists them in `excludedLayers`.
6. **WebView2 screenshots over CDP are blank.** On failure, the desktop spec records the page
   text, console errors and failed requests next to the session state file instead.
