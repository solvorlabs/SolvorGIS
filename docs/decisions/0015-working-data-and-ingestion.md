# 0015 — Working data, ingestion, editing and lineage

**Status:** Accepted (Phase 2) · 2026-11-19

## Decision

All user data goes through one Rust crate, `rust/workspace-data` (`solvor-workspace-data`).
The desktop calls it through Tauri commands and the hosted API through HTTP routes, so both
targets run the same probing, import, editing, query and export code.

### Stores

The `FeatureStore` trait has two implementations:

| | Desktop | Hosted |
| --- | --- | --- |
| Store | `projects/<id>/data.gpkg`. GDAL creates the table and the R-tree. rusqlite then does all reads and writes, with `ST_MinX…ST_IsEmpty` registered so the GeoPackage R-tree triggers work | PostgreSQL/PostGIS through sqlx (table `userdata.ud_<id>`), owner-scoped registry |
| Registry and history | `solvor_datasets` and `solvor_edits` tables in the same GeoPackage | the same tables in PostgreSQL (migration 0002) |

Data, registry revision and history change in **one transaction**, so undo can never see a
half-applied edit. SQL is used only for attribute predicates (one AST compiled to SQLite and
PostgreSQL), keyset pagination, and a bounding-box prefilter. **Exact spatial predicates
always run in Rust (GDAL/GEOS)** on both stores, so a filter returns identical IDs locally and
hosted.

### Ingestion

1. **Probe** (`probe.rs`). The driver is identified from the content, and only allowlisted
   drivers are accepted. Archives are opened through `/vsizip/` only within the archive (no
   absolute paths or `..`, with entry and size limits). A Shapefile is usable only when
   `.shp/.shx/.dbf` resolve; a missing `.prj` gives an "unknown CRS" issue with a choice of
   CRS. CSV/XLSX columns are mapped to coordinates by name heuristics, which the user can
   override. The preview reports layers, CRS authority, geometry type, field types, bounded
   sample rows, invalid/empty counts and the destination.
2. **Import** (`import.rs`). Vectors are read in batches of 1 000 into a *staging* table,
   with a row-level issue report (empty or invalid geometry, unparsable coordinates, type
   coercions). The dataset is registered only when the output is complete. Each file in a
   batch is imported independently, so one bad file does not affect the others. Rasters
   (GeoTIFF, COG, JPEG2000) become COGs in the content-addressed blob store with NoData,
   data type and band count preserved. GeoParquet takes a directory of partitions and an
   AOI filter.
3. **Lineage.** Every dataset record carries `lineage[]`, starting with `ingest` (driver,
   source name, size, sha256, provider, upstream version or ETag, time). Later entries are
   `reproject` (with the PROJ pipeline and its accuracy), `repair`, `simplify`, `copy` (a
   working copy of a public dataset at a pinned version), `export` and `refresh`. Public
   datasets are never modified; editing one creates a working copy.

### Editing

* The attribute table pages with keyset pagination on `(sort value, fid)`, with NULLs last
  on both stores. Edits are typed: values are coerced to the field type or rejected.
* The field calculator and the query builder use one restricted expression language
  (`expr.rs`): literals, field references, arithmetic, comparison, `AND/OR/NOT`, `IN`,
  `LIKE`, `IS NULL`, `BETWEEN`, and a fixed set of functions. There is no free SQL. The AST
  is evaluated in Rust for calculations and compiled to SQL for filters.
* Geometry operations are create, delete, move, reshape, vertex edit, split, merge, explode,
  validate, repair (`make_valid`) and simplify (topology-preserving, with the tolerance in
  metres). They run in Rust through GDAL's GEOS bindings. Self-intersections are rejected,
  with a *repair* action offered.
* Every change is a **patch** (a before and after for each feature, plus schema changes).
  It carries the dataset's base revision, and a stale base returns a conflict. Undo applies
  the inverse patch as a new revision, and redo re-applies the patch. Bulk edits are one
  patch. History is written in the same transaction, before the map refreshes its tiles
  (the tile URL carries the revision).

### CRS

`crs.rs` asks PROJ (through a small FFI to the bundled libproj) for the operation that
`proj_create_crs_to_crs` selects. It records that operation's pipeline definition and
accuracy, then transforms with exactly that pipeline. CRS detection uses authority codes only
(`AUTHORITY`/`ID` in WKT, `.prj`, GeoTIFF keys). With no authority match, the import asks
instead of guessing.

## Why

One code path removes desktop/hosted drift, and it makes the parity test meaningful. Running
the exact predicates in Rust keeps PostGIS and GeoPackage results identical, because PostGIS
and SQLite differ at the edges. rusqlite on the GeoPackage gives parameter binding and real
transactions; GDAL's SQL API offers neither.

## Revisit when

* the hosted store needs PostGIS-side analysis (Phase 3 jobs). The registry stays the same;
  only the predicate placement changes;
* datasets exceed the GeoJSON display path (more than 100 000 features). Then switch to
  tiled MVT generation from the store.
