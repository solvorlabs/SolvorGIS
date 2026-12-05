# Changelog

All notable changes to Solvor GIS are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[semantic versioning](https://semver.org/). The same notes are on the
[website](https://gis.solvor.co.in/changelog/).

## [Unreleased]

## [0.3.0] - 2026-12-05

Faster and smaller: the same features as 0.2.0, with quicker start-up, analysis, print and map
loading, and smaller downloads. Measured with the benchmark suite (`pixi run benchmark`); the
numbers are in [benchmarks/README.md](benchmarks/README.md).

### Changed

- **Start-up and map loading:** the web and desktop apps load the map and workspace on demand. The
  web app batches map tile, glyph and sprite requests, and opens a project with one request. The
  desktop app reuses open tile files. 3D terrain memory is released when you return to the flat
  map, and switching basemaps keeps the route on the map.
- **Analysis:** spatial joins, clipping and zonal statistics reuse prepared geometries and read
  only the attributes they need. The raster calculator, zonal statistics, drainage tools and
  overlays do less work and allocate less memory.
- **Print and export:** paths are drawn in batches, raster output is rendered in bands with less
  memory, and large SVG and image files are streamed to disk. Large exports are several times
  faster.
- **Hosted server:** data set verification runs while the database starts, catalog and elevation
  metadata are reused, the web app's files are sent compressed, and print downloads are streamed
  from a temporary file.
- **Smaller data:** the example data sets and region packs store features without repeated
  bounding boxes (the spatial indexes stay), the place search index stores repeated values once,
  and the hosted data set keeps its features in a seekable archive. Region packs are about a
  quarter smaller.
- **Smaller packages:** release builds are optimised for size, except the analysis, print and
  compression code, which stays optimised for speed. The Windows installer carries only the ICU
  data its libraries use, and checks it before packaging.

### Fixed

- A download the client stops reading (a stalled print or package download) is dropped after two
  minutes, and print files left behind by a stopped server are removed.
- If part of the web app cannot be loaded (for example after the site was updated), it asks you
  to reload instead of showing an error screen; the start screen's background map never blocks
  sign-in.
- Changing the search text cancels the previous search request in the web app.

### Notes

- **Region packs:** the 0.3.0 packs need Solvor GIS 0.3.0 or later. Packs from earlier releases
  keep working in 0.3.0.
- **Linux:** the `.deb` is 81 MiB instead of 122 MiB (its payload is now XZ-compressed) and
  installs to 233 MiB instead of 320 MiB; the AppImage is 168 MiB instead of 183 MiB. The Linux
  routing tool pack is 5.4 MiB instead of 12.7 MiB.

## [0.2.0] - 2026-12-02

Solvor GIS for Linux, and a Windows installer with the same version.

### Added

- **Desktop app for Linux x64:** a `.deb` for Ubuntu 24.04 and later and an AppImage, with the
  same features as on Windows and the example region (Delft) built in. GDAL, PROJ, GEOS, the
  JPEG2000 plugin and the routing engine ship inside; the `.deb` uses the system's WebKitGTK 4.1
  and the AppImage carries its own. See [decision 0026](docs/decisions/0026-linux-desktop.md).
- **Signed updates for the AppImage,** checked only when you ask. A `.deb` install says that it is
  updated by installing the next `.deb`.
- **A signed routing tool pack for Linux** (`.sgistool`), with the worker's libraries.
- **Offline installer for Windows,** which carries the WebView2 runtime for computers that are never
  online. Not yet tested on a computer without WebView2.
- **Linux desktop gate** (`pixi run gate-linux-desktop`): the installed `.deb` and AppImage run the
  core offline workflow in a network namespace with the build environment hidden, every network
  connect is logged, and an online check drives the app like a person. `pixi run package-desktop`
  builds, installs, tests and removes the Linux packages.

### Changed

- Released under the MIT License.
- The web app is at trygis.solvor.co.in.
- The website lists each download's own version and platform.

### Fixed

- **JPEG2000 on Windows:** the 0.1.0 installer did not include GDAL's JPEG2000 plugin, so
  JPEG2000 files could not be opened. The 0.2.0 installer carries the plugin and its library, and
  the installer test checks that the installed GDAL opens a JPEG2000 file.

On Linux (found while porting; Windows was not affected):

- One SQLite per process on Linux: the statically linked SQLite of the project store no longer
  takes over GDAL's calls (GeoPackage creation crashed in spatialite).
- Online raster reads over HTTPS in the installed Linux app use the system's CA certificates and
  the bundled GDAL plugins, not paths of the build machine.
- An installed routing tool pack is executable on Linux, and the Linux pack carries the worker's
  libraries.

### Known limitations

- Linux packages are tested on Ubuntu 24.04 x64 only, under Xvfb. No ARM, RPM or Flatpak.
- GeoParquet import needs GDAL's Arrow/Parquet pack, which is not distributed yet.
- See [docs/release/known-gaps.md](docs/release/known-gaps.md) for the full list.

## [0.1.0] - 2026-11-27

The first release.

### Added

- **Desktop GIS for Windows that works fully offline:** map workspace, data import and live
  services, editing, analysis jobs, imagery and time, terrain and water, search, routing and
  population, cartography, charts, print and publishing. There are 181 capabilities, each covered
  by a test.
- **Web app** with the same workspace and project format.
- **Works anywhere online:** outside installed regions, basemaps, search, data for the view,
  directions, drive-time areas, elevation and population come from free public services.
- **Region packs** for fully offline cities and countries, signed and checked file by file.
- **Tool packs** to update or repair the routing engine from a file.
- **Signed app updates**, checked only when you ask.
- **Download progress** that stays visible when you switch panels, with cancel, queueing and a
  map outline of the area being fetched.

### Changed

- A project saved by a newer version opens read-only and is never overwritten by an older version.
- Before a project is upgraded to a newer format, a backup copy is kept next to it.

### Known limitations

- Windows only for the desktop app; macOS and Linux are planned.
- The installer is signed with a test certificate, so Windows SmartScreen may warn.
- Desktop memory use is above the target with large 3D scenes.
- See [docs/release/known-gaps.md](docs/release/known-gaps.md) for the full list.

[Unreleased]: https://github.com/solvorlabs/SolvorGIS/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/solvorlabs/SolvorGIS/releases/tag/v0.2.0
[0.1.0]: https://github.com/solvorlabs/SolvorGIS/releases/tag/v0.1.0
