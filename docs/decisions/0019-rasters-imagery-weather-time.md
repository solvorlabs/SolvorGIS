# 0019 — Rasters, imagery, weather and time

**Status:** Accepted (Phase 4) · 2026-11-21

## Decision

### Raster tools run in the Phase 3 job engine

Raster and Earth-observation tools are more `ToolSpec` variants of the analysis engine
(decision 0018). They use the same parts:
- typed jobs with chains, recipes and pinned inputs;
- isolated workers and the scratch budget;
- choice prompts and registration after validation.

Raster inputs are read in place from the content-addressed blob store, because a blob never
changes. Their revision is pinned like a vector input's. Each input slot declares whether it
takes a raster or a vector layer, and a dataset of the wrong kind is refused at submission.
List inputs (calculator, mosaic, weighted overlay, time series) are named `a`, `b`, `c`… in
input order.

| Tools | |
| --- | --- |
| Imagery | spectral index (NDVI, NDWI, MNDWI, NDBI, NDMI, NBR, SAVI, EVI) · cloud mask · land surface temperature · band composite · change between dates · time series |
| Raster | raster calculator · reclassify · weighted overlay · zonal statistics · clip or mask · resample · mosaic · georeference |

**One explicit target grid** (`analysis/raster/mod.rs`).
- Every tool writes to one grid: the primary input's grid, cut to `options.aoi` and snapped
  outward to whole pixels.
- An input on that grid (same CRS, same pixel size, an origin a whole number of pixels away) is
  read directly in windows.
- An input on another grid is resampled through a GDAL warped VRT. The method comes from
  `options.resampling`; when it is unset, the run stops with `choice_required` and the five
  methods to choose from.
- Quality and class bands (SCL, QA_PIXEL) are always resampled with nearest neighbour.

**Values.**
- Pixels are processed as `f64` in strips of 256 rows. Each band's scale and offset turn stored
  values into physical values, and NoData becomes NaN.
- Arithmetic NoData is never turned into a number. NoData in any operand gives NoData. So do
  division by zero, `sqrt` of a negative and `ln` of zero or less; each case is counted in the
  job statistics.
- Results are written strip by strip as tiled GeoTIFF: Float32 with NoData −9999, or the
  source's type for tools that only move or mask pixels. Registration turns the result into a
  Cloud-Optimised GeoTIFF.
- The digest covers the grid and the written pixel values, not the file bytes. Web and desktop
  results can therefore be compared exactly.

**Sensor band mapping** (`analysis/raster/sensor.rs`).
- Band roles (blue, green, red, nir, swir1, swir2, thermal, qa) are found from band
  descriptions: Sentinel-2 `B02…B12`/`SCL`, Landsat Collection 2 `SR_B2…SR_B7`/`ST_B10`/
  `QA_PIXEL`, and generic names such as `red` or `nir08`. Any role can be overridden.
- When a reflectance band has no scale or offset in the file, the run asks for
  `options.scaling`. The choices are:
  - Sentinel-2 L2A from processing baseline 04.00: ×0.0001 − 0.1;
  - Sentinel-2 L2A before 04.00: ×0.0001;
  - Landsat Collection 2: SR ×0.0000275 − 0.2, ST ×0.00341802 + 149 K;
  - the stored values as they are.

  The engine never guesses the processing baseline.

**Cloud masks.**
- Sentinel-2: SCL classes 0, 1, 3, 8, 9 and 10 are masked (no data, saturated or defective,
  cloud shadow, medium- and high-probability cloud, thin cirrus).
- Landsat: QA_PIXEL bits 0–4 are masked (fill, dilated cloud, cirrus, cloud, shadow).
- Masked pixels are counted and reported.
- Index and temperature results carry a label: an imagery-based indicator, not a ground
  measurement; surface temperature is skin temperature, not air temperature.

**Zonal statistics** always name their pixel rule:
- `centre`: a pixel counts fully when its centre is inside the zone;
- `allTouched`: every pixel the zone touches counts fully;
- `fractional`: a pixel counts with the fraction of its area inside the zone. This is the rule
  for counts such as WorldPop population, because splitting an area into zones never creates or
  loses people. Fractions are exact GEOS intersections in the raster's CRS. A prepared geometry
  skips the intersection for pixels fully inside a zone.

**Georeferencing** (`analysis/raster/georef.rs`).
- The model is a polynomial fitted by least squares on normalised pixel coordinates:
  - order 1 (affine) needs at least 3 points;
  - order 2 needs at least 6;
  - order 3 needs at least 10.
- Fits are refused when:
  - there are too few points for the order (`insufficient_controls`);
  - the design matrix has a condition number above 10⁶, for collinear or clustered points
    (`ill_conditioned`).
- A fit reports residuals, the RMSE and the leave-one-out RMSE, in metres and in source pixels.
  With no redundant point it warns that the accuracy is unknown.
- The fit runs instantly (`/georef/fit`, `georef_fit`). The warp runs as a job; a preview is
  capped at 512 pixels on its longer side.

### Imagery search, assets and offline lookup (`services/stac.rs`, `eo.rs`)

STAC search sends bounds, dates, collections and a CQL2 cloud filter
(`eo:cloud_cover <= n`). The cloud limit is also enforced on the returned items, so a server
that ignores filters cannot widen the result.

