# 0026 — Linux desktop: .deb and AppImage, library bundling, WebKitGTK, updates and tests

**Status:** Accepted for Ubuntu 24.04 x64 (measured on one machine); other distributions and ARM
pending · 2026-11-29

## Context

Until 0.1.0 the desktop app was built, packaged and tested on Windows 11 only (0008, 0009, 0025).
Release 0.2.0 adds Linux x86_64. The shell is the same Tauri 2 app; on Linux it renders with the
system webview, WebKitGTK 4.1, instead of WebView2. The GIS engine links the pixi (conda-forge)
GDAL 3.12, PROJ 9.7 and GEOS 3.14, which are newer than the distribution's (Ubuntu 24.04 has GDAL
3.8), while WebKitGTK and GTK must come from the system. Both stacks load into one process.

## Decisions

1. **Two packages, x86_64:** a `.deb` (Ubuntu 24.04 and later; it depends on
   `libwebkit2gtk-4.1-0` and `libgtk-3-0`, which apt installs) and an AppImage (one file that
   carries its own WebKitGTK and GTK, for other distributions and for users without sudo). No
   RPM, Flatpak or apt repository yet. The floor is glibc 2.39: the binaries are built on Ubuntu
   24.04.
2. **Layout follows Tauri's resource folder.** The binary is `usr/bin/solvor-desktop`; the
   resources are in `usr/lib/Solvor GIS/`: `native/lib` (bundled libraries), `native/share`
   (GDAL data, `proj.db`), `data/<id>/<version>` (the signed example data set) and
   `routing/{bin,lib}` (the worker keeps its `$ORIGIN/../lib` RUNPATH). The binary's RUNPATH is
   `$ORIGIN/../lib/Solvor GIS/native/lib` (set in `src-tauri/build.rs`, Linux only).
   `configure_gdal` and `routing::worker_exe` look in `../lib/Solvor GIS` from the executable, the
   same rule Tauri uses for the resource folder, so the `.deb`, the AppImage and the isolated
   analysis worker (the same executable) all find them. Windows keeps everything next to the
   executable, unchanged.
3. **Bundle by symbols, not by name** (`scripts/native_bundle.py`, Linux). Only one library per
   soname can be loaded into a process, and a conda-forge glib, fontconfig or cairo would replace
   the ones GTK was built against. The script walks the built binary's closure and, for every pixi
   library, decides:
   - **system copy** when the WebKitGTK/GTK stack already loads that soname and the system copy
     defines every symbol and version the binary and the bundled libraries import from it (Cairo,
     FreeType, glib, libstdc++, zlib, libpng, SQLite, the Kerberos family and others);
   - **bundled** otherwise (GDAL, PROJ, GEOS, spatialite, libtiff, libcurl, OpenSSL, ICU 78,
     libxml2 2.15 and their dependencies: 43 libraries, 125 MiB);
   - **pinned** when a bundled library has the same soname as a stack library whose system copy is
     too old (`libjpeg.so.8`: GDAL uses the 12-bit API of libjpeg-turbo 3; `libpcre2-8.so.0`:
     GDAL needs the `PCRE2_10.47` symbol version). The binary lists them directly, so they load
     before the stack's dependencies, after a check that they also define everything the stack
     imports from them;
   - **isolated** when a bundled library exports names that a stack library of another soname
     also exports. pixi's `libxml2.so.16` (unversioned) and the system's `libxml2.so.2` (used by
     WebKitGTK) share 1,312 names: with both loaded, GDAL's calls would partly bind to libxml2 2.9.
     The bundled definitions and their bundled importers are renamed with
     `patchelf --rename-dynamic-symbols` (prefix `sgis_`); the same applies to 5 ICU names and one
     iconv/charset name.
   The OpenJPEG plugin ships in `native/lib/gdalplugins` (0002 calls it core); Arrow/Parquet stays
   an optional pack, not distributed yet.
4. **One SQLite per process on Linux.** rusqlite's `bundled` SQLite is linked statically into
   each executable, and on Linux an executable exports the `sqlite3_*` symbols that libgdal and
   libproj import, so GDAL called two SQLite copies at once (spatialite crashed creating a
   GeoPackage), and two copies on one file break POSIX locking. On Linux `scripts/nativeenv.py`
   sets `LIBSQLITE3_SYS_USE_PKG_CONFIG=1`, so rusqlite links the same SQLite as GDAL. Windows keeps
   the bundled copy (DLL imports bind to their own DLL). No Cargo file changes.
5. **No build-machine paths at run time.** conda-forge libraries carry paths into the pixi
   environment: GDAL's plugin folder and libcurl's CA bundle. A packaged Linux app sets
   `GDAL_DRIVER_PATH` to its own plugin folder and `CURL_CA_BUNDLE` to the system certificates.
6. **WebKitGTK differences.** The local protocol is `solvor://localhost` (WebView2 uses
   `http://solvor.localhost`; the transport already chose by platform). MapLibre, WebGL terrain,
   the custom protocol from web workers and the CSP work unchanged in WebKitGTK 2.52. There is no
   remote debugging port, so tests use WebDriver (decision 8). Under Xvfb, WebKitGTK renders with
   Mesa software rendering (it logs a DRI3 warning).
