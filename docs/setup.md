# Developer setup

This walkthrough takes a clean machine to a passing `pixi run test`. It is verified on
Windows 11 Pro x64 (build 26200) and on Ubuntu 24.04.5 LTS x64 (the test suite, the toolchain
proofs that apply, and the Linux desktop packages: section 4a). The macOS steps are written but
not yet verified. The Linux server build is covered by the self-hosting guide in
`infra/vm/README.md`.

## 1. Prerequisites

| Tool | Windows (PowerShell) | macOS / Linux (sh) | Why |
| --- | --- | --- | --- |
| Git | `winget install Git.Git` | system package manager | source control |
| C/C++ compiler | Visual Studio 2022+ Build Tools with **Desktop development with C++** and a Windows 10/11 SDK | Xcode Command Line Tools (`xcode-select --install`) / `build-essential` | Rust native crates, routing worker |
| Rust (rustup) | `winget install Rustlang.Rustup`, or run `rustup-init.exe -y` per user | `curl https://sh.rustup.rs -sSf \| sh -s -- -y` | Rust is pinned by `rust-toolchain.toml` (1.100.0) |
| pixi | `iwr -useb https://pixi.sh/install.ps1 \| iex` | `curl -fsSL https://pixi.sh/install.sh \| sh` | pins GDAL/PROJ/GEOS, Cairo, GRASS, CMake, Ninja, Node and pnpm in `pixi.lock` |
| WebView2 runtime | preinstalled on Windows 11 (check: `Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' pv`) | macOS: WKWebView (built in). Linux: WebKitGTK 4.1 and the [Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/), see the apt line below | desktop shell |
| Docker | Docker Desktop (WSL 2 backend) | Docker Engine | builds Valhalla graph tiles in the pinned Linux container. Only needed for `build_graphs.py` |

None of these need admin rights except Visual Studio Build Tools and Docker Desktop. On a
clean Windows machine, install those two first.

On Ubuntu 24.04, the system packages for building, packaging and testing the desktop app
(`x11proto-dev` is needed by the Cairo build; the last line is only for the Linux desktop gate):

```sh
sudo apt install build-essential curl wget file pkg-config x11proto-dev \
  libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev librsvg2-dev \
  libayatana-appindicator3-dev patchelf libfuse2t64 \
  xvfb xdotool imagemagick strace webkit2gtk-driver
curl -fsSL https://pixi.sh/install.sh | bash
curl https://sh.rustup.rs -sSf | sh -s -- -y --default-toolchain none   # rust-toolchain.toml pins the version
cargo install tauri-driver --locked                                       # only for the Linux desktop gate
```

> **Paths with spaces.** The checkout may live in a path with spaces (this one is
> `C:\Users\pc\Desktop\Solvor GIS`). Native builds still work: `scripts/nativeenv.py` exposes
> the pixi environment through a space-free junction (`%USERPROFILE%\.solvor-build\links`)
> and rewrites `.pc` files, because pkg-config and Rust's `pkg-config` crate split flags on
> whitespace. Build products that need short paths live in `%USERPROFILE%\.solvor-build`
> (override with `SOLVOR_BUILD_ROOT`).

## 2. Clone and bootstrap

```powershell
git clone <repo-url> solvor-gis; cd solvor-gis
pixi install                      # pinned native toolchain (about 2 GB, once)
pixi run bootstrap                # pnpm install --frozen-lockfile, cargo fetch, fixture-sync
```

```sh
git clone <repo-url> solvor-gis && cd solvor-gis
pixi install
pixi run bootstrap
```

`bootstrap` is the last step that needs the network. It fetches about 74 MB of large
fixtures listed in the signed manifest `fixtures/large/manifest.json` and verifies every
digest and the Ed25519 signature.

## 3. One-command fixture test

```powershell
pixi run test
```

This runs ESLint, the TypeScript type checks, contract tests (Ajv), `cargo fmt --check`,
`cargo clippy -D warnings`, the Rust tests (including cross-language contract decoding),
fixture digest verification, the GDAL/PROJ/GEOS toolchain self-test (16 checks) and the
Python proof tests (routing oracle, Cairo export). It sets `CARGO_NET_OFFLINE`, pnpm offline
mode, `PROJ_NETWORK=OFF` and disables GDAL curl, so it passes with networking disabled once
bootstrap has completed.

The routing oracle test needs the routing worker and graphs built once:

```powershell
pixi run -e routing python workers/routing/build.py          # Valhalla 3.9.3, about 10 min on 16 threads
pixi run python pipelines/public-data/build_graphs.py        # Linux container (Docker)
```

## 4. Data set, hosted stack and end-to-end tests

