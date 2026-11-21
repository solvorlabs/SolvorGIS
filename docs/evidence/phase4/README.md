# Phase 4 evidence: rasters, imagery, weather and time (Windows 11 x64)

Phase 4 covers **ANALYSIS-04**, **EO-01–07** and **TIME-01–02**. Every result below comes from a
repeatable command, and its output is recorded next to this file. Run date: 2026-11-21, on the
reference machine from [0009](../../decisions/0009-platform-matrix-and-budgets.md).
Decision: [0019](../../decisions/0019-rasters-imagery-weather-time.md).

| Command | Writes |
| --- | --- |
| `pixi run test` | console; includes the `raster`, `eo`, `services` and `jobs` suites and `time.test.ts` |
| `pixi run exit-gate-phase4 --db native` | [exit-gate.json](exit-gate.json), Playwright reports and exported COGs in `tests/proof-output/phase4/` |
| `pixi run python pipelines/public-data/build_fixtures.py --only eo` | the cloudy Sentinel-2 date and the Landsat 9 clip, with their manifest entries |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | CDSE STAC search with filters, paging and offline materialization | `services/stac.rs` (CQL2 cloud filter, also enforced client-side; footprints with acquisition details and asset links; `account` marks), `eo.rs` (assets clipped on the source grid; offline lookup) | `services.rs` (cloud filter, footprint fields, offline lookup equals online); `eo.rs` (asset added with time and provenance; account-only asset refused); live CDSE search checked by hand (CQL2 accepted, assets are `s3://`) | **Pass** |
| 2 | Raster math executor: windowed reads, block writes, explicit CRS, grid, resampling and NoData | `analysis/raster/mod.rs` (`Grid`, `OnGrid`, `RasterWriter`), `calc.rs` | `raster.rs`: calculator NoData and division by zero; misaligned input asks for `options.resampling` | **Pass** |
| 3 | Bands, composites, contrast, resampling, mosaic, clip, mask, S2 cloud mask, COG outputs | `ops.rs`, `sensor.rs`, `raster.rs` (`RenderStyle`), `RasterStyleEditor` | `raster.rs`: mosaic of two halves equals the original (geotransform at the seam); clip keeps values and NoData on the source pixels; 20 m average against its four 10 m pixels; NDVI with the SCL mask against the pixel oracle on all three dates. e2e: false colour and contrast change, then identify returns the same values | **Pass** |
| 4 | Zonal statistics (WorldPop fractional-area rule), raster calculator, weighted overlay, reclassification | `zonal.rs`, `ops.rs` | `raster.rs`: hand sums for the three pixel rules; WorldPop box and its halves against an analytic fraction oracle; weighted sum; class bounds (min ≤ v < max) and overlap refusal | **Pass** |
| 5 | Georeferencing: GCPs, model by point count, residuals, ill-conditioned rejection, warp preview | `georef.rs`, `GeorefPanel` | `georef` unit tests (affine recovery, too few or collinear points, the minimal-set warning, LOO); `raster.rs`: a TCI scan with its georeferencing removed is warped back within a pixel, and a 64-px preview | **Pass** |
| 6 | NDVI/NDWI and other indices by sensor band mapping; Landsat surface temperature with scale/offset and QA; change detection and time series on aligned grids | `ops.rs` (`IndexKind`, `surface_temperature`, `change`), `series.rs` | `raster.rs`: NDWI pixel; Landsat ST asks for scaling when the file has none; real Landsat clip: 12 022 clear pixels and their mean against the stored-value oracle; change and gaps; series sorted, with a `masked` gap and a date filter | **Pass** |
| 7 | UTC time model, time slider and play, NOAA station import with QC and units, forecast and reanalysis labels, data gaps, offline date packaging | `time.rs`/`time.ts`, `TimeBar`, `weather.rs`, packages (records carry `time`) | `time.rs` and `time.test.ts` (same cases); `weather` unit tests; `eo.rs` (NCEI 90 rows; GHCN file; half-open week = 21 rows; forecast and reanalysis labels; a missing hour stays missing; reopen offline and filter a day = 3 rows); e2e time slider | **Pass** |