7. **Updates.** The Tauri updater can replace only an AppImage, so only the AppImage updates itself
   (signed with the existing updater key; `latest.json` lists `linux-x86_64` → the AppImage). A
   `.deb` install refuses the in-app update with a message that points to the download page;
   the next `.deb` is installed with apt. A Linux routing tool pack carries the worker's `lib/`,
   and the app marks the installed entry executable (zip entries carry no Unix mode).
8. **Tested like the Windows install test** (`tests/gates/core/linux_desktop.py`,
   `pixi run gate-linux-desktop`, also run by `pixi run package-desktop`): tauri-driver and
   WebKitWebDriver drive the installed app through the core workflow of `desktop.spec.ts`, plus
   directions, a drive-time area, 3D terrain, exports and a JPEG2000 read. Networking is blocked
   by the operating system (a network namespace with only loopback), the checkout's `.pixi` is
   hidden, the environment is minimal, and every `connect()` of the app and its WebKit processes
   is logged with strace. Automated sessions never use online services (0023), so the online
   check starts the app normally and drives it with xdotool, and names the services it reached
   from the DNS queries in its own strace log. It also runs the app's `--proof` mode, which
   renders raster tiles from public Cloud-Optimized GeoTIFFs over HTTPS through GDAL, to cover
   decision 5.

## Evidence (`.build/evidence/linux/`)

Measured on Ubuntu 24.04.5 LTS x64 (kernel 7.0, 16 logical CPUs, 31 GB of RAM, WebKitGTK
2.52.6-0ubuntu0.24.04.2), Xvfb 1600 × 900 with Mesa software rendering. Figures from the final
build are in `package.json`.

- **Packages:** `.deb` 122.3 MiB (320 MiB installed, 233 files); AppImage 183.2 MiB (691 MiB
  extracted: it carries WebKitGTK, GTK and, because linuxdeploy copies every library the binary
  resolves into `usr/lib`, a second copy of the GIS libraries).
- **Native bundle:** 43 bundled libraries plus the OpenJPEG plugin (136 MiB with GDAL and PROJ
  data); 105 system libraries used as they are; 2 pinned; 4 isolated (1,319 renamed symbols).
- **Standalone check:** with only the bundled libraries on the library path and no pixi
  environment, `solvor-gis-selftest` passes 15 of 16 checks; GeoParquet fails as intended (the
  Arrow/Parquet pack is not bundled).
- **Installed `.deb` and AppImage, offline:** both pass every step: the example project draws;
  identify; a box selection equals the engine's exact query (79 features); place search;
  directions (867 m) and a 5-minute drive-time area with its population (routing worker); a
  measured distance within 0.002 of a Vincenty geodesic; the DEM sample equals the independent
  NumPy value (8.00 m); 3D terrain with about 5,500 extruded buildings; a PDF (A4 landscape, one
  page, with the title) and a PNG read back with pypdf and GDAL; a JPEG2000 file read; the project
  saved, the app closed, relaunched and the project intact; a request to example.com fails. The
  strace logs show no connect() to a non-loopback address and no DNS query. No mapped file comes
  from a pixi or build folder.
- **Online:** the installed app draws the OpenFreeMap basemap, finds Gare du Nord through Photon,
  and routes 6.9 km across Paris through the FOSSGIS Valhalla server; its DNS queries name
  `tiles.openfreemap.org`, `photon.komoot.io` and `valhalla1.openstreetmap.de`. In `--proof`
  mode, with `.pixi` hidden, GDAL rendered 185 raster tiles from three public COGs, downloading
  156 MB over HTTPS (Copernicus DEM on AWS, Sentinel-2 on Earth Search).
- **Updates:** the AppImage's `.sig` verifies against the public key in `tauri.conf.json`
  (checked independently with Python's Ed25519 and BLAKE2b).
- **Install and removal:** `apt install` puts the binary in `/usr/bin` and the rest in
  `/usr/lib/Solvor GIS`; `ldd` with an empty environment finds every library, libgdal from the
  package. `apt remove` leaves no file of the package, and the user's data folder
  (`~/.local/share/dev.solvor.desktop`) is kept.

## Consequences

- Linux joins the supported platforms for 0.2.0 ([platform support](../release/platform-support.md)).
  Windows stays at 0.1.0 until its 0.2.0 installer is built; the website lists each file's
  version.
- The other area gates still need WebView2; they run on Windows only. Porting them to WebDriver is
  open, as are Linux budgets, other distributions, ARM, Wayland sessions with a real GPU, and a
  signed apt repository ([known gaps](../release/known-gaps.md)).
- The `installer-smoke` workflow has a Linux job that runs `pixi run package-desktop --no-online`;
  it has not run on GitHub yet.
- Revisit when: the AppImage tooling stops copying the bundled libraries twice (or the bundle moves
  to `usr/lib`), conda-forge adds symbol versions to libxml2, Ubuntu's WebKitGTK stack moves to
  libraries newer than the pixi ones (the pinned set then changes), or Tauri can update a `.deb`
  safely.