**Public data set.** The map workspace reads one signed, immutable data set
(decision [0011](decisions/0011-public-data-pipeline.md)). Build it once; this needs the
network (about 260 MB of cached downloads, mostly the OSM extract; the Sentinel-2 window
is read with HTTP range requests):

```powershell
pixi run dataset
```

The data set lands in `.build/datasets/solvor-delft/<version>/`, and `current` names the
version. Signing uses `%USERPROFILE%\.solvor-build\keys\dataset-signing.ed25519`. The
first build creates that key if it is missing; the matching public key is committed as
`pipelines/public-data/dataset-signing-key.pub`. Commit the new `.pub` if you create a key.

**Hosted stack (PostGIS + API).** Docker Desktop must be running.

```powershell
pixi run dev-api      # PostGIS 17 / PostGIS 3.5 on port 54329, API on http://127.0.0.1:8787
pixi run dev-web      # second terminal: Vite on http://localhost:5173, proxies /api and /data to 8787
```

Without Docker on Windows, `pixi run python scripts/postgis_native.py start` provides the same
database on the same port. It uses pinned EDB PostgreSQL 17 binaries and the OSGeo PostGIS bundle
(`infra/postgis-native.pin.json`), unpacked under the build root; nothing is installed
system-wide. CI uses it because Windows runners cannot run Linux containers. Run the
gates with `--db native` (or `SOLVOR_GATE_DB=native`).

The API applies its migrations at startup. Sign up in the browser; local accounts live only in
the Docker volume (`docker compose -f infra/docker-compose.dev.yml down -v` resets them).

**Desktop.** `pixi run dev-desktop` finds the data set in the repository build. An installed
app uses the copy bundled by `pixi run package-desktop`. `SOLVOR_DATASET_DIR` and
`SOLVOR_WORKSPACE_DIR` override both locations.

**Database tests.** The hosted API tests run only when a database is available, and each run
creates and drops its own database:

```powershell
$env:SOLVOR_TEST_DATABASE_URL = "postgres://solvor:solvor-dev@127.0.0.1:54329/solvor"; pixi run test
```

**End-to-end gate.** One command builds the web app, the desktop release binary and the
API. It starts PostGIS and runs the Playwright suite against the hosted app (Microsoft Edge
channel). Then it runs the desktop app twice with the network blocked, attached through
WebView2 remote debugging, and compares desktop and hosted query results:

```powershell
pixi run gate-core                        # add --skip-build to reuse the last build
```

In CI the `gate-core` job of `.github/workflows/ci.yml` runs the same gate on `windows-2025`.
The data set is cached and rebuilt only when its pin or build script changes. Add the
repository secret `DATASET_SIGNING_KEY` (the PEM content of `dataset-signing.ed25519`) so that
CI builds are signed with the release key. Without it, CI signs with a throwaway key and
verifies against that key.

Results go to `.build/evidence/core/gate.json`. Playwright reports go to
`tests/proof-output/`.

## 4a. Linux desktop packages (.deb and AppImage)

Decision [0026](decisions/0026-linux-desktop.md) explains the choices. On Ubuntu 24.04, after
`pixi run test` passes:

```sh
pixi install -e routing
pixi run -e routing python workers/routing/build.py     # the routing worker (Valhalla), once
pixi run package-desktop                                 # build, package, install, gate, remove
```

The example data set must be in `.build/datasets/solvor-delft/<version>/` with `current` naming
the version (build it with `pixi run dataset`, which needs the data set signing key, or copy a
signed build there). `package-desktop` on Linux:

1. builds the release binary (`tauri build --no-bundle`); its RUNPATH points at
   `usr/lib/Solvor GIS/native/lib`;
2. collects the native libraries (`scripts/native_bundle.py`): the pixi GDAL/PROJ/GEOS closure
   ships, and libraries the system WebKitGTK/GTK stack already loads come from the system when
   they provide every symbol needed; two newer ones are loaded first (pinned) and four are
   isolated by renaming their symbols (see 0026);
3. bundles a `.deb` and an AppImage (`tauri bundle`) with the native folder, the signed data set
   and the routing worker, in `target/release/bundle/{deb,appimage}/`. With
   `~/.solvor-build/keys/updater.key` the AppImage gets a signed update file (`.sig`);
4. checks the packages, installs the `.deb` with `sudo apt-get install`, runs the Linux desktop
   gate on the installed app and on the AppImage, then `sudo apt-get remove`s it and checks that
   no file is left and that `~/.local/share/dev.solvor.desktop` (projects) is kept.

