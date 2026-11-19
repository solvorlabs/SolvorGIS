# 0003 — Fixtures, signed large-file manifest and live canaries

**Status:** Accepted · 2026-11-19

## Decision

- **Small fixtures** (22 files, about 9 MB) are committed under `fixtures/small/`. Each one has
  its digest, source, retrieval date, redistribution basis, attribution, original metadata
  and **expected values** in `fixtures/manifest.json`, validated by the `FixtureManifest` schema.
- **Large upstream payloads** (6 files, 74 MB) are git-ignored and listed in
  `fixtures/large/manifest.json`. That manifest is **signed with Ed25519** over its canonical
  JSON (sorted keys, signature removed). The trusted public key is
  `fixtures/large/signing-key.pub`. `pixi run fixture-sync` refuses a manifest signed by any
  other key and refuses bytes whose size or digest differs. The Phase 0 key is a development
  key outside the repository (`~/.solvor-build/keys/`). Release pipelines move it to a secret
  store or HSM.
- **Normal CI runs from fixed bytes only.** `.github/workflows/live-smoke.yml` runs daily. It
  re-downloads the large fixtures against their pinned digests and re-probes Range/CORS
  behaviour (`tests/proofs/source_probes.py`). It alerts but never blocks merges.
- Everything is rebuilt by `pipelines/public-data/build_fixtures.py` (`--only <step>`).

## Fixture set

| Requirement | Fixture | Source / licence | Oracle |
| --- | --- | --- | --- |
| Small OSM extract | `osm/delft.osm.pbf` (64k nodes) | OSM via Overpass, ODbL | counts; graph sanity |
| OSM restriction graph | `osm/synthetic-restrictions.osm` | Solvor, CC0 | independent Dijkstra (`*.expected.json`): shortest≠fastest, one-way, no-left-turn, foot/bike permissions, island, coverage edge, matrix, optimize order, isochrone reach |
| Known invalid geometry | `vector/geometry_cases.geojson` plus an RD New GPKG (projected case) | Solvor, CC0 | invalid fids 2, 4, 8; antimeridian; high latitude; fid/source-id collision; empty/null geometry |
| Two-date optical raster | `raster/s2_firenze_2025-06-13.tif` and `2025-09-19.tif` (B02/B03/B04/B08/SCL), plus TCI clips | Earth Search Sentinel-2 C1 L2A, Copernicus terms | size, geotransform, pixel (100,100), mean NDVI |
| DEM | `raster/dem_firenze_fiesole.tif`; full `Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif` | Copernicus GLO-30 | min/max; terrain probe |
| Analytic DEM | `raster/synthetic_valley_dem.tif` (21×21 AOI plus 1-cell ring) | Solvor, CC0 | D8 codes, upstream counts 21·(r+1), basin 441 cells, stream line |
| Population grid | `raster/worldpop_delft_2025.tif` | WorldPop R2025A, CC BY 4.0 | sum 93,797.9 people, 3,318 cells |
| Dated observations | `observations/ghcnd_NLM00006260_2025-06.csv` | NOAA GHCN-Daily, public domain | 90 rows, TMAX 15.0–31.8 °C, QC flags |
| JPEG2000 scene | `large/T31UET_20250404T104641_B01.jp2` | Sentinel-2 L1C on GCP | full decode |
| GeoParquet (real encoding) | `vector/overture_buildings_delft.parquet` | Overture, ODbL | 5,860 rows, 248 with height |
| Coordinate workbook | `table/coordinates.xlsx` and `.csv` | Solvor, CC0 | 4 valid rows, 1 invalid |
| Zipped Shapefile | `vector/ne_110m_admin_0_countries.zip` | Natural Earth, public domain | 177 features, Fiji antimeridian envelope |
| KML/KMZ | `vector/places.kml` and `.kmz` | Solvor, CC0 | 4 features |
| GeoPackage | `vector/delft.gpkg` (roads, buildings) | from the OSM extract, ODbL | layer counts |
| Vector tiles | `tiles/delft.pmtiles` (GDAL-built); `large/firenze.pmtiles` | ODbL | layers |
| NoData / scale-offset | `raster/nodata_scale_offset.tif` | Solvor, CC0 | scaled values |
| CRS grid | `large/nl_nsgi_rdtrans2018.tif` | NSGI via PROJ-data, public domain | RD origin within 5 mm |
| Font | `fonts/NotoSans-Regular.ttf` | OFL-1.1 | embedded subset in PDF |

## Revisit when

- A required public source stops allowing redistribution (keep only its manifest and a
  derived, redistributable sample).
