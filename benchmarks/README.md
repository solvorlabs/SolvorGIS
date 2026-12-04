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
Measured on **2026-12-04**, Solvor GIS **0.2.0** (commit `6db0b9b`), full run in 3.7 minutes. Raw numbers: [`results/windows-amd-ryzen-7-9700x-8-core-processor-2026-12-04.json`](results/windows-amd-ryzen-7-9700x-8-core-processor-2026-12-04.json). Normalised values divide a time by this machine's `cpuSingleMs` (379.7 ms), so they can be compared between machines.

### Machine

| Machine | Value |
| --- | ---: |
| CPU | AMD Ryzen 7 9700X 8-Core Processor |
| Logical cores | 16 |
| Memory | 31.1 GiB |
| GPU | AMD Radeon(TM) Graphics; NVIDIA GeForce RTX 5060 |
| OS | Windows 11 (10.0.26300) |
| Calibration, one core (`cpuSingleMs`) | 379.7 ms |
| Calibration, all cores | 1,631 ms (3.72× parallel speed-up) |
| Memory copy | 5.9 GiB/s |
| Disk write / read (512 MiB, sequential) | 1,575 / 2,949 MiB/s |

### Size

| Artifact | Size |
| --- | ---: |
| Windows installer | 72.78 MiB |
| Windows offline installer (with WebView2) | 357.13 MiB |
| Linux .deb | 122.3 MiB (installed 319.8 MiB) |
| Linux AppImage | 183.21 MiB |
| Windows, installed | 282.7 MiB (195 files; app 167.3 MiB + built-in data 115.4 MiB); installs in 6.0 s |
| Desktop executable | 37.7 MiB |
| Server executable | 30.0 MiB |
| Routing worker with its libraries | 10.6 MiB |
| Native GIS bundle (GDAL, PROJ, GEOS, Cairo…) | 118.9 MiB: 55 libraries 107.4 MiB, GDAL data 2.2 MiB, proj.db 9.2 MiB |
| Web app, all files | 2.55 MiB (0.8 MiB gzip) |
| Web app, code loaded before the map | 1938.8 KiB (532.5 KiB gzip, 2 files) |
| Server bundle (solvor-web-api-0.2.0-windows-x86_64.zip) | 53.41 MiB |
| Tool pack (routing-worker-3.9.3-8b02329a-linux-x86_64.sgistool) | 12.69 MiB |
| Data set solvor-delft 2026.11.22-6680e4c4 | 115.4 MiB (search 46.6, features 40.1, routing 15.5, osm-delft.pmtiles 8.6 MiB) |
| Data set solvor-luxembourg-city 2026.11.27-f6a5fc5b | 44.4 MiB (features 15.2, search 13.0, routing 8.0, osm-luxembourg-city.pmtiles 4.6 MiB) |
| Region pack: Delft, Netherlands | 119.0 MiB |
| Region pack: Luxembourg City | 45.6 MiB |
| Website (static build) | 9.18 MiB, 15 pages |
| Video solvor-gis-showcase.mp4 | 235.8 MiB |
| Video solvor-gis-tour-0.2.0.mp4 | 54.4 MiB |
| Release folder 0.2.0 | 802.6 MiB |

### Engine (synthetic workloads)

| Print / export | Output | Time | Peak memory |
| --- | ---: | ---: | ---: |
| vector | PDF 1.1 MiB, SVG 5.4 MiB | 0.6 s | 40.5 MiB |
| a3 | 4961 x 3508 (17.4 MP) | 4.5 s | 24.1 MiB |
| a3-jpeg | 4961 x 3508 (17.4 MP) | 0.9 s | 23.9 MiB |
| large | 15940 x 11272 (179.7 MP) | 36.7 s | 44.4 MiB |

| Heavy job (synthetic input) | Median | Max | Runs | Normalised (median / cpuSingleMs) |
| --- | ---: | ---: | ---: | ---: |
| rasterCalculator50MCells | 9.4 s | 10.8 s | 3 | 24.7 |
| pointInPolygon1MPointsBy400Zones | 14.4 s | 14.6 s | 3 | 37.8 |
| fillSinks16MCells | 7.5 s | 9.6 s | 3 | 19.8 |
| flowDirection16MCells | 5.2 s | 5.4 s | 3 | 13.8 |
| flowAccumulation16MCells | 6.0 s | 6.0 s | 3 | 15.7 |

### Server and engine through the API (example data set)

| Server | Value |
| --- | ---: |
| Start-up to first answer | 531.0 ms |
| Memory when idle | 22.1 MiB (private 13.7 MiB) |
| Memory after latency, import and job runs | 47.1 MiB (private 104.2 MiB) |
| Memory after the throughput runs | 83.9 MiB (private 130.7 MiB) |
| Peak resident memory | 204.7 MiB |