Options: `--skip-build` reuses the last packages, `--no-install-test` only builds and checks
them, `--no-online` skips the online part of the gate, `--no-appimage-test` tests the `.deb` only.
The steps need passwordless `sudo` (apt and the gate's namespaces).

**Linux desktop gate.** `pixi run gate-linux-desktop [--app /usr/bin/solvor-desktop]
[--appimage <file>]` runs on an installed app. WebKitGTK has no remote debugging port, so the
gate drives the app through `tauri-driver` and WebKitWebDriver (`tests/gates/core/linux_sessions.py`,
standard-library Python). It starts its own Xvfb display (1600 × 900). Offline, the app runs in a
network namespace with only loopback (`sudo unshare --net --mount`), with this checkout's `.pixi`
hidden under an empty tmpfs, and under `strace`: no connect() may reach a non-loopback address or
a DNS server. Online, the app is started normally (automated sessions never use online services)
and driven with `xdotool`; the host names it looked up are decoded from its own DNS queries, and
its `--proof` mode reads public COGs over HTTPS through GDAL.
Results and screenshots go to `.build/evidence/linux/` (`gate.json`, `gate-<label>.json`,
`package.json`).

**Running the release binary directly** (`target/release/solvor-desktop`) needs the pixi
libraries: use `pixi run dev-desktop`, or set `LD_LIBRARY_PATH` to
`apps/desktop/src-tauri/native/lib` after a package build.

## 5. Own data, services, editing and offline packages

**Working data** lives in `projects/<id>/data.gpkg` on the desktop and in the `userdata` schema of
the hosted database ([0015](decisions/0015-working-data-and-ingestion.md)). Uploaded and
downloaded rasters and package files are content-addressed under `blobs/sha256/`: the workspace
folder on the desktop, and the `[storage] object_store` directory (or `SOLVOR_FILES_DIR`) on the hosted API.

**Services fixture server.** The service tests use a local server that imitates WMS, WFS (GeoJSON
and GML-only), OGC API Features, a REST feed with ETags, STAC search, XYZ tiles and ranged files.
It needs no network:

```powershell
pixi run python tests/services/fixture_server.py --port 8790
```

The hosted API refuses private and loopback service addresses, as an SSRF guard. `config/development.toml`
sets `[services] allow_private_hosts = true`, so the fixture server works in development; staging
and production leave it off.

**Tests.** `pixi run test` includes the `solvor-workspace-data` suites: ingest, editing,
packages, and services. The services suite starts the fixture server itself. It finds Python
through `SOLVOR_PYTHON` (set by `pixi run test`) and skips when Python is unavailable. The hosted
parity test (`rust/web-api/tests/userdata.rs`) needs `SOLVOR_TEST_DATABASE_URL`, like the core
API tests.

**Import samples.** `pixi run python tests/gates/data/samples.py` writes one real file per allowed
driver, plus the failure cases, to `tests/proof-output/data/samples/`. These are: GeoJSON,
GeoJSONSeq, GeoPackage, Shapefile, CSV, XLSX, KML, KMZ, GeoParquet, FlatGeobuf, GeoTIFF, COG and
JPEG2000; then a Shapefile without `.prj`, one without `.dbf`, and a non-spatial file.

**Gate.**

```powershell
pixi run gate-data --db native     # add --skip-build to reuse the last build; --web-only skips the desktop
```

The gate builds the release binaries and starts PostGIS, the fixture server (port 8791), the
hosted API (8787), and a throttling proxy (8788, 3 MiB/s) that slows package downloads enough to
interrupt them. It runs:

1. an API sweep: every sample, every service type, and the readable failures;
2. the `data-web` Playwright project;
3. four desktop launches on a fresh workspace: download a package by link, close the app
   mid-download, resume after relaunch, then edit and reload the project with networking
   blocked.

Results go to `.build/evidence/data/gate.json`.

**Desktop overrides.** `SOLVOR_EXPORT_DIR` changes where exports and package files are saved. The
default is `Downloads\Solvor GIS exports`. `SOLVOR_FORCE_OFFLINE=1` makes the app behave as if it has
no network.

**Basemaps** ([0023](decisions/0023-basemaps-online-offline-custom.md)). Street, Satellite and
Terrain load online from free providers (OpenFreeMap, VersaTiles, EOX, AWS Terrain Tiles), so
using the app needs internet access to those hosts unless the project uses only stored maps.
Automated browser sessions (`navigator.webdriver`, which includes every Playwright run) and
desktop sessions started with `SOLVOR_TEST_SESSION=1` (every gate sets it) always draw the installed data set's basemap, so the gates
never depend on the internet. Offline areas and tile files are stored per project under
`projects/<id>/basemaps/` (desktop) or `<files root>/basemaps/<user>/<project>/` (hosted). The
live download test is `cargo test -p solvor-workspace-data --lib basemaps -- --ignored`.

## 6. Analysis and jobs

**Engine and jobs** ([0018](decisions/0018-analysis-and-jobs.md)). Analysis tools run in an isolated
worker process: the app or API starts its own executable with `--analysis-worker <job dir>`.
`solvor-analysis-worker` (built with the workspace-data crate) does the same for tests and for
running a staged job by hand. Staging lives in:
- desktop: `<workspace>/scratch/jobs/<job>/<generation>/`;
- hosted: `<files root>/staging/…`.

The hosted runner is configured under `[jobs]` in `config/<env>.toml`:

```toml
[jobs]
enabled = true            # false: accept and store jobs but run none in this instance
interactive_workers = 2
slow_workers = 1
lease_secs = 30
cancel_grace_secs = 5
scratch_budget_mb = 4096
```

`SOLVOR_WORKER_EXE` points the hosted runner at another worker executable (the API tests use it).

**Public boundaries.** The data set now includes `osm.boundaries`: municipalities (admin level
8) and lower administrative areas, as complete polygons. Rebuild it once with
`pixi run dataset`.

**Tests.**
- `rust/workspace-data/tests/analysis.rs` checks the tools against hand-computed answers.
- `rust/workspace-data/tests/jobs.rs` covers the runner with real worker processes:
  cancellation, kill after the grace period, budgets and recipes.
- `rust/web-api/tests/jobs.rs` covers PostgreSQL claims, leases and the HTTP API; it needs
  `SOLVOR_TEST_DATABASE_URL`.

**Gate.**

```powershell
pixi run gate-analysis --db native     # --skip-build reuses the last build; --web-only skips the desktop
```

The gate does the following:
1. Computes the reference result with an independent OGR/GEOS script: the clipped road buffer
   and boundary join.
2. Runs the `analysis-web` Playwright project against the release API, sampling the hosted
   staging directory for peak scratch use.
3. Runs two desktop launches with networking blocked (`analysis-desktop`). The first leaves a job
   running at close; the second checks that the job is reported as interrupted and can be
   retried.
4. Compares both targets with the oracle (count exact, area within 0.1 %) and with each other
   (output digests).

Results go to `.build/evidence/analysis/gate.json`.

## 7. Rasters, imagery, weather and time

**Engine** ([0019](decisions/0019-rasters-imagery-weather-time.md)). Raster and imagery tools
(index, cloud mask, surface temperature, composites, change, time series, calculator,
reclassify, weighted overlay, zonal statistics, clip, resample, mosaic, georeference) run as
jobs in the analysis job runner. No new configuration is needed. Raster inputs are read in place from
the blob store.

**Imagery search.** The Imagery panel searches any STAC API by map view, dates and cloud cover.
- Copernicus Data Space (CDSE) search needs no account. Its asset files (`s3://`, OData) do.
  Solvor GIS marks them "account needed" and does not download them.
- Public COG catalogues such as Earth Search can be added directly.
- "Save results for offline" keeps the found records, so the same query works without a network.

**Weather.** Add Data → Weather offers three sources:
- a NOAA GHCN-Daily by-station file (`.csv`, `.csv.gz`), with the station position;
- NOAA NCEI observations by station id;
- forecasts and ERA5 reanalysis from Open-Meteo. The free tier is for non-commercial use; the
  endpoint can be changed.

**Fixtures.** `pixi run python pipelines/public-data/build_fixtures.py --only eo` rebuilds the two
Imagery scenes:
- a partly cloudy Sentinel-2 date from Earth Search;
- a Landsat 9 Collection 2 Level-2 clip from Microsoft Planetary Computer.

Both are public, and the Landsat token is anonymous. The fixture server
(`tests/services/fixture_server.py`) serves the Firenze scenes as STAC items, NCEI
daily-summaries built from the GHCN fixture, and Open-Meteo-shaped responses for tests without a
network.

**Tests.**
- `rust/workspace-data/tests/raster.rs` checks every raster tool against hand-computed or
  pixel-oracle answers.
- `tests/eo.rs` covers STAC assets, weather sources and offline time filters against the
  fixture server.
- `tests/jobs.rs` (raster chain) covers rasters as job inputs, dates filled at submission and
  result times.
- `packages/workspace-ui/test/time.test.ts` mirrors the Rust time model.

**Gate.**

```powershell
pixi run gate-imagery --db native     # --skip-build reuses the last build; --web-only skips the desktop
```

The gate does the following:
1. Computes independent NumPy/OGR oracles: the cloud-masked NDVI of the cloudy date, the change
   gaps, NDVI at a point that is cloudy on one date, the WorldPop total over Delft with
   fractional pixels, and the first station value in °C.
2. Runs `imagery-web` against the release API and the fixture server.
3. Runs two desktop launches. The first reaches loopback only: it searches, saves the search
   and adds data. The second has networking blocked: it looks the search up offline, computes
   the products and exports the NDVI.
4. Compares the exported COGs with the oracle (values, NoData pattern, geotransform), checks the
   QA mask counts, units and tile cache headers, records raw versus preview sizes, and checks
   that desktop digests equal the web digests.

Results go to `.build/evidence/imagery/gate.json`.

## 8. Terrain, water and 3D

**Engine** ([0020](decisions/0020-terrain-water-3d.md)). These tools run as jobs, like the
analysis and imagery tools:
- contours;
- slope, aspect and hillshade;
- fill depressions, flow direction, flow accumulation, watershed and streams.

Hydrology is native Rust; GRASS is not needed.

Grids larger than `memoryMb` (512 MB by default) switch to memory-mapped files under the job's
scratch directory. These files count toward the job's scratch budget (`scratch_budget_mb` in
`[jobs]`).

