# Benchmarks

Speed, memory and size of Solvor GIS, measured the same way on any machine.

```powershell
pixi run benchmark                      # every suite (about 30–45 minutes)
pixi run benchmark --quick              # fewer runs, no heavy engine jobs (about 10 minutes)
pixi run benchmark --suite size,api     # chosen suites
pixi run benchmark --no-readme          # results file only; leave this README as it is
```

Each run writes `results/<os>-<cpu>-<date>.json` (every number, with its sample size) and
rewrites the [Results](#results) section below from it. Add your machine's results file in a
pull request to compare machines.

## What is measured

| Suite | Measures | Works on |
| --- | --- | --- |
| `machine` | CPU, cores, memory, GPU, OS, plus a **calibration**: a fixed single-core workload (`cpuSingleMs`), the same on every core, a 256 MiB memory copy and a 512 MiB sequential disk write and read | any |
| `size` | Installers and packages (Windows, offline Windows, `.deb` with its installed size, AppImage), the Windows installation (installed silently into a temporary folder and removed), executables, the native GIS bundle, the web app's code (all of it and the part loaded before the map, raw and gzip), data sets, region and tool packs, the website and the feature video | any (lists what is not built) |
| `engine` | Heavy engine jobs on synthetic, deterministic input: a raster calculator over 50 million cells, a spatial join of a million points, the hydrology kernels on 16 million cells; print export (A3 scene with 17,540 paths) to PDF/SVG, A3 300 dpi PNG and JPEG and a ~180-megapixel PNG, each with its peak memory | any |
| `api` | A private `solvor-web-api` (release build) with the example data set: start-up time; memory idle, after the measured runs and at peak; warm latency of the catalog, feature queries, elevation, place search, reverse lookup, directions per mode, stop optimisation, elevation profile, map tiles (PMTiles range reads), terrain tiles, styling summaries, print preview and export; imports (CSV, KML, GeoPackage, zipped Shapefile, upload to layer); analysis jobs (vector, raster, network and population tools, submit to finished); throughput of map tiles and feature queries at 1, 4 and 16 clients | any (needs PostgreSQL/PostGIS) |
| `web` | The web app in the browser (Playwright, 1440 × 900): cold first load (cache off) on three fixed network profiles: local, broadband (50 Mbps, 50 ms) and slow 4G (1.6 Mbps, 150 ms), with time to first byte, first paint, map ready, bytes, requests and JS heap; warm reload; frame times while the map pans and zooms in 2D and orbits in 3D; identify, place search and basemap switch latency; JS heap after all of it | any with Edge or Chromium |
| `desktop` | The desktop app (release build): cold start to the start screen (20 launches, fresh workspace each), memory at the start screen, with the example project in 2D and in 3D and after leaving 3D, frame times in 2D and 3D, main-thread stalls, identify and place lookup | Windows (uses WebView2 remote debugging) |

### How the numbers can be compared between machines

- **Same work everywhere.** Inputs are fixed: the signed example data set, the fixtures in
  `fixtures/`, fixed coordinates and boxes, synthetic grids from fixed formulas, a fixed seed for
  random tile reads. Network speed in the web suite comes from Chromium's network emulation, not
  from the machine's connection, and every server request stays on the machine.
- **Normalised times.** The calibration's `cpuSingleMs` is a fixed workload on one core.
  Tables show a *normalised* value, the time divided by `cpuSingleMs`. That removes most of the
  difference in CPU speed, so a normalised value that is much higher on one machine points at
  something other than CPU speed (disk, memory, GPU, drivers).
- **Statistics.** Each timing has warm-up runs that are not counted, then reports n, minimum,
  median (p50), 95th percentile (p95), maximum, mean and standard deviation (in the JSON).
  Percentiles use the nearest-rank method.
- **Sizes** are properties of the build: the same commit gives the same sizes on any machine.
- **Frame rates** are capped by the display's refresh rate (60, 120 or 144 Hz). A result at the
  cap means no frame was dropped, not the limit of what the map can draw.

### What it needs

- The release builds: `solvor-web-api` and, for the desktop suite, `solvor-desktop`
  (`pixi run python scripts/solvor.py cargo build --release -p solvor-web-api`,
  `pnpm --filter @solvor/desktop run tauri build --no-bundle`), the web app build
  (`pnpm --filter @solvor/web run build`) and the example data set (`.build/datasets/solvor-delft`).
- PostgreSQL with PostGIS for the `api` and `web` suites. On Windows the bundled server
  (`scripts/postgis_native.py`) starts by itself. Elsewhere, set `SOLVOR_BENCH_DATABASE_URL`
  (default `postgres://solvor:solvor-dev@127.0.0.1:54329/solvor`; see `docs/setup.md`, section 4).
- The routing worker (`workers/routing/dist/<target>`) for directions, stop optimisation and
  drive-time areas.
- Microsoft Edge (Windows) or Playwright's Chromium (elsewhere) for the `web` suite.
- The private server listens on port 8797 (`SOLVOR_BENCH_PORT` to change it).

### Known gaps

- Desktop timings are measured on Windows only: WebKitGTK on Linux has no remote-debugging port.
- The hydrology tools (fill sinks, flow direction, flow accumulation) fail on the example data
  set's terrain ("a conditioned cell has no downslope neighbour"), so the `api` suite does not
  time them. The `engine` suite times the same kernels on synthetic terrain.
- Throughput uses a Python client with one thread per simulated client. Above about four clients
  the client itself, not the server, limits requests per second, so treat the 16-client rows as a
  lower bound for the server.
- Results vary by a few percent between runs (other programs, power management); compare medians
  and repeat a run before reading much into a small difference.
- Build times and the size of installed updates are not measured.

## Results

<!-- results:start -->
Measured on **2026-12-05**, Solvor GIS **0.3.0** (commit `98ee0e5`), full run in 0.1 minutes. Raw numbers: [`results/windows-amd-ryzen-7-9700x-8-core-processor-2026-12-05.json`](results/windows-amd-ryzen-7-9700x-8-core-processor-2026-12-05.json). Normalised values divide a time by this machine's `cpuSingleMs` (386.7 ms), so they can be compared between machines.

### Machine

| Machine | Value |
| --- | ---: |
| CPU | AMD Ryzen 7 9700X 8-Core Processor |
| Logical cores | 16 |
| Memory | 31.1 GiB |
| GPU | AMD Radeon(TM) Graphics; NVIDIA GeForce RTX 5060 |
| OS | Windows 11 (10.0.26300) |
| Calibration, one core (`cpuSingleMs`) | 386.7 ms |
| Calibration, all cores | 1,309 ms (4.73× parallel speed-up) |
| Memory copy | 6.8 GiB/s |
| Disk write / read (512 MiB, sequential) | 1,258 / 3,506 MiB/s |

### Size

| Artifact | Size |
| --- | ---: |
| Windows installer | 61.85 MiB |
| Windows offline installer (with WebView2) | 346.57 MiB |
| Windows, installed | 220.8 MiB (195 files; app 131.3 MiB + built-in data 89.6 MiB); installs in 4.3 s |
| Desktop executable | 23.8 MiB |
| Server executable | 19.2 MiB |
| Routing worker with its libraries | 10.6 MiB |
| Native GIS bundle (GDAL, PROJ, GEOS, Cairo…) | 96.8 MiB: 55 libraries 85.4 MiB, GDAL data 2.2 MiB, proj.db 9.2 MiB |
| Web app, all files | 2.56 MiB (0.81 MiB gzip) |
| Web app, code loaded before the map | 518.9 KiB (150.3 KiB gzip, 4 files) |
| Server bundle (solvor-web-api-0.3.0-windows-x86_64.zip) | 41.86 MiB |
| Data set solvor-delft 2026.12.05-8bd00e3a | 73.1 MiB (search 25.9, features 18.5, routing 15.5, osm-delft.pmtiles 8.6 MiB) |
| Data set solvor-luxembourg-city 2026.12.05-094b9360 | 31.5 MiB (search 8.1, routing 8.0, features 7.1, osm-luxembourg-city.pmtiles 4.6 MiB) |
| Region pack: Delft, Netherlands | 119.0 MiB |
| Region pack: Luxembourg City | 45.6 MiB |
| Region pack: Delft, Netherlands | 88.7 MiB |
| Region pack: Luxembourg City | 37.0 MiB |
| Website (static build) | 7.82 MiB, 19 pages |
| Video solvor-gis-showcase.mp4 | 235.8 MiB |
| Video solvor-gis-tour-0.2.0.mp4 | 54.4 MiB |
| Release folder 0.3.0 | 577.0 MiB |

### Engine (synthetic workloads)

| Print / export | Output | Time | Peak memory |
| --- | ---: | ---: | ---: |
| vector | PDF 1.1 MiB, SVG 5.4 MiB | 0.2 s | 29.0 MiB |
| a3 | 4961 x 3508 (17.4 MP) | 0.8 s | 17.5 MiB |
| a3-jpeg | 4961 x 3508 (17.4 MP) | 0.3 s | 17.4 MiB |
| large | 15940 x 11272 (179.7 MP) | 6.0 s | 29.8 MiB |

| Heavy job (synthetic input) | Median | Max | Runs | Normalised (median / cpuSingleMs) |
| --- | ---: | ---: | ---: | ---: |
| rasterCalculator50MCells | 2.2 s | 2.2 s | 3 | 5.6 |
| pointInPolygon1MPointsBy400Zones | 3.1 s | 3.1 s | 3 | 8.0 |
| fillSinks16MCells | 1.7 s | 1.7 s | 3 | 4.3 |
| flowDirection16MCells | 1.6 s | 1.6 s | 3 | 4.1 |
| flowAccumulation16MCells | 1.8 s | 1.8 s | 3 | 4.7 |

### Server and engine through the API (example data set)

| Server | Value |
| --- | ---: |
| Start-up to first answer | 515.9 ms |
| Memory when idle | 14.1 MiB (private 4.4 MiB) |
| Memory after latency, import and job runs | 108.1 MiB (private 86.7 MiB) |
| Memory after the throughput runs | 137.0 MiB (private 113.3 MiB) |
| Peak resident memory | 171.6 MiB |

**Latency (warm)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| catalog | 0.4 ms | 0.5 ms | 25 | 0.0 |
| queryBuildingsInBox | 6.0 ms | 6.5 ms | 25 | 0.0 |
| queryPoisInBox | 1.3 ms | 1.6 ms | 25 | 0.0 |
| elevationPoints | 0.8 ms | 0.9 ms | 25 | 0.0 |
| searchPlace | 0.8 ms | 1.3 ms | 25 | 0.0 |
| searchAddress | 9.9 ms | 10.7 ms | 25 | 0.0 |
| reverse | 9.2 ms | 10.0 ms | 25 | 0.0 |
| route_car | 5.3 ms | 5.8 ms | 25 | 0.0 |
| route_bike | 3.8 ms | 4.2 ms | 25 | 0.0 |
| route_walk | 2.8 ms | 3.1 ms | 25 | 0.0 |
| optimizeSixStops | 54.1 ms | 57.2 ms | 25 | 0.1 |
| elevationProfile | 3.9 ms | 4.6 ms | 25 | 0.0 |
| mapTileRangeRead | 0.5 ms | 0.6 ms | 40 | 0.0 |
| terrainTile | 8.6 ms | 9.1 ms | 25 | 0.0 |
| styleSummary | 100.5 ms | 104.2 ms | 25 | 0.3 |
| printPreview | 596.5 ms | 618.2 ms | 5 | 1.5 |
| printExportPng150 | 1,043 ms | 1,072 ms | 5 | 2.7 |
| printExportPdf | 1,329 ms | 1,398 ms | 5 | 3.4 |

**Imports (upload to layer ready)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| csv5Rows | 15.8 ms | 17.2 ms | 5 | 0.0 |
| kmlPlaces | 18.4 ms | 20.4 ms | 5 | 0.1 |
| geopackage2MiB | 76.6 ms | 78.2 ms | 5 | 0.2 |
| shapefileZip210KiB | 87.0 ms | 91.3 ms | 5 | 0.2 |

**Analysis jobs (submit to finished)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| buffer_roads25m | 1,408 ms | 1,514 ms | 5 | 3.6 |
| centroid_buildings | 1,724 ms | 1,773 ms | 5 | 4.5 |
| clip_roadsToBoundaries | 1,405 ms | 1,415 ms | 5 | 3.6 |
| dbscan_pois | 211.7 ms | 212.1 ms | 5 | 0.6 |
| kde_pois | 159.0 ms | 159.8 ms | 5 | 0.4 |
| slope_dem | 159.3 ms | 159.7 ms | 5 | 0.4 |
| contours_dem | 315.5 ms | 315.9 ms | 5 | 0.8 |
| hillshade_dem | 159.6 ms | 159.9 ms | 5 | 0.4 |
| serviceArea_10min | 630.0 ms | 732.6 ms | 5 | 1.6 |
| isochrone_10min | 263.2 ms | 264.8 ms | 5 | 0.7 |
| population_boundaries | 783.6 ms | 788.7 ms | 5 | 2.0 |

**Throughput**

| Requests | Concurrent clients | Requests / s | p50 | p95 | Errors |
| --- | ---: | ---: | ---: | ---: | ---: |
| mapTiles | 1 | 2,076 | 0.5 ms | 0.6 ms | 0 |
| mapTiles | 4 | 2,125 | 1.8 ms | 2.7 ms | 0 |
| mapTiles | 16 | 2,055 | 7.5 ms | 12.1 ms | 0 |
| featureQuery | 1 | 747.6 | 1.3 ms | 1.6 ms | 0 |
| featureQuery | 4 | 1,407 | 2.8 ms | 3.5 ms | 0 |
| featureQuery | 16 | 1,576 | 10.0 ms | 13.8 ms | 0 |

### Web app (Microsoft Edge, 1440 × 900)

**Cold first load (cache off) to map ready**

| Network | Map ready p50 | p95 | First paint | First byte | Transferred | Requests | JS heap | Runs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| local | 657 ms | 667 ms | 52 ms | 2.6 ms | 1.3 MiB | 21 | 15.1 MiB | 5 |
| broadband (50 Mbps, 50 ms) | 1,294 ms | 1,317 ms | 212 ms | 52.1 ms | 1.3 MiB | 21 | 14 MiB | 5 |
| slow 4G (1.6 Mbps, 150 ms) | 9,431 ms | 9,456 ms | 1,196 ms | 152.1 ms | 1.3 MiB | 21 | 16.1 MiB | 3 |

| Measure | Result |
| --- | ---: |
| Warm reload (cache on) to map ready | p50 622 ms, p95 636 ms |
| Frames, 2D pan and zoom | 120 fps, frame p50 8.3 ms, p95 8.4 ms, 0 frames over 50 ms |
| Frames, 3D orbit with buildings | 120 fps, frame p50 8.3 ms, p95 8.4 ms, 0 frames over 50 ms |
| Identify (click to popup) | p50 5 ms, p95 6 ms |
| Place search (typing to results) | p50 103 ms, p95 106 ms |
| Basemap switch (click to map idle) | p50 606 ms, p95 697 ms |
| JS heap after all interactions | 34.1 MiB used of 95.5 MiB, 419 DOM nodes |
| Code loaded before the map | 150.3 KiB gzip |

### Desktop app (Windows)

| Measure | Result |
| --- | ---: |
| Cold start to the start screen | p50 320.3 ms, p95 332.4 ms, max 369.6 ms (20/20 launches) |
| Memory at the start screen | p50 149.3 MiB |
| Memory, example project in 2D | 662.9 MiB |
| Memory, example project in 3D | 1,281 MiB |
| Memory after leaving 3D | 758.1 MiB |
| Open the example project | 1,195 ms |
| Frames, 2D pan/zoom trace | frame p50 8.3 ms, p95 8.4 ms, 0 main-thread stalls over 150 ms |
| Frames, 3D trace | frame p50 8.3 ms, p95 8.4 ms, 0 main-thread stalls over 150 ms |
| Identify (click to popup) | p50 17 ms, p95 33 ms |
| Place lookup (warm) | p50 9 ms, p95 18 ms |
<!-- results:end -->