Each item becomes a footprint feature that keeps:
- the acquisition time (normalised UTC);
- platform, instruments, processing level, tile, ground sample distance;
- every asset link. Assets that cannot be read anonymously (for example CDSE `s3://` hrefs and
  the zipped product) are marked `account`.

"Save results for offline" stores the footprints as a read-only snapshot. The same bounds,
date and cloud query then runs against that snapshot without a network (`stac/offline`,
`eo_offline`).

"Add" reads an asset over HTTP with byte ranges and clips it to the map view. The window lies
on the source's own pixel grid and is cut to the raster, never padded. The asset is stored as a
COG with the item's acquisition time and provenance (item id, cloud cover, platform, URL). An
asset that needs an account is refused before any download, with a message naming its
provider.

### Display styles do not change values

A raster layer's style holds the bands (one band, or three for RGB in any order), a stretch per
band and a colour ramp for one band. Styles are tile URL parameters (`b`, `s`, `cm`), so
changing the display only fetches new tiles. The default stretch is the 2–98 % percentiles
recorded at import.

Identify reads the file at the clicked pixel (stored and physical values per band), never the
tiles. Analysis reads the files too. The gate checks that identify returns the same values
before and after a band and contrast change.

### The UTC time model (`time.rs`, `time.ts`)

- Every stored time is `YYYY-MM-DDTHH:MM:SSZ`, so times compare as text in SQLite, PostgreSQL
  and the expression language.
- A dataset carries `time`: either one instant or interval for the whole dataset (a scene, a
  forecast run), or a row field (`field`, with an optional exclusive `endField`). It also has a
  `product`: observation, forecast, reanalysis, imagery or derived. Forecasts also carry
  `issued`, and every dataset can carry a readable `label`.
- A frame is the half-open interval `[start, end)`. A row at exactly `end` belongs to the next
  frame, never to two frames. Interval rows match a frame when `field < end` and
  `endField > start`.
- Frames are aligned to UTC calendar boundaries: hour, day, week from Monday, month, year.
- Rust and TypeScript implement the same rules and are tested on the same cases.

**Time sources.**
- Rasters take their time from STAC, from file metadata, or from a date in the file name. A date
  from the file name is a one-day interval, labelled "time of day unknown".
- A date can also be set by hand.
- Results of raster tools inherit the time of their dated inputs; a change result spans both
  dates.
- A time series result has one row per date.

**The time slider** is stored in the project document (`time`: range, step, frame, enabled).
- Rows outside the frame are filtered on the server.
- Whole-dataset times outside the frame are hidden.
- Hidden layers are listed as "No data in this frame", so gaps are visible and never silent.
- Play advances one frame every 1.2 s.

### Weather and climate (`weather.rs`)

All sources share one long row format:
- `station`, `element`;
- `value` (converted) and `unit`, with `raw_value` as reported;
- `time` and `time_end`;
- the GHCN flags and `qc_ok`;
- `product`.

| Source | Product | Notes |
| --- | --- | --- |
| NOAA GHCN-Daily by-station CSV (file, optionally gzip) | observation | tenths of °C, mm and m/s divided by ten; −9999 is missing, not a value; any quality flag sets `qc_ok = false` (rows are kept and the chart excludes them by default) |
| NOAA NCEI Access Data Service `daily-summaries` | observation | values as stored, with the same conversion; station name and position from the service |
| Open-Meteo forecast API | forecast | labelled "model output retrieved <time>; not observed", with `issued` |
| Open-Meteo archive API (ERA5) | reanalysis | labelled "ERA5 reanalysis (modelled, not observed)"; a missing hour stays missing |

A GHCN day is the station's local observation day. It is stored as the UTC calendar day of the
same date, and the dataset label says so.

Weather sources are snapshots (decision 0016). They refresh with the same conditional and
rate-limited machinery, and a snapshot reopens and filters offline like any other dataset.

## Why

- The job engine already gives cancellation, isolation, budgets, chains, recipes and
  reproducible digests. Raster work needs all of them, and a second engine would double the
  failure modes.
- Grid alignment, resampling and reflectance scaling change results silently in most GIS tools.
  Making them explicit choices follows the Phase 3 rule that result-changing choices are never
  defaulted.
- Count data needs the fractional rule. Centre or touched rules make population totals depend
  on where zone edges fall.
- Half-open frames are the only way that each row lands in exactly one frame of a playback.

## Consequences

- Sentinel-2 assets from CDSE need a CDSE account (S3 keys, or OData with a token). Solvor marks
  them and refuses them with a readable message. Public COG catalogues (Earth Search, or the
  fixture server) can be added directly. Adding CDSE credentials is left for later; it needs an
  account on the user's side.
- Forecast and reanalysis use Open-Meteo by default. The endpoint is a parameter. Open-Meteo's
  free tier is for non-commercial use, so a commercial deployment must change the endpoint or
  take a licence.
- Fractional coverage in a geographic CRS is computed in degree space. This differs from the
  true area fraction by less than the change of cos(latitude) across one pixel (about 1e-5 for
  100 m pixels at 52° N).
- The test fixtures gained:
  - a partly cloudy Sentinel-2 date over Firenze (2025-08-22; SCL classes 3, 8 and 9 over 9 % of
    the clip);
  - a partly cloudy Landsat 9 Collection 2 Level-2 clip (2025-09-13; 12 022 clear thermal
    pixels).

  Cloud masks are therefore tested on real quality bands.