**Elevation sources.** The Terrain panel lists the data set's DEM and every single-band raster in
the project. For each it shows the spacing, the vertical units and the datum. A DEM without
recorded vertical units asks for them when analysed.

3D terrain tiles are rendered from the same file:
- hosted: `/api/v1/projects/<id>/elevation/terrain/<source>/{z}/{x}/{y}.png`;
- desktop: `terrain/<project>/<source>/…`.

**Tests.**
- `rust/workspace-data/tests/terrain.rs` checks:
  - an analytic plane across strip boundaries;
  - flats, NoData and vertical units;
  - GDAL `gdaldem` on the Fiesole DEM;
  - contours, profiles and terrain tiles;
  - GRASS r.watershed results on the synthetic valley (`tests/gates/terrain/grass-oracle.json`), including disk-backed mode;
  - depression filling.

**Gate.**

```powershell
pixi run gate-terrain --db native     # --skip-build reuses the last build; --web-only skips the desktop
```

The gate computes the oracles with GDAL, NumPy and OGR:
- contour lengths per level in UTM 32N;
- bilinear profile values;
- gdaldem on Solvor GIS's resampled grid;
- an analytic plane;
- the GRASS valley numbers;
- building heights from the data set.

It then runs `terrain-web` and one desktop session with networking blocked (`terrain-desktop`).
Both cover the 3D scene: local terrain tiles, extrusions, mapped and estimated heights, orbit
frame times, memory before, during and after 3D, and the resources dropped on leaving. Results go
to `.build/evidence/terrain/gate.json`.

