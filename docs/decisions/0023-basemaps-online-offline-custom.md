# 0023: Online basemaps, offline areas and your own basemaps

**Status:** Accepted (Windows) · 2026-11-23

## Context

Until now the basemap came only from the installed data set, which covers one region (Delft,
about 8 × 10 km). Anywhere else the map was empty when zoomed in, and nothing said why. Users
could add a tile service as an ordinary layer, but not as a background, and tile files
(MBTiles, PMTiles) were refused.

## Decision

1. **Online by default, from free providers.** Street, Satellite and Terrain load online and
   cover the world:

   | Kind | Provider | Terms |
   | --- | --- | --- |
   | Street | OpenFreeMap: Liberty (default), Bright, Positron, Dark, Fiord | Free, commercial use allowed, attribution required |
   | Street | VersaTiles: Colorful, Gray | Free; companies are asked to donate; no offline downloads |
   | Satellite | EOX Sentinel-2 cloudless 2016 (with OpenFreeMap names) | CC BY 4.0. The later EOX years are CC BY-NC-SA and are not offered. |
   | Terrain | OpenFreeMap Positron or Liberty + hillshade from AWS Terrain Tiles (Terrarium) | Open data with attribution |

   A provider's style is loaded and merged under the project's layers. Its sources and layers
   are prefixed `ob-` and its attribution is attached to every source. Labels use the
   `sgisfont://` route: the installed font when the label asks for one we have, then the
   provider's font server, then the installed regular font.
2. **Where the map comes from.** For each kind, the project stores its provider and a source.
   `auto` (the default) means online, falling back to a downloaded offline area of that kind,
   then to the installed data set when there is no connection. `device` means stored maps
   only.

   Automated test sessions always use the installed data, so exit gates never depend on the
   internet: WebDriver browsers (`navigator.webdriver`) and desktop sessions started with
   `SOLVOR_TEST_SESSION=1`, which every gate sets.
3. **Offline areas (desktop).** Part of a basemap is downloaded into
   `projects/<id>/basemaps/<fileId>/`:
   - a PMTiles archive (vector tiles stored gzipped);
   - for Terrain, an elevation archive;
   - for Street and Terrain, the style rewritten to local `{base}` addresses, the fonts its
     labels name (8 glyph ranges: Latin, Greek, Cyrillic, Devanagari, punctuation) and its
     sprite.

   OpenFreeMap allows apps to download areas for offline use within limits: 3,000 tiles or
   50 MB per download, at most 4 parallel requests, and a User-Agent naming the app. The
   Rust downloader enforces these, and the dialog estimates the size and suggests the highest
   zoom that fits. VersaTiles offers no offline downloads.
4. **Your own basemaps.** `basemaps.custom` holds basemaps the user brings: a MapLibre style
   URL, an XYZ raster URL, a PMTiles URL, a stored tile file, or an imported image (a
   project dataset). Each requires an attribution.
   - **Tile files:** PMTiles are stored as they are. MBTiles are converted to PMTiles (TMS
     rows become XYZ, gzipped vector tiles are kept, files up to 2 GB).
   - **Styles for vector files:** the OpenMapTiles layout uses a saved style, the Protomaps
     layout uses `@protomaps/basemaps` (BSD-3-Clause), and anything else gets a neutral
     style.
   - **Hosted service:** stores tile files per owner and project and serves them with Range
     requests to the owner only.
5. **Project schema v5.** It adds `basemaps` (per-kind choice, custom basemaps, offline areas)
   and `basemap: "custom:<id>"`. Both are optional, so `v4_to_v5` only bumps the version. v4
   stays as history.
6. **Print** still draws the installed data's basemap; custom basemaps print without one.
   The print panel says so whenever the screen shows another basemap. Printing online and
   custom basemaps (fetching and rendering their tiles in the Rust scene) is follow-up work.
7. **How-to guides.** Every feature where users bring their own data (basemaps, files, links,
   services, imagery, georeferencing, weather, elevation, packages) has a short guide. Each
   says where to start, gives the steps, and lists the limits worth knowing. Guides open from
   "How to" links next to each feature and from Help.

## Consequences

- The map is useful anywhere with a connection. Without one, it shows what was downloaded or
  installed, and the gallery says which.
- Offline areas are per project and are not yet included in offline project packages.
  Published maps support online, link-based and image basemaps, but not stored tile files.
