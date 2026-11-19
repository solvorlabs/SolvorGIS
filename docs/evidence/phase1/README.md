# Phase 1 evidence — one complete map workspace (Windows 11 x64)

Phase 1 covers **MAP-01–03** and **OUT-04**. Every result below comes from a repeatable
command, and its output is recorded next to this file. Run date: 2026-11-19, on the reference machine
from [0009](../../decisions/0009-platform-matrix-and-budgets.md).

| Command | Writes |
| --- | --- |
| `pixi run dataset` | [dataset-build.json](dataset-build.json) and the signed data set under `.build/datasets/` |
| `pixi run test` (with `SOLVOR_TEST_DATABASE_URL` for the hosted API tests) | console |
| `pixi run exit-gate` | [exit-gate.json](exit-gate.json), Playwright reports in `tests/proof-output/phase1/` |
| `pixi run package-desktop` | [installed-desktop.json](installed-desktop.json), [../phase0/installer.json](../phase0/installer.json) |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Shared workspace route and state; local and hosted transports; project creation, autosave, reopen | `packages/workspace-ui`, `apps/desktop`, `apps/web`, `rust/web-api` | e2e *save and reopen* (web) and desktop sessions 1→2 (relaunch) | **Pass** |
| 1 | Persistent folders and schema migrations (project file v1 → v2, hosted SQL migrations) | `rust/project-store` (`migrate.rs`, `local.rs`), `rust/web-api/migrations` | unit tests; v1 example opens as v2; backup `project.sqlite.bak-v<N>` | **Pass** |
| 1 | App closed mid-save recovers without a corrupt project | `rust/project-store/tests/crash_recovery.rs` | 25 hard kills during saves; every reopen is valid and hash-correct | **Pass** |
| 1 | Local first launch without an account; hosted account isolation | desktop session 1; e2e *hosted account isolation*; `rust/web-api/tests/api.rs` | the picker opens offline with no sign-in; another account gets 404 | **Pass** |
| 2 | OSM → MVT/PMTiles, optical raster, terrain background, glyphs/sprites, one immutable signed set, Natural Earth overview, attribution per source | `pipelines/public-data/build_dataset.py` ([0011](../../decisions/0011-public-data-pipeline.md)) | [dataset-build.json](dataset-build.json); `gis-engine` tests verify the signature and reject a tampered catalogue | **Pass** — `solvor-delft 2026.11.19-5c051529`, 23 files, 51.8 MiB |
| 3 | 2D canvas, basemap switch, ordering, nested groups, per-layer display separate from source metadata | `MapView`, `LayersPanel`, `style.ts` | e2e MAP-01 (web) and desktop session 1 | **Pass** |
| 3 | Bookmarks, fit to extent, coordinates, scale, north, distance/area/bearing, DEM elevation | `Chrome`, `MapView`, `geo.ts`, `gis-engine::elevation` | e2e MAP-02. Distance is within 0.2% of an independent GeographicLib result. Elevation is within 0.02 m of an independent numpy bilinear sample (desktop) | **Pass** |
| 4 | Identify, popup, highlight with stable IDs | `FeaturePopup`, feature-state `selected` | the popup ID equals the rendered MVT feature id (web, viewer, desktop) | **Pass** |
| 4 | Render hit-test split from exact selection; intersects / within / dwithin; click, box, polygon, freehand | `selection.ts`, `gis-engine::query` ([0013](../../decisions/0013-workspace-state-and-selection.md)) | engine unit oracles (hand-computed). UI box selection equals an independent engine query, per data set, on web and desktop | **Pass** |
| 4 | Only durable intent is persisted | `project.ts`, project schema v2 | e2e: the selection does not survive reopen; layers, opacity, basemap and bookmarks do | **Pass** |
| 5 | Authenticated hosted projects, read-only viewer, publishing a committed revision with consent, unpublish, viewer compatibility | `rust/web-api` ([0012](../../decisions/0012-hosted-projects-and-publishing.md)), `PublicViewer` | e2e OUT-04. The link appears only after the public path is verified. Unpublish returns 410 `no-store`; private API returns 401; no owner data in the public payload | **Pass** |
| 5 | Responsive layouts and keyboard navigation | `styles.css`, `Workspace`, `MapView` ([0014](../../decisions/0014-responsive-and-keyboard.md)) | narrow 375×812 anonymous viewer without horizontal scroll; measurement and elevation driven from the keyboard | **Pass** (automated). Human navigation test pending |

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| MAP-01 | Open 2D data; add, remove and reorder layers and nested groups; group and layer visibility; opacity on overlaps; switch street/satellite/terrain without moving the map | `web.spec.ts` *MAP-01*: add and remove (tree and map style), group visibility that leaves child toggles alone, opacity as compiled paint, layer order in the style, nesting into a new group, and the camera unchanged across a basemap switch. Desktop session 1 repeats add, reorder, opacity and basemap |
| MAP-02 | Restore a saved extent after restart; navigate by coordinates and bounding box; cursor, scale and north at different zooms and bearings; distance, area, bearing and elevation vs known values | `web.spec.ts` *MAP-02* (bookmark survives a reload; desktop: survives an app relaunch); `geo.test.ts` (Vincenty/GeographicLib reference values, DMS parsing); desktop elevation vs numpy |
| MAP-03 | Identify and attribute details; matching highlight; click, box, polygon and freehand selection; exact intersection, containment and proximity; IDs vs fixture oracle | `web.spec.ts` *MAP-03*, desktop session 1, `query.rs` unit oracles, `rust/gis-engine/tests/dataset.rs` |
| OUT-04 | Publish a revision; read-only public link without sign-in; private data boundaries; responsive controls; unpublish propagation | `web.spec.ts` *OUT-04*, `rust/web-api/tests/api.rs` (consent, sanitizing, revoke) |