## 9. Search, routing and demographics

**Data set products** ([0021](decisions/0021-search-routing-demographics.md)). The data set
build now also writes:
- the place-search index (`search/search-delft.sqlite`, built by the Rust binary
  `solvor-location-index`);
- the routing graph (`routing/graph-delft.tar` and `routing/valhalla.json`);
- WorldPop population rasters (`population/worldpop_<year>_<field>.tif`).

The routing graph needs the pinned Valhalla Linux container, so **Docker Desktop must be running**
for a data set build on Windows. As an alternative, build the graph on Linux first and let the
data set build reuse it:

```powershell
pixi run python pipelines/public-data/build_graphs.py --region
```

```powershell
pixi run dataset
```

The first build downloads 14 WorldPop files of about 18.5 MB each (the server has no range
reads). Their digests are then pinned in `dataset.pin.json`.

**Routing worker.** Desktop and hosted routing need the worker built once (section 3):

```powershell
pixi run -e routing python workers/routing/build.py
```

The hosts look for the worker in this order:
1. `SOLVOR_ROUTING_WORKER`;
2. a routing tool pack installed in the app (Offline → Tools);
3. next to the executable, or in its `routing/` folder (installed Windows desktop);
4. `../lib/Solvor GIS/routing/bin` from the executable (Linux `.deb` and AppImage);
5. `workers/routing/dist/<target>/bin` (development).

**Using it.**
- The top search box finds places, addresses, streets, categories and coordinates.
- **Directions** (Alt+0) holds the stops (search, coordinates or a map click), the mode, the
  fastest or shortest objective and the stop-order optimizer. The same panel shows unreachable
  legs, the data age, the route's elevation profile and reachable areas with a WorldPop estimate.
- **Population** (command search, or *Map population…* in Browse Data) chooses a year, a field
  and count or density.
