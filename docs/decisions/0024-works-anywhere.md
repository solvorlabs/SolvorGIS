# 0024: Working outside the installed region

**Status:** Accepted (Windows) · 2026-11-26

## Context

The installed data set covers one region (Delft). After 0023 the basemap worked everywhere,
but most other tools still stopped at the region's edge:

- search found nothing elsewhere;
- new projects always opened on Delft;
- clicking the map identified nothing;
- elevation, profiles and 3D had no data;
- Browse Data offered only Delft layers;
- print drew an empty background.

## Decision

With a connection (and never in automated test sessions), these tools use free online services
outside the installed region. Every answer is labelled with where it came from.

1. **Place search.** When the installed index has no match, or the map is outside the region,
   the command search adds results from Photon (komoot), marked "online". Photon is
   OpenStreetMap-based and free with fair use. "What's here?" outside the region uses Photon's
   reverse lookup.
2. **Where a project starts.** "New blank project" asks where to work: an online place search,
   or the installed region in one click. Areas open fitted to their extent, and points open at
   a zoom suited to their kind.
3. **Identify on the basemap.** A click that hits no project feature identifies the basemap
   feature underneath: a named place or point of interest first, then a building, then
   anything named. Labels and icons get an 8 px target and shapes 4 px. The popup shows the
   kind, the name (or "No name recorded"), useful attributes and the building height from the
   map data.
4. **Elevation anywhere.** The elevation tool, the map menu, profiles and 3D use the installed
   or project elevation model where it covers the point. Elsewhere they read AWS Terrain Tiles
   (Terrarium PNG, zoom 13, bilinear), the same open data as the hillshade.
   - Profiles switch to the online tiles when the line leaves the chosen model, and say so.
   - 3D picks a model covering the view, else the online tiles (`terrarium` encoding).
   - With an online basemap, 3D buildings extrude the basemap's buildings (`render_height`,
     `render_min_height`).
5. **Data for this area.** Outside the region, Browse Data lists every layer of the installed
   data set with its online equivalent for the current view:
   - the nine OpenStreetMap layers (buildings, roads, railways, water bodies, waterways, land
     use, shops and amenities, place names, administrative boundaries from district level
     down) download through the Overpass API, keep only the layer's geometry type, and keep
     the data set's style;
   - Sentinel-2 opens the online imagery search; hillshade uses the Terrain basemap;
     elevation is used online automatically;
   - population says it needs region data;
   - any `key=value` tag can be downloaded too.

   Overpass answers are converted to GeoJSON (nodes, ways, and multipolygon or boundary
   relations with assembled rings) and imported like a file, as editable project layers. Areas
   are capped per layer, from 12 km² for buildings to 5,000 km² for place names. Busy servers
   are retried with back-off, then a second public server is tried. The installed data set is
   listed below, folded.
6. **Print the on-screen basemap.** When the map shows an online, offline-area or custom
   basemap, the app renders it in a hidden map for the layout frame. The frame's Web Mercator
   bounds are computed exactly as in the print scene, rotation included.
   - The image matches the print resolution, with at most 4,096 px per side, and labels keep
     their on-screen size.
   - The image goes with the preview or export (`BasemapImage`). The scene draws it as the
     bottom layer instead of the installed basemap and adds its attribution.
   - Project layers stay vectors.
   - The hosted print routes accept bodies up to 48 MB.
7. **Directions and drive-time areas.** When a stop (or the origin) is outside the installed
   routing graph, or no graph is installed, routes, optimised stop order and drive-time
   polygons come from the public Valhalla server of FOSSGIS e.V. (`valhalla1.openstreetmap.de`).
   - Its terms allow third-party use with attribution, a link to report map errors, at most one
     request per second and no heavy use, with no availability guarantee. All requests share
     one queue that keeps a second between them, and are made only on a user action.
   - Unreachable legs are found by routing each leg on its own. Optimised order keeps the first
     and last stops in place (the server's rule). Drive-time polygons (up to 120 minutes, four
     contours) are imported as a project layer.
   - Exact reachable roads and population estimates still need region data.
   - The OSRM demo server is non-commercial only and is not used.
8. **Privacy.** About and the guides say which services receive searches, clicked places,
   elevations, data requests and route stops. Nothing goes out offline or in test sessions
   (`navigator.webdriver`, `SOLVOR_TEST_SESSION`).

## Consequences

Search, project setup, identify, elevation, 3D, data, directions, drive-time areas and print
work anywhere online. Routing outside the region depends on a free shared server; region packs
(Phase 8) remove that dependency. Population, exact service areas and catchments still need
region data.
