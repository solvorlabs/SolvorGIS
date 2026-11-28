# Tests

| Kind | Where | Run with |
| --- | --- | --- |
| Static checks, unit and contract tests (TypeScript, Rust, Python), offline fixture tests | next to the code, `rust/*/tests`, `packages/*/test`, `tests/proofs/test_toolchain.py` | `pixi run test` |
| End-to-end gates: real hosted web app and real desktop app, checked against independent oracles | `tests/gates/<area>/gate.py` and `tests/e2e/<area>-*.spec.ts` | `pixi run gate-<area>` |
| Toolchain proofs: GDAL drivers, bundle sizes, routing worker, print, shell, installer | `tests/proofs` ([README](proofs/README.md)) | `pixi run bench` |
| Cartography rendering cases | `tests/cartography/cases.json` | `cargo test -p solvor-workspace-data --test cartography` |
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

Common options: `--skip-build` reuses the last build; `--db native` uses the bundled PostgreSQL
instead of Docker (see [docs/setup.md](../docs/setup.md)). Results are written to
`.build/evidence/<area>/` (gitignored), and Playwright output to `tests/proof-output/`.

The gates need Windows (the desktop app runs in WebView2), Microsoft Edge and the example data set
(`pixi run dataset`). CI runs them on `windows-2025`.