- The Analyze panel lists *Origin–destination matrix*, *Drive-time areas*, *Service area*,
  *Population in areas* and *Population map*.

**Tests.**
- `rust/workspace-data/tests/location.rs`:
  - search, reverse lookup and coverage messages on an index built from the OSM fixture;
  - the restriction oracle from the routing proof through the routing client: fastest vs shortest, one-way,
    turn restriction, walk vs bike, unreachable leg, coverage error, matrix, optimizer and
    service area. These cases are skipped when the worker or graph is missing.
  - WorldPop count preservation, fields and maps.
- Unit tests cover normalization, coordinate parsing (including datums and ambiguity) and the
  optimizer (against brute force).

**Gate.**

```powershell
pixi run gate-location --db native     # --skip-build reuses the last build; --web-only skips the desktop
```

The gate first checks the product manifests against the files: snapshot time, digests, Valhalla
pin, coverage and licences. It then runs the restrictive-route fixtures through the routing
client.

It builds its oracles from the data set with OGR, GDAL, PROJ and NumPy:
- the building that carries an address;
- the administrative areas containing a point;
- coordinate formats and the ED50 shift;
- one-way street segments;
- the DEM along the route;
- WorldPop totals inside the exported catchment.

Finally it runs `location-web` and one desktop session with networking blocked
(`location-desktop`). Results go to `.build/evidence/location/gate.json`.

## 10. Comparison, cartography, charts and print

**What it adds.**
- **Project schema v4.** Typed layer styles (`renderer`, `label`), plus `comparison`,
  `layouts`, `charts` and `dashboards`. v3 projects roll forward unchanged. See
  [0022](decisions/0022-comparison-cartography-charts-print.md).
- **Style editor.** Layers → click a vector layer:
  - single symbol, categorized, graduated, choropleth (optionally divided by a field), heatmap
    and typed rules;
  - labels with a template (`{name} ({height} m)`), a zoom range and placement;
  - the legend these classes produce.

  Classes come from a host summary of all values, or of a disclosed sample of 5,000.
- **Compare.** The ◫ map tool:
  - a right pane with its own basemap and layers;
  - *Link panes* shares centre, scale and bearing;
  - the active pane has an outline;
  - the panes stack on narrow screens.
- **Dashboard.** The ▥ map tool shows bar, line and histogram charts of a layer.
  - Clicking a bar filters the map; the chip on the map resets it.
  - Every chart has a data table.
  - Order is saved, with a separate order for narrow screens.
- **Print layout.** The ⎙ map tool, or *Share → Open print layout*:
  - A4, A3 or a custom page, scale, centre, bearing and margins;
  - title, text, legend, north arrow, scale bar, attribution and annotation, each anchored to
    a page corner;
  - a preview rendered from the same scene as the exports;
  - export to PDF and SVG (vector), PNG and JPEG at a DPI (72–600 in the editor, at most
    20,000 px per side and 250 megapixels), or a georeferenced GeoTIFF of the map frame
    (EPSG:3857).
- **Share.** The legend and attribution of the visible layers, *Download style (JSON)* and
  *Download legend (SVG)*. Published maps show the same legend.
- **Help.** The ? map tool or *Open Help* in the command search.

**Where exports go.**
- Hosted: the browser downloads the file.
- Desktop: the export folder, which is `SOLVOR_EXPORT_DIR` if set, otherwise
  `Downloads\Solvor GIS exports`.

**APIs.**
- `POST /projects/{id}/cartography/summary`
- `POST /projects/{id}/cartography/aggregate`
- `POST /projects/{id}/layouts/{layout}/preview`
- `POST /projects/{id}/layouts/{layout}/export`

The desktop commands are `carto_summary`, `carto_aggregate`, `layout_preview`,
`layout_export` and `save_export_file`.

**Tests.**
- `rust/workspace-data/tests/cartography.rs`:
  - shared styling cases (`tests/cartography/cases.json`);
  - summaries and aggregates, including the choropleth ratio;
  - labels never overlap and stay in the frame;
  - every export format, read back;
  - preview labels equal export labels;
  - opaque and transparent alpha;
  - a rotated GeoTIFF is refused.
- `packages/workspace-ui/test/cartography.test.ts` evaluates the compiled MapLibre expressions
  against the same cases. `handoff.test.ts` covers the legend, attribution, style document and
  example project.

**Gate.**

```powershell
pixi run gate-cartography    # --skip-build reuses the last build; --web-only; --no-installer uses the release binary
```

1. The gate builds the web app, the API and the signed installer.
2. It runs `cartography-web` against the hosted API.
3. It installs the desktop per user into an empty folder. It starts the app with PATH limited
   to the Windows system folders and networking blocked, and runs `cartography-desktop`.
