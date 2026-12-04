# Tests

| Kind | Where | Run with |
| --- | --- | --- |
| Static checks, unit and contract tests (TypeScript, Rust, Python), offline fixture tests | next to the code, `rust/*/tests`, `packages/*/test`, `tests/proofs/test_toolchain.py` | `pixi run test` |
| End-to-end gates: real hosted web app and real desktop app, checked against independent oracles | `tests/gates/<area>/gate.py` and `tests/e2e/<area>-*.spec.ts` | `pixi run gate-<area>` |
| Toolchain proofs: GDAL drivers, bundle sizes, routing worker, print, shell, installer | `tests/proofs` ([README](proofs/README.md)) | `pixi run bench` |
| Cartography rendering cases | `tests/cartography/cases.json` | `cargo test -p solvor-workspace-data --test cartography` |
| Speed, memory and size benchmarks (separate from the pass/fail tests) | `benchmarks` ([README](../benchmarks/README.md)) | `pixi run benchmark` |
| Fixture server for web-service tests (WMS, WFS, OGC API, REST) | `tests/services/fixture_server.py` | started by the gates |

## End-to-end gates

Each gate builds what it needs, starts the hosted API with PostGIS, runs its Playwright suite
against the web app in Microsoft Edge, then runs the desktop app with networking blocked over
WebView2 remote debugging. It compares desktop and web results (parity) and checks them against an
oracle computed independently, usually with GDAL/OGR, GEOS or a hand-built expected answer.

| Area | Command | Covers |
| --- | --- | --- |
| core | `pixi run gate-core` | the workspace on web and offline desktop: layers, search, identify, selection, measurement; parity |
| data | `pixi run gate-data` | imports for every driver, web services and refresh, editing, offline packages with interrupted download and resume |
| analysis | `pixi run gate-analysis` | a reference analysis chain against an OGR/GEOS oracle; job cancel and retry; recovery of interrupted jobs |
| imagery | `pixi run gate-imagery` | satellite search online and offline, cloud-masked NDVI, change detection, weather stations, zonal statistics |
| terrain | `pixi run gate-terrain` | contours, profiles, hillshade and slope, drainage against analytic and GRASS oracles; 3D terrain and buildings offline |
| location | `pixi run gate-location` | place search, routing against restriction oracles, catchment population against WorldPop |
| cartography | `pixi run gate-cartography` | linked comparison, chart filter, styles, print and every export format, a clean offline install, independent PDF/SVG readers |
| release | `pixi run gate-release` | the browser matrix, production-like staging with a backup/restore drill, the offline walkthrough on the installed app, performance budgets, then every gate above |
| linux-desktop | `pixi run gate-linux-desktop` | the installed Linux `.deb` (and `--appimage <file>`): the core workflow offline in a network namespace, an online check; see below |

Common options: `--skip-build` reuses the last build; `--db native` uses the bundled PostgreSQL
instead of Docker (see [docs/setup.md](../docs/setup.md)). Results are written to
`.build/evidence/<area>/` (gitignored), and Playwright output to `tests/proof-output/`.

The gates need Windows (the desktop app runs in WebView2), Microsoft Edge and the example data set
(`pixi run dataset`). CI runs them on `windows-2025`.

## Linux desktop gate

WebKitGTK has no remote debugging port, so `tests/gates/core/linux_desktop.py` drives the
installed app through `tauri-driver` and WebKitWebDriver instead (`linux_sessions.py` is the
WebDriver client and the workflow, standard-library Python). It mirrors `desktop.spec.ts` and adds
what the Windows install test covers in other specs:

- **Offline, two sessions on a fresh workspace:** the example project and its layers; identify;
  box selection equal to the engine's exact query; place search; directions and a drive-time area
  with population (routing worker); measurement against a Vincenty geodesic; a DEM sample against
  an independent NumPy value; 3D terrain with extruded buildings; a print layout to PDF and PNG
  (read back with pypdf and GDAL); a JPEG2000 file read by the bundled GDAL plugin; edits saved;
  a request to the internet fails. Session 2 relaunches and finds the project intact, and routes
  again.
- **Isolation:** `sudo unshare --net --mount` gives the app a network namespace with only
  loopback and hides this checkout's `.pixi` under an empty tmpfs, so the app can use only what
  its package installed; the environment is minimal (`env -i`). The app and every WebKit process
  run under `strace`: no `connect()` may reach a non-loopback address or a DNS server. The app
  also gets `SOLVOR_FORCE_OFFLINE` and `SOLVOR_TEST_SESSION`, like the Windows gates. No mapped
  file may come from a pixi or build folder.
- **Online:** automated sessions never use online services (decision 0023), so the app is
  started normally and driven with `xdotool` on the gate's Xvfb display (1600 × 900): example
  project with the online basemap, a place search in Paris, and directions across Paris. The host
  names the app looked up are decoded from the DNS queries in its own `strace` log and must
  include the basemap, search and routing services. The app's `--proof` mode then renders raster
  tiles from public COGs over HTTPS through GDAL (with `.pixi` hidden, this needs the system CA
  certificates).

It needs Xvfb, xdotool, ImageMagick, strace, `webkit2gtk-driver`, `cargo install tauri-driver
--locked` and passwordless sudo. Results go to `.build/evidence/linux/` (`gate.json`,
`gate-<label>.json`, the session JSON, `connect-*.log` and `online-*.strace`, the exports and
screenshots: `<label>-offline-*.png` from WebDriver and `*-screen.png` of the whole display).
`pixi run package-desktop` on Linux runs it on the installed `.deb` and on the AppImage.
