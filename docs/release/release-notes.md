# Solvor GIS 0.3.0: release notes

Faster and smaller, with the same features as 0.2.0. Every number below was measured on the same
computer (AMD Ryzen 7 9700X, Windows 11) with the benchmark suite (`pixi run benchmark`), for the
published 0.2.0 and for 0.3.0; the full tables are in
[benchmarks/README.md](../../benchmarks/README.md).

## What's new

| | 0.2.0 | 0.3.0 |
| --- | ---: | ---: |
| Desktop cold start (median) | 1.22 s | 0.32 s |
| Desktop place lookup (median) | 133 ms | 9 ms |
| Desktop memory in 3D | 1.7 GiB | 1.3 GiB |
| Clip roads to boundaries (hosted job) | 13.0 s | 1.4 s |
| 10-minute service area (hosted job) | 7.7 s | 0.6 s |
| Raster calculator, 50 million cells | 9.4 s | 2.2 s |
| Point-in-polygon, 1 million points | 14.4 s | 3.1 s |
| Large PNG export (~180 megapixels) | 36.7 s | 6.0 s |
| A3 export at 300 dpi | 4.5 s | 0.8 s |
| Web app, first visit: data transferred | 3.5 MiB | 1.3 MiB |
| Web app on slow 4G: first paint / map ready | 10.7 s / 23.6 s | 1.2 s / 9.4 s |
| Building query in a box (hosted, median) | 20.9 ms | 6.0 ms |
| Windows installer | 72.8 MiB | 61.9 MiB |
| Linux `.deb` / AppImage | 122.3 / 183.2 MiB | 81.4 / 167.9 MiB |
| Delft region pack | 124.8 MB | 93.0 MB |
| Luxembourg City region pack | 47.8 MB | 38.8 MB |

- **Map and start-up:** the map and workspace load on demand; the web app batches tile, glyph and
  sprite requests and opens a project with one request; 3D terrain memory is released when you
  return to the flat map; the route stays on the map when you switch basemaps.
- **Analysis and print:** prepared geometries and attribute-only reads for joins, clipping and
  zonal statistics; leaner raster, drainage and overlay code; banded raster rendering and
  streamed SVG and image output.
- **Smaller data:** features stored without repeated bounding boxes (spatial indexes kept), a
  compact place search index, and a seekable archive for the hosted data set.
- **Fixes:** stalled downloads are dropped after two minutes and leftover print files are removed;
  the web app asks you to reload if part of it cannot be loaded after an update; a new search
  cancels the previous one.

## Before you install (0.3.0)

- **Windows:** install over 0.2.0; projects and installed regions are kept.
- **Linux:** install the new `.deb` over 0.2.0 with apt, or replace the AppImage (an installed
  0.2.0 AppImage offers the update when you check for updates).
- **Region packs:** the 0.3.0 packs are made for Solvor GIS 0.3.0. Update the app before
  installing them. Earlier packs keep working.
- Desktop memory with the example project in 2D (about 700 MiB) is still above the provisional
  650 MiB budget; see [known gaps](known-gaps.md).

# Solvor GIS 0.2.0: release notes

Solvor GIS (SGIS) for Linux, and a Windows installer with the same version. The features are
those of 0.1.0 (below); this release adds the Linux platform and fixes JPEG2000 on Windows.

## What's new