4. `cartography-readers` opens every PDF in PDF.js and every SVG in the browser's SVG engine.
5. In Python:
   - pypdf and ElementTree read the page size and content;
   - GDAL reads raster size, DPI, bands and alpha;
   - the gate computes the GeoTIFF extent from the layout's centre and scale and compares it.
6. The hosted and desktop scene digests and PNG pixels must be equal.

Results go to `.build/evidence/cartography/gate.json`. The final navigation test needs human
participants; its protocol is in `docs/release/navigation-test.md`.

## 10a. Release hardening

The release gate and the release folder. Commands run from the repository root.

```powershell
pixi run gate-release              # everything below, then every other gate again
pixi run release                       # dist/release/<version>/ with checksums and an SBOM
```

**One release, two platforms.** Each platform's desktop packages are built and assembled on that
platform. Copy the other platform's release folder to this machine (for example the Linux
`dist/release/0.2.0/` to `dist/release-linux/0.2.0/`), then merge it while assembling:

```powershell
pixi run python scripts/release.py --merge dist/release-linux/0.2.0
pixi run python scripts/site_data.py   # the website's download list, from the merged folder
```

The merge checks the other folder against its `SHA256SUMS.txt`, adds its desktop packages and
platform tool packs, and writes one `desktop/latest.json` that lists both platforms. Publish only
the merged folder: installed apps on every platform read the same update manifest. Region and
tool packs already published in an earlier release are not copied again.

**Region packs for any area.** These need Docker Desktop for the routing graph, and download the
OpenStreetMap extract, one Sentinel-2 scene, the DEM tiles and WorldPop:

```powershell
pixi run python pipelines/public-data/make_region.py --name "Luxembourg City" --bbox 6.08,49.57,6.19,49.65
pixi run python pipelines/public-data/build_dataset.py --pin pipelines/public-data/regions/solvor-luxembourg-city.pin.json
pixi run python pipelines/public-data/pack_region.py --id solvor-luxembourg-city   # .build/packs/*.sgispack
```

For a country, name the extract and the countries, and limit imagery and elevation to an area:
`--extract netherlands --countries NLD --aoi 4.95,51.98,5.25,52.15`.

**Signed tool pack** (routing worker): `pixi run python scripts/tool_pack.py routing-worker`. The
signing key is `~/.solvor-build/keys/toolpack-signing.ed25519`; the public key is built into the app.

**App updates.** The installer build signs update artifacts when
`~/.solvor-build/keys/updater.key` exists. The public key is in `tauri.conf.json`.
`pixi run package-desktop --offline-installer` builds the installer that carries WebView2.

**Production-like staging** (`infra/staging/README.md`):
`pixi run python scripts/staging.py all` brings up a separate database, the API with a
least-privilege account, versioned web builds and the TLS edge. It then runs the checks and the
backup/restore drill.

**Separate steps**

| Command | Writes |
| --- | --- |
| `pnpm exec playwright test -c tests/e2e/playwright.config.ts --project matrix-edge` (and `matrix-chrome`, `-firefox`, `-webkit`, `-android`, `-ios`, `-hidpi`) | browser matrix (needs the hosted API on 8787) |
| `pixi run python tests/gates/release/walkthrough.py [--os-block]` | `.build/evidence/release/walkthrough.json` (`--os-block` needs an administrator prompt) |
| `pixi run python tests/gates/release/budgets.py` | `.build/evidence/release/budgets.json` |
| `cargo test -p solvor-workspace-data --test outages` | outage simulations |

## 11. Root targets

`pixi task list` prints them. `pixi run python scripts/solvor.py help` gives the same list
with details.