## Exit gate status

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Open a public layer, inspect and select it, change layer order and opacity, save and reopen — **hosted web** | ✅ 7/7 Playwright tests (Microsoft Edge) | — | — |
| Same — **desktop, from disk, network blocked** | ✅ sessions 1 and 2 against the release binary (WebView2 with a dead proxy, DNS failure and GDAL proxy). No request left the device apart from the deliberate blocked canary | ⏳ | ⏳ |
| Same — **installed desktop app** with the bundled data set | ✅ test-signed NSIS installer (55.3 MiB, 186 MiB installed). Sessions 1 and 2 ran from the installed binary with a system-only PATH and cwd in the install directory, so the repository build was out of reach. Clean uninstall ([installed-desktop.json](installed-desktop.json)) | ⏳ | ⏳ |
| Desktop and hosted results identical for the same queries | ✅ 4 queries (535 / 441 / 195 / 34 IDs) and 2 elevation samples are byte-identical | ⏳ | ⏳ |
| Shared map opens in a narrow browser | ✅ 375×812 anonymous context | — | — |
| Same fixture from disk on each desktop OS | ✅ Windows | ⏳ | ⏳ |
| First navigation test (5 people) | ⏳ **pending**: needs human participants. Protocol: [navigation-test.md](navigation-test.md) | | |

**Phase 1 is complete for Windows, with the automated gate passing. Two items stay open:** the
human navigation test, and the Linux/macOS runs. In CI, the `phase1` job of
`.github/workflows/ci.yml` runs this gate on `windows-2025`; Linux and macOS jobs are experimental.

## Notes and findings

1. **The desktop CSP blocks Ajv.** Ajv compiles validators with `new Function`, which the
   desktop CSP (`script-src 'self'`) rightly forbids, and the window stayed blank. UI code
   now imports `@solvor/contracts/constants`; validation runs in Rust and in tests. The web
   bundle also shrank to about 400 KB gzip.
2. **GDAL's PMTiles driver is vector-only.** Imagery and hillshade are built as MBTiles with
   GDAL overviews and converted losslessly to PMTiles.
3. **MVT feature IDs must be preserved explicitly** (`preserveFID`). Without them,
   identify-to-exact-query hand-off needs a lookup table.
4. **Browser caching vs unpublish.** A cached public map kept rendering after unpublish. Now
   revoked tokens answer 410 `no-store`, and the viewer fetches with `cache: "no-cache"`.
   The live cache window is 60 s for anyone who keeps an already-loaded page open.
5. **Autosave restarts caused false conflicts.** A callback in the effect dependencies started
   a second autosaver. The autosaver is now bound to the workspace only.
