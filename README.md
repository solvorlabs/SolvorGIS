# Solvor GIS

**A GIS that keeps working when the network doesn't.** Solvor GIS is a desktop GIS for Windows
and Linux that works fully offline once a region is installed, plus a web app with the same workspace and
project format. Maps, editing, analysis, satellite imagery, terrain, search, routing, population
and print all run on your own computer. Online, the same tools work anywhere in the world using
free public data.

[Website](https://gis.solvor.co.in) · [Download for Windows and Linux](https://gis.solvor.co.in/download/) ·
[Try it online](https://trygis.solvor.co.in) · [Documentation](https://gis.solvor.co.in/docs/) ·
[Changelog](CHANGELOG.md)

![The Solvor GIS workspace with the example project and the Analyze panel open](apps/site/public/screens/workspace.png)

## Features

- **Map workspace:** layers and groups; street, satellite and terrain basemaps; bookmarks,
  measurement, identify and selection; split view with linked panes; 3D terrain and buildings.
- **Your data:** Shapefile, GeoJSON, GeoPackage, KML/KMZ, CSV and Excel, GeoTIFF/COG, JPEG2000 and
  GeoParquet; live WMS, WFS, OGC API, REST and STAC sources; drag and drop and batch import.
- **Editing and query:** attribute table, field calculator, drawing and vertex editing with
  snapping, validation and repair, undo and redo, a visual query builder, and lineage on every layer.
- **Analysis:** overlay, joins, proximity, clustering and density, raster calculator, reclassify,
  weighted overlay and zonal statistics, run as jobs with chains, batches and replayable recipes.
- **Imagery, terrain and water:** satellite search, band combinations, cloud masks, spectral
  indices, change over time; slope, aspect, hillshade, contours, profiles, flow and watersheds.
- **Places, routes and people:** place search and reverse lookup, directions with optimised stop
  order, drive-time areas, travel matrices, and population in any area.
- **Print and publish:** styles, labels, legends and charts that filter the map; print layouts to
  PDF, SVG, PNG, JPEG and GeoTIFF; read-only web maps shared by link.
- **Offline by design:** signed region packs install a whole city or country; the app never goes
  online without saying so, and projects keep working when data is missing.

## Install

Download from the [download page](https://gis.solvor.co.in/download/) and check the SHA-256.

- **Windows 11 x64:** run the installer. It installs for your user only and needs no
  administrator rights.
- **Linux x64 (Ubuntu 24.04 or later):** install the `.deb` with
  `sudo apt install ./Solvor-GIS_0.3.0_amd64.deb`, or make the AppImage executable and run it
  (it needs FUSE 2: `sudo apt install libfuse2t64`). The `.deb` uses the system's WebKitGTK 4.1;
  the AppImage carries its own.

macOS desktop builds are not available yet. The [web app](https://trygis.solvor.co.in) works in
Edge, Chrome and Safari on any platform.

## Build from source

The native toolchain (GDAL, PROJ, GEOS, Cairo, Node and pnpm) is pinned with
[pixi](https://pixi.sh); Rust is pinned in `rust-toolchain.toml`. The same commands work on
Windows 11 and on Ubuntu 24.04 (install the WebKitGTK/Tauri prerequisites first, see
[docs/setup.md](docs/setup.md)).

```powershell
pixi install
pixi run bootstrap
pixi run test
pixi run dev-desktop     # the desktop app in development mode
```

[docs/setup.md](docs/setup.md) covers prerequisites, the example data set, the hosted stack
(`pixi run dev-api`, `pixi run dev-web`), the Windows installer, the Linux packages
(`pixi run package-desktop` builds a `.deb` and an AppImage on Linux) and troubleshooting.
[tests/README.md](tests/README.md) explains the test suites and end-to-end gates.
To host the website and web app yourself, see [infra/vm/README.md](infra/vm/README.md).

## Repository layout

| Path | Contents |
| --- | --- |
| `apps/web` | Web app bootstrap and hosted transport (Vite) |
| `apps/desktop` | Tauri desktop shell, local transport, Windows installer and Linux packages, signing |
| `apps/site` | The website, gis.solvor.co.in (Astro) |
| `packages/workspace-ui` | The shared map workspace (React, MapLibre GL JS) used by web and desktop |
| `packages/contracts` | JSON Schemas for projects and APIs, generated TypeScript types |
| `rust/gis-engine` | Tool registry and GDAL/PROJ/GEOS bindings |
| `rust/workspace-data` | Import, stores (GeoPackage, PostGIS), editing, analysis jobs, search, routing client, packages |
| `rust/project-store` | Project documents and migrations, local project store, blob store |
| `rust/print-export` | Print scenes: Cairo PDF/SVG and banded PNG/JPEG |
| `rust/public-data` | Public data source adapters and attribution |
| `rust/web-api` | The hosted API: accounts, projects, publishing, data delivery |
| `rust/contracts` | Rust types generated from the shared schemas |
| `workers/routing` | Valhalla routing worker (JSON lines over stdio) and its build |
| `pipelines/public-data` | Builders for signed data sets, region packs and fixtures |
| `fixtures` | Small test fixtures and the signed manifest for large ones |
| `tests` | End-to-end gates, Playwright specs and toolchain proofs |
| `benchmarks` | Speed, memory and size benchmarks, with the latest results |
| `docs` | Developer setup, [decision records](docs/decisions/README.md), licences, release notes and plans |
| `infra` | Local services, production-like staging and self-hosting |
| `config` | Per-environment configuration for the hosted API |

## Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first,
and follow the [code of conduct](CODE_OF_CONDUCT.md). Report security problems privately as
described in [SECURITY.md](SECURITY.md).

## Licence

Solvor GIS is released under the [MIT License](LICENSE). It bundles third-party components under
their own licences, listed in [docs/licences/THIRD_PARTY_NOTICES.md](docs/licences/THIRD_PARTY_NOTICES.md).

Maps and data come from public sources with their own licences, for example OpenStreetMap
(© OpenStreetMap contributors, ODbL), Copernicus Sentinel and DEM data, WorldPop (CC BY 4.0) and
Natural Earth. The app adds the right attribution to exports and printed maps.

Solvor GIS is built by [Solvor](https://solvor.co.in).