## Exit gate

The independent oracles are NumPy/OGR code in `tests/phase4/exit_gate.py`, not the Solvor
engine. The cloud-masked NDVI is computed from stored values: scale 1e-4, offset −0.1, SCL
classes 0, 1, 3, 8, 9 and 10 masked.

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Search STAC online: area, date, cloud | ✅ fixture STAC API: 3 Firenze scenes for June–September (≤ 50 %), 2 at ≤ 10 %; acquisition time, sensor, tile and asset links shown; `account needed` on the `s3://` product | — | — |
| Search a saved STAC subset offline | ✅ web: the saved records give the same 2 scenes as the online search. Desktop, networking blocked: the same 2 scenes | ⏳ | ⏳ |
| Calculate and export a cloud-masked NDVI | ✅ the exported COG of 2025-08-22 equals the oracle: NoData pattern identical, max difference 3.0e-8, geotransform identical (679850, 10, 4849950, −10), band `NDVI`, unit `NDVI`, layout COG | ⏳ | ⏳ |
| QA masks | ✅ 6 284 pixels masked by SCL 3, 8 and 9, which is the oracle and the fixture manifest count | ⏳ | ⏳ |
| Compare two dates | ✅ NDVI change June → August: 6 284 gap pixels (cloud on one date only), the oracle count; class band at ±0.1 | ⏳ | ⏳ |
| Time series with gaps | ✅ NDVI at a point clear in June and September but cloudy in August: values equal the oracle, and August is a `masked` gap drawn as a dashed line | ⏳ | ⏳ |
| Load public station observations | ✅ NOAA NCEI daily summaries for De Bilt (NLM00006260), June 2025: 90 rows; first TMAX 19.8 °C from 198 tenths; QC flags kept; UTC day intervals; labelled Observation. Forecast and ERA5 reanalysis labelled as model output | ⏳ | ⏳ |
| Compute an expected zonal result | ✅ WorldPop over the Delft municipality, fractional pixels: 83 212.44 people; the OGR oracle gives 83 212.437893 | ⏳ | ⏳ |
| Units | ✅ NDVI unit on the band; temperatures in K/°C/°F by choice; observations converted from tenths with the unit per row | ⏳ | ⏳ |
| Cache usage, raw versus preview sizes | ✅ scene COG 677 182 B; NDVI COG 218 982 B; one preview tile 52 291 B; tiles served `private, max-age=3600` | ⏳ | ⏳ |
| On-device parity | ✅ desktop (networking blocked) digests equal the web digests for all five products: NDVI June, NDVI August, change, series and zonal (`0a3dc47c…`, `c096a84c…`, `8056cc85…`, `fe4ba542…`, `d0601707…`) | ⏳ | ⏳ |

**Desktop.** Two launches of the release app:
1. **@online**, loopback only (the fixture server). STAC search: 3 scenes. The season is saved
   for offline, and the three `bands` assets are added: 288 × 231 each, 677 182 B per scene COG.
   NOAA observations are loaded (90 rows), and WorldPop is imported from disk.
2. **@offline**, networking blocked; the canary request is blocked and the fixture server is
   stopped. The saved search answers the ≤ 10 % query with the same 2 scenes as the online
   search. NDVI, change, series and zonal are computed on the device, and the NDVI is exported
   to a COG. The exported file matches the oracle exactly as on the web (max difference 3.0e-8,
   same geotransform). Results: 6 284 masked pixels, 6 284 change gaps, and 83 212.44 people over
   Delft. The time slider at 2025-06-15 filters the observations to 3 rows and lists the June
   scene as a gap.

Device storage after the run: 7 blobs, 2 734 716 B. These are the scene COGs, WorldPop and the
results; tiles are not cached on the device. The hosted tiles are cacheable
(`private, max-age=3600`). Raw versus preview: one 256 px preview tile of the NDVI is 52 291 B,
against 218 982 B for the full COG and 677 182 B for the 5-band scene.

