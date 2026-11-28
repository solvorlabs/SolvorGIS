# Changelog

All notable changes to Solvor GIS are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[semantic versioning](https://semver.org/). The same notes are on the
[website](https://gis.solvor.co.in/changelog/).

## [Unreleased]

### Changed

- Released under the MIT License.
- The web app is at trygis.solvor.co.in.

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

[Unreleased]: https://github.com/solvorlabs/SolvorGIS/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/solvorlabs/SolvorGIS/releases/tag/v0.1.0