- **Linux x64 desktop packages:** a `.deb` for Ubuntu 24.04 and later (installed with apt; uses
  the system's WebKitGTK 4.1) and an AppImage (one file; carries its own WebKitGTK). Both include
  GDAL, PROJ, GEOS, the JPEG2000 plugin, the routing engine and the signed example region, so the
  first launch works offline. Projects and region packs live in
  `~/.local/share/dev.solvor.desktop` and are kept when the package is removed.
- **Updates on Linux:** the AppImage updates itself when you ask (signed with the updater key). A
  `.deb` is updated by installing the next `.deb`; the app says so.
- **A signed routing tool pack for Linux.**
- **Tested like the Windows release:** the installed `.deb` and the AppImage run the core offline
  workflow with networking blocked at the operating-system level (a network namespace) and the
  build environment hidden, with every network connect logged; an online check covers the
  online basemap, search and directions outside the installed region
  ([decision 0026](../decisions/0026-linux-desktop.md)).
- **An offline installer for Windows** that carries the WebView2 runtime, for computers that are
  never online.
- **JPEG2000 on Windows:** the 0.1.0 installer did not include GDAL's JPEG2000 plugin, so
  JPEG2000 files could not be opened. The 0.2.0 installer carries it, and its install test checks
  that the installed GDAL opens a JPEG2000 file.
- **Fixes found on Linux:** one SQLite per process (GeoPackage creation crashed), HTTPS for GDAL
  in the installed app, and executable routing tool packs.

## Before you install (0.2.0)

- See [platform support](platform-support.md): Windows 11 x64 and Ubuntu 24.04 x64 are supported
  for 0.2.0. macOS is not available.
- The AppImage needs FUSE 2 (`sudo apt install libfuse2t64`) or `--appimage-extract-and-run`.
- See [known gaps](known-gaps.md) for what is not tested on Linux.

# Solvor GIS 0.1.0: release notes

The first release of Solvor GIS (SGIS): a desktop GIS workstation for Windows that works fully
offline once data is on the computer, and a hosted web app with the same workspace and project
format.

## What it does

181 capabilities are implemented, and each has a named, verified test in the end-to-end gates
(`tests/gates`):

- **Map workspace:** layers and groups, basemaps (installed, online and your own), bookmarks,
  measurement, identify, selection, split view with linked panes, and 3D terrain with buildings.
- **Data:** Shapefile, GeoJSON, GeoPackage, GeoTIFF/COG, KML/KMZ, CSV/Excel, JPEG2000 and
  GeoParquet. Live WMS, WFS, OGC API, REST and STAC sources with refresh. Batch and drag-and-drop
  import.
- **Editing and query:** attribute table, field calculator, drawing and vertex editing with
  snapping, validation and repair, undo and redo, a visual query builder, reprojection, and data
  lineage on every layer.
- **Analysis:** overlay, joins, proximity, clustering and density, raster calculator, reclassify,
  weighted overlay and zonal statistics, run as jobs with chains, batches, history and replayable
  recipes.
- **Imagery and time:** satellite search, band combinations, cloud masking, spectral indices, land
  surface temperature, change detection, time series, and weather stations and forecasts.
- **Terrain and water:** contours, slope, aspect, hillshade, depressions, flow, watersheds and
  streams; elevation profiles.
- **Search, routing and population:** place search and reverse lookup, directions with optimised
  stop order, drive-time and service areas, travel matrices, and population in areas.
- **Cartography and output:** styles (single, categorized, graduated, choropleth, heatmap,
  rules), labels, legends, charts with a map filter, print layouts, and PDF, SVG, PNG, JPEG and
  GeoTIFF export. Published web maps.
- **Works anywhere:** outside the installed regions, the same tools use free online services
  (decision 0024).

## Also in this release

- **Region packs for any area,** built from pinned public sources and signed. Installing one gives
  a fully offline region: map, search, routing, population, elevation and imagery. This release
  has packs for the Delft example (built in), Luxembourg City and the Netherlands.
- **Signed tool packs** to update or repair the routing engine from local media.
- **Signed app updates,** checked only when you ask; a failed update changes nothing.
- **Projects saved by a newer version open read-only** instead of failing, and are never
  overwritten.
- **Clearer progress for online downloads:** a live status that survives switching panels,
  Cancel, queueing, and a map outline of the area being fetched.
- **Hosted service:** per-user quotas, operational metrics and alert rules, a separate
  migration step for a least-privilege service account, and readable messages when an upstream
  service is down or throttling.
- **Accessibility:** a fix for an invalid ARIA reference on the search box, found by the new
  automated scans.

## Before you install

- See [platform support](platform-support.md). Windows 11 x64 is supported; Linux and macOS are
  not in this release.
- This build is signed with a test certificate, so Windows SmartScreen warns
  ([known gaps](known-gaps.md)).
- See [working offline](offline-workflow.md) and [data provenance](data-provenance.md).