**Latency (warm)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| catalog | 1.1 ms | 1.5 ms | 25 | 0.0 |
| queryBuildingsInBox | 20.9 ms | 29.0 ms | 25 | 0.1 |
| queryPoisInBox | 5.2 ms | 9.1 ms | 25 | 0.0 |
| elevationPoints | 1.6 ms | 2.9 ms | 25 | 0.0 |
| searchPlace | 3.4 ms | 5.2 ms | 25 | 0.0 |
| searchAddress | 17.1 ms | 20.2 ms | 25 | 0.1 |
| reverse | 18.1 ms | 21.9 ms | 25 | 0.1 |
| route_car | 13.2 ms | 19.2 ms | 25 | 0.0 |
| route_bike | 9.0 ms | 12.8 ms | 25 | 0.0 |
| route_walk | 9.3 ms | 23.3 ms | 25 | 0.0 |
| optimizeSixStops | 169.4 ms | 190.6 ms | 25 | 0.5 |
| elevationProfile | 19.1 ms | 27.4 ms | 25 | 0.1 |
| mapTileRangeRead | 0.9 ms | 1.2 ms | 40 | 0.0 |
| terrainTile | 21.8 ms | 24.5 ms | 25 | 0.1 |
| styleSummary | 329.1 ms | 366.2 ms | 25 | 0.9 |
| printPreview | 1,736 ms | 1,903 ms | 5 | 4.6 |
| printExportPng150 | 2,128 ms | 2,226 ms | 5 | 5.6 |
| printExportPdf | 2,207 ms | 2,490 ms | 5 | 5.8 |

**Imports (upload to layer ready)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| csv5Rows | 27.6 ms | 55.5 ms | 5 | 0.1 |
| kmlPlaces | 33.0 ms | 46.2 ms | 5 | 0.1 |
| geopackage2MiB | 204.4 ms | 219.6 ms | 5 | 0.5 |
| shapefileZip210KiB | 148.9 ms | 159.6 ms | 5 | 0.4 |

**Analysis jobs (submit to finished)**

| Operation | p50 | p95 | Runs | Normalised p50 |
| --- | ---: | ---: | ---: | ---: |
| buffer_roads25m | 3,631 ms | 3,730 ms | 5 | 9.6 |
| centroid_buildings | 14,101 ms | 24,320 ms | 5 | 37.1 |
| clip_roadsToBoundaries | 12,981 ms | 13,083 ms | 5 | 34.2 |
| dbscan_pois | 1,432 ms | 2,040 ms | 5 | 3.8 |
| kde_pois | 779.4 ms | 1,424 ms | 5 | 2.0 |
| slope_dem | 950.0 ms | 1,437 ms | 5 | 2.5 |
| contours_dem | 3,043 ms | 3,614 ms | 5 | 8.0 |
| hillshade_dem | 665.4 ms | 1,052 ms | 5 | 1.8 |
| serviceArea_10min | 7,749 ms | 8,612 ms | 5 | 20.4 |
| isochrone_10min | 1,270 ms | 2,003 ms | 5 | 3.3 |
| population_boundaries | 2,469 ms | 3,053 ms | 5 | 6.5 |

**Throughput**

| Requests | Concurrent clients | Requests / s | p50 | p95 | Errors |
| --- | ---: | ---: | ---: | ---: | ---: |
| mapTiles | 1 | 637.5 | 1.3 ms | 3.1 ms | 0 |
| mapTiles | 4 | 892.4 | 4.3 ms | 6.8 ms | 0 |
| mapTiles | 16 | 721.1 | 20.4 ms | 38.1 ms | 0 |
| featureQuery | 1 | 142.6 | 6.8 ms | 9.6 ms | 0 |
| featureQuery | 4 | 396.7 | 9.4 ms | 13.8 ms | 0 |
| featureQuery | 16 | 777.7 | 19.6 ms | 29.4 ms | 0 |

### Web app (Microsoft Edge, 1440 × 900)

**Cold first load (cache off) to map ready**

| Network | Map ready p50 | p95 | First paint | First byte | Transferred | Requests | JS heap | Runs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| local | 1,591 ms | 1,667 ms | 212 ms | 6.5 ms | 3.5 MiB | 29 | 13.3 MiB | 5 |
| broadband (50 Mbps, 50 ms) | 2,533 ms | 2,577 ms | 704 ms | 57.6 ms | 3.5 MiB | 29 | 15.6 MiB | 5 |
| slow 4G (1.6 Mbps, 150 ms) | 23,624 ms | 23,688 ms | 10,656 ms | 156.8 ms | 3.5 MiB | 29 | 15.8 MiB | 3 |

| Measure | Result |
| --- | ---: |
| Warm reload (cache on) to map ready | p50 1,390 ms, p95 1,936 ms |
| Frames, 2D pan and zoom | 115.5 fps, frame p50 8.3 ms, p95 8.6 ms, 0 frames over 50 ms |
| Frames, 3D orbit with buildings | 98.3 fps, frame p50 8.4 ms, p95 16.8 ms, 0 frames over 50 ms |
| Identify (click to popup) | p50 17 ms, p95 21 ms |
| Place search (typing to results) | p50 219 ms, p95 326 ms |
| Basemap switch (click to map idle) | p50 618 ms, p95 633 ms |
| JS heap after all interactions | 55.3 MiB used of 101.2 MiB, 1,924 DOM nodes |
| Code loaded before the map | 532.5 KiB gzip |

### Desktop app (Windows)

| Measure | Result |
| --- | ---: |
| Cold start to the start screen | p50 1,215 ms, p95 1,454 ms, max 1,846 ms (20/20 launches) |
| Memory at the start screen | p50 319.4 MiB |
| Memory, example project in 2D | 683.2 MiB |
| Memory, example project in 3D | 1,696 MiB |
| Memory after leaving 3D | 777.4 MiB |
| Open the example project | 3,019 ms |
| Frames, 2D pan/zoom trace | frame p50 8.3 ms, p95 8.6 ms, 0 main-thread stalls over 150 ms |
| Frames, 3D trace | frame p50 8.4 ms, p95 16.8 ms, 0 main-thread stalls over 150 ms |
| Identify (click to popup) | p50 93 ms, p95 320 ms |
| Place lookup (warm) | p50 133 ms, p95 241 ms |
<!-- results:end -->