| Target | What it does |
| --- | --- |
| `pixi run bootstrap` | Install JS deps from the lockfile, fetch Rust crates, verify and fetch fixtures |
| `pixi run dev-web` | Hosted web app dev server (Vite, `development` config) |
| `pixi run dev-desktop` | Tauri shell in dev mode with the native GDAL environment |
| `pixi run test` | All static checks and offline tests (see above) |
| `pixi run fixture-sync` | Verify small fixtures; download and verify large ones from the signed manifest |
| `pixi run bench` | All toolchain proofs; writes `.build/evidence/proofs/*.json` |
| `pixi run package-desktop` | Windows: build, test-sign, install, smoke-test and uninstall the desktop installer, including the bundled data set and the core offline workflow from the installed app. Linux: build the `.deb` and the AppImage, install, run the Linux desktop gate, remove (section 4a) |
| `pixi run dataset` | Build the signed public example data set |
| `pixi run dev-api` | PostGIS (Docker) plus the hosted API on port 8787 |
| `pixi run gate-core` | Core gate (hosted web, offline desktop, parity) |
| `pixi run gate-linux-desktop` | Linux desktop gate (installed `.deb` and AppImage: core workflow offline in a network namespace, online check) |
| `pixi run gate-data` | Data gate (imports per driver, services, editing, package download/resume/offline edit) |
| `pixi run gate-analysis` | Analysis gate (reference analysis chain vs an independent oracle on web and desktop, cancel/retry trial, interrupted-job recovery) |
| `pixi run gate-terrain` | Terrain gate (contours, profile, hillshade/slope and drainage vs oracles; 3D terrain and buildings offline; parity) |
| `pixi run gate-imagery` | Imagery gate (STAC online/offline, cloud-masked NDVI, change, stations and zonal vs oracles; web/desktop parity) |
| `pixi run gate-location` | Location gate (search, routing and catchment population vs oracles; offline desktop; parity) |
| `pixi run gate-cartography` | Cartography gate (linked comparison, chart filter, styles, print and every export format; clean offline install; independent readers; parity) |
| `pixi run gate-release` | Release gate (browser matrix, staging and restore drill, offline walkthrough, budgets, then every other gate) |
| `pixi run release` | Assemble `dist/release/<version>/` |
| `pixi run python scripts/solvor.py cargo …` | cargo with the native GDAL/Cairo environment |

## 12. Environments and configuration

- `config/{development,staging,production}.toml` hold hosted API settings. `SOLVOR_ENV`
  selects one. Secrets are never committed; each file names the variable that supplies them.
- `apps/web/.env.{development,staging,production}` set the Vite build modes
  (`pnpm --filter @solvor/web build:staging`).
- pixi environments: `default` (GIS toolchain, Node, pnpm, CMake), `routing` (adds the
  Boost/Protobuf build dependencies for Valhalla), `hydrology` (GRASS 8.5 tool pack), `pack`
  (pixi-pack), and the `size-*` environments used for dependency-size measurements.

## 13. Troubleshooting

| Symptom | Fix |
| --- | --- |
| `windows-msvc requires gdal_i.lib` or bindgen enum `u32`/`i32` errors | Build through `scripts/solvor.py cargo …`, which sets `GDAL_LIB_DIR`/`GDAL_VERSION` and uses the prebuilt bindings (decision 0002) |
| `LNK1181: cannot open input file 'intl.lib'` | Stale build-script cache: `pixi run python scripts/solvor.py cargo clean -p cairo-sys-rs -p freetype-sys` |
| Valhalla logs break the routing protocol | The worker sends all logs to stderr. Rebuild with `workers/routing/build.py` |
| Map stays blank in the shell | MapLibre 6 needs `setWorkerUrl()`. `ensureMapLibre()` in `packages/workspace-ui/src/maplibre.ts` sets it |
| Desktop window is blank (CSP `unsafe-eval` error) | The desktop CSP forbids `eval`. UI code must import `@solvor/contracts/constants`, not `@solvor/contracts` (Ajv compiles validators with `new Function`) |
| `LNK2019` unresolved GDAL symbols in `tauri build` | Run it with the native environment (`pixi run dev-desktop` / `package-desktop` / `gate-core` do this) |
| Running an installer from Git Bash opens the GUI | MSYS rewrites `/S` into a path. Run installers from PowerShell or Python |
| Linux: a test crashes in `findElementWithHash` (libsqlite3) when GDAL creates a GeoPackage | Build through `scripts/solvor.py cargo …`. On Linux it sets `LIBSQLITE3_SYS_USE_PKG_CONFIG=1`, so rusqlite uses the same SQLite as GDAL instead of a second, statically linked copy |
| Linux: `libgdal.so.38: cannot open shared object file` when starting `target/release/solvor-desktop` | Use `pixi run dev-desktop`, or `LD_LIBRARY_PATH=apps/desktop/src-tauri/native/lib` after a package build (section 4a) |
| Linux: the AppImage step fails in linuxdeploy's GTK plugin (`realpath: …/.pixi/…/gio/modules`) | Bundle outside the pixi environment; `package-desktop` does this (system pkg-config first on PATH) |
| Linux: `fusermount: mount failed` when an AppImage starts | FUSE 2 is missing (`sudo apt install libfuse2t64`) or not allowed (a container or namespace): set `APPIMAGE_EXTRACT_AND_RUN=1` |
| Linux: `pnpm` refuses to run (`Expected version: >=24.11`) | A system Node.js comes before pixi's on PATH; run through `pixi run` |
