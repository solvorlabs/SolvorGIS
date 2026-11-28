# Solvor GIS 0.1.0: release notes

The first release of Solvor GIS (SGIS): a desktop GIS workstation for Windows that works fully
offline once data is on the computer, and a hosted web app with the same workspace and project
format.

## What it does

All 181 capabilities in the public-data feature list are implemented and each has a named,
verified test (the item-by-item record is [acceptance.md](acceptance.md)):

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

## New in the release round (Phase 8)

- **Region packs for any area,** built from pinned public sources and signed. Installing one gives
  a fully offline region: map, search, routing, population, elevation and imagery. This release
  has packs for the Delft example (built in), Luxembourg City and the Netherlands.
- **Signed tool packs** to update or repair the routing engine from local media.
- **Signed app updates,** checked only when you ask; a failed update changes nothing.
- **Projects saved by a newer version open read-only** instead of failing, and are never
  overwritten.
- **An offline installer** that carries the WebView2 runtime.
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
