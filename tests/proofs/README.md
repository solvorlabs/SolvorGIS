# Toolchain proofs

Each proof checks one risky part of the native toolchain with a repeatable command, and writes
its result to `.build/evidence/proofs/` (gitignored). `pixi run bench` runs them all and updates
`summary.json`; `pixi run bench --only print routing` or `--skip shell installer` picks some.

| Proof | Command | What it checks |
| --- | --- | --- |
| `selftest` | `pixi run python scripts/solvor.py cargo run --release -p solvor-gis-engine --bin solvor-gis-selftest -- --fixtures fixtures --out .build/evidence/proofs/gis-selftest.json` | GDAL/PROJ/GEOS drivers; JPEG2000, COG, GeoParquet, XLSX, zipped Shapefile, KML/KMZ and GeoPackage decoding; offline CRS grids; raster round-trips |
| `sizes` | `pixi run python scripts/native_bundle.py` | size of the native core bundle and the optional pack increments |
| `routing` | `pixi run python tests/proofs/routing_proof.py` | the Valhalla worker against fixture answers: route, optimised order, matrix, isochrones, restricted turns, distance vs time (needs the worker and graphs) |
| `print` | `pixi run python tests/proofs/print_proof.py` | Cairo PDF/SVG with vector paths, embedded text, clipped rasters and a north arrow; PNG/JPEG memory at A3 and one large export |
| `shell` | `pixi run python tests/proofs/shell_proof.py --build --runs 3` | the Tauri shell in the real webview, online and offline: PMTiles/COG over the network and from verified local bytes, terrain with extrusions, split view; startup, frame and memory figures (opens windows) |
| `installer` | `pixi run package-desktop` | the test-signed NSIS installer: install, open online and offline projects from the installed app, uninstall (opens windows) |

Other files here:

- `test_toolchain.py`: fast checks run by `pixi run test` (schemas, fixtures, manifests).
- `source_probes.py`: measures how each public data source can be delivered (range reads, CORS,
  sizes); the weekly `live-smoke` workflow runs it.
- `imagery_live.py`: a live check of the public imagery catalogues, also run by `live-smoke`.

The findings that shaped the design are recorded in the decision records, for example
[0002](../../docs/decisions/0002-native-gis-toolchain.md) (toolchain),
[0004](../../docs/decisions/0004-routing.md) (routing),
[0006](../../docs/decisions/0006-print-export.md) (print) and
[0008](../../docs/decisions/0008-desktop-shell.md) (desktop shell).

## Not yet verified

- Linux and macOS: the proofs above, their webviews (WebKitGTK, WKWebView), packaging
  (AppImage/DEB, notarized .app/.dmg) and the routing worker build. The hosted server builds on
  Ubuntu (see `infra/vm/README.md`).
- A clean-machine install outside CI (the `installer-smoke` workflow installs on a fresh runner).
