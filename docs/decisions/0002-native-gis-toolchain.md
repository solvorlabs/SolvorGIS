# 0002 — Native GIS toolchain, driver set and pack boundaries

**Status:** Accepted (measured on Windows x64) · 2026-11-19

## Decision

1. **Source of native libraries:** conda-forge, pinned with pixi. Versions: GDAL 3.12.3
   (`libgdal-core`, plus the `libgdal-arrow-parquet` and `libgdal-jp2openjpeg` plugins),
   PROJ 9.7.1, GEOS 3.14.1, Cairo 1.18.6 and FreeType 2. The same lock resolves for all four
   desktop triples, and Linux workers can use the same packages.
   We build from source only where conda-forge has no package (Valhalla, see 0004).
2. **Rust bindings:** `gdal` 0.19 / `gdal-sys` 0.12. On Windows and Linux x86_64 we use the
   crate's **prebuilt GDAL 3.12 bindings**. bindgen on MSVC emits `i32` C enums, which the
   `gdal` crate rejects. macOS keeps `bindgen` (no prebuilt bindings ship for Apple targets).
   `scripts/nativeenv.py` provides `GDAL_INCLUDE_DIR`, `GDAL_LIB_DIR` and `GDAL_VERSION`, plus
   space-free paths and rewritten `.pc` files without `*.private` closures. conda-forge's
   Windows `pkg-config` always expands static closures, which pulled in a non-existent `intl.lib`.
3. **Required driver allowlist.** The self-test fails if any of these is missing: GTiff, COG,
   JP2OpenJPEG, Parquet, GPKG, ESRI Shapefile, KML, LIBKML, GeoJSON, CSV, XLSX, OSM, PMTiles,
   MVT, MEM, VRT, SQLite. The full build exposes 193 drivers. Phase 2 adds a runtime allowlist
   (`GDAL_SKIP` and an explicit open-driver list) for untrusted inputs.
4. **Pack boundaries (from measurement):**

   | Component | Files | Size | Zipped | Decision |
   | --- | --- | --- | --- | --- |
   | Core GDAL closure (`gdal.dll` and dependencies) | 47 DLLs | 103.6 MiB | 38.3 MiB | ships in the base install |
   | GDAL data + `proj.db` | — | 11.4 MiB | — | base install (`native/share`) |
   | **Arrow/Parquet plugin increment** | 39 DLLs | **64.3 MiB** | 16.6 MiB | **optional tool pack**, loaded through `GDAL_DRIVER_PATH` |
   | **OpenJPEG (JP2) plugin increment** | 2 DLLs | **0.7 MiB** | 0.2 MiB | **core** (too small to split) |
   | CRS grids | per grid (e.g. RDNAPTRANS2018 0.27 MiB) | — | — | per-region data packs |

5. **Trimming backlog.** ICU data (31.6 MiB, pulled in through libxml2/sqlite) and
   SpatiaLite (12.9 MiB) together make up 43% of the core closure. A narrow GDAL build without
   ICU or SpatiaLite should cut about 45 MiB. That is not needed for the 150 MiB installer
   budget (the Phase 0 installer is 30.7 MiB), so it is tracked as an optimisation rather than
   a blocker.

## Evidence (measured by `pixi run bench`; `.build/evidence/proofs/gis-selftest.json`, `native-sizes.json`)

All 16 self-test checks pass:

- **JPEG2000:** a Sentinel-2 L1C B01 band (1830×1830, EPSG:32631) fully decoded by
  JP2OpenJPEG.
- **COG:** the Sentinel-2 clip shows `LAYOUT=COG` with pixel values matching the manifest; the
  Copernicus DEM tile is also a COG with overviews.
- **GeoParquet:** Overture buildings, 5,860 rows read by the Parquet driver.
- **XLSX:** 5 rows, 4 valid. **CSV:** the coordinate columns become points.
- **Zipped Shapefile:** Natural Earth, 177 features read through `/vsizip/`.
- **KML/KMZ:** 4 features each. **GeoPackage:** layer counts match. **GeoJSON:** GEOS finds the
  three invalid features. **OSM PBF:** reads correctly.
- **PMTiles:** both the GDAL-built and the upstream archive read.
- **Raster round-trips:** GTiff, COG and GPKG preserve geotransform (≤7e-15), CRS and values
  exactly. NoData and scale/offset are honoured.
- **Offline CRS grid:** with `PROJ_NETWORK=OFF`, the RD origin transforms to (155000, 463000)
  within **1.2 mm** with `nl_nsgi_rdtrans2018.tif`. Without the grid, PROJ falls back to the
  0.25 m Helmert transform (error 68 mm).

## Engine rules that came out of Phase 0

- **GDAL caches coordinate operations per process.** Changing the PROJ search path
  afterwards does not change an already-selected operation. CRS grid packs must be on the
  search path when a worker process starts, and installing a grid pack restarts the affected
  workers.
- `gdal` 0.19's `field_as_*` checks NULL but not *unset*. An unset cell reads as 0. Engine code
  must check `OGR_F_IsFieldSetAndNotNull` (see `field_f64` in `rust/gis-engine/src/selftest.rs`).

## Revisit when

- conda-forge changes the default GDAL plugin split, or the base installer approaches budget.
- A target cannot use conda-forge binaries for licensing or ABI reasons (fall back to vcpkg
  for that triple).