The recorded run used the final build. In one of three full gate runs, a single attribute-table
read (`ud_table`) in the offline desktop session failed. The spec then reported the command
error only as `Object`; it now prints the error code and message. The failure did not come back
in the following run, and its cause is still open (see finding 6).

**Phase 4 is complete for Windows, and the automated gate passes.** Linux and macOS remain open,
as in earlier phases. In CI, the `phase4` job of `.github/workflows/ci.yml` runs this gate.

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| ANALYSIS-04 | Raster arithmetic with NoData and division by zero, weighted sum, class thresholds, zonal aggregates and a WorldPop fractional-boundary total against hand calculations | `raster.rs` (calculator, weighted sum, reclassify, zonal rules, WorldPop box and halves); gate: Delft total against the OGR oracle |
| EO-01 | Search by area, date and cloud; acquisition details, sensor and asset links; offline lookup | `services.rs`, `eo.rs`; e2e EO-01 (web) and @online/@offline (desktop) |
| EO-02 | Two raster layers, band select and reorder, RGB and false colour, contrast changes while analysis values stay stable | e2e EO-02: false-colour preset and stretch in the tile URL; identify before and after is identical; `bands` tool |
| EO-03 | Resample, mosaic, clip, AOI mask, cloud/NoData through outputs, geotransform at seams | `raster.rs` (mosaic halves, clip and NoData, 20 m average) |
| EO-04 | Historical scan GCP fit, residuals, accuracy, insufficient or collinear controls | `georef` unit tests and `raster.rs` georeference test; Georeference panel |
| EO-05 | NDVI/NDWI against pixel oracles, date trend charts, cloud gaps, label for imagery-based indicators | `raster.rs` NDVI on three dates and NDWI; gate NDVI oracle; series chart with a gap; result label |
| EO-06 | Landsat ST scale/offset and QA, Kelvin and converted units | `raster.rs`: synthetic C2 cases and the real Landsat 9 clip |
| EO-07 | Align two dates, numeric and visual change, multi-date filter, time-series chart with gaps | `raster.rs` change and series; gate change gaps and series |
| TIME-01 | Timestamps and intervals, scrub and play, missing frames as gaps, exact temporal filter bounds | `time.rs`, `time.test.ts`; e2e time slider (half-open filter on the source URL, gaps listed, play) |
| TIME-02 | NOAA observations with fields, units, QC and timestamp; forecast versus reanalysis; offline snapshot reopen and filter | `weather` unit tests, `eo.rs`; e2e TIME-01/02; desktop @offline day filter |

## Notes and findings

1. **A clipped import padded the raster.** Importing a remote COG for a map view larger than the
   raster gave 272 × 291 instead of 288 × 231. `-projwin` padded with NoData and could shift the
   grid. Clipped imports now use a pixel window on the source grid, cut to the raster.
2. **File time is not acquisition time.** WorldPop's `TIFFTAG_DATETIME` was taken as an imagery
   date. Only acquisition or sensing keys count now; other rasters get a date only from STAC, the
   file name or the user.
3. **Type-preserving outputs rounded floats.** A clipped Float32 NDVI came out as 0 instead of
   0.073. Rounding now applies to integer types only.
4. **The original Firenze fixtures are cloud-free in the clip** (no SCL cloud classes). The QA
   tests needed a partly cloudy date (2025-08-22) and a partly cloudy Landsat scene
   (2025-09-13), both from public sources.
5. **CDSE assets need an account.** Search works anonymously, but every asset is `s3://` or
   OData. Solvor marks such assets, refuses them with a readable message, and adds public COG
   assets directly.
6. **An intermittent desktop table read.** Once, a `ud_table` call right after the time slider
   moved failed in the offline session. It is not reproduced yet. The suspected cause is a
   GeoPackage lock while frame changes reload the layer; the spec now reports the error text.
