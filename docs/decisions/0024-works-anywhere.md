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
   - elevation: "Get elevation for this view" (see 9);
   - population opens the online WorldPop tools (see 10);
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
   - Exact reachable roads still need region data.
   - The OSRM demo server is non-commercial only and is not used.
   - In Analyze, drive-time areas, service areas (as approximate polygons), travel matrices
     (`sources_to_targets`, up to 50 × 50) and population in areas run through the online
     services when their inputs are outside the region; results are project layers.
8. **Nearby places.** Outside the region, "What's here?" gives the nearest named place from
   Photon with its distance, and "What's nearby?" lists named shops, amenities, sights and stops
   within 500 m from Photon's reverse lookup, else Overpass when Photon has none (inside the
   region, from the installed index).
9. **Elevation for any area.** Terrain and Browse Data add the Copernicus DEM GLO-30 for the
   view (up to 1° on each side; the same model as the installed one) as a project raster, so
   slope, aspect, hillshade, contours and the hydrology tools work anywhere. The host reads the
   public COG tiles on AWS (`copernicus-dem-30m`) over the network with GDAL (only the needed
   blocks), joins them in a VRT, cuts the view and imports it. Tiles over open sea do not exist
   and are skipped. The browser cannot read those files directly (no CORS).
10. **Population anywhere.** The WorldPop API v3 (WorldPop Global2 R2025A, 100 m, CC BY 4.0,
    no key: 1,000 requests a day, areas up to 100,000 km²) gives people in the view, people in
    each area of a polygon layer (as a copy with a `population` column), population grids of the
    view (GeoTIFF, 100 m or 1 km) and population inside online drive-time areas.
11. **Offline packages elsewhere.** "Include the basemap for this area" downloads the on-screen
    online basemap for the package area while the package is built (the offline-area download,
    within the provider's limits). Its files travel as `basemaps/<fileId>/…` entries (role
    `basemap`), the packaged project lists it as its only offline area, and installing the
    package restores the files into the new project's basemap folder. Delft-only products are
    marked as such in the package form.
12. **Privacy.** About and the guides say which services receive searches, clicked places,
    elevations, data requests, route stops and counted areas. Nothing goes out offline or in test sessions
   (`navigator.webdriver`, `SOLVOR_TEST_SESSION`).

## Consequences

Search, project setup, identify, nearby places, elevation, terrain analysis, 3D, data,
directions, drive-time areas, travel matrices, population, offline packages and print work
anywhere online. They depend on free shared services with fair-use limits and no availability
guarantee; region packs (Phase 8) remove that dependency. Exact service areas (reachable roads)
still need the installed road graph.
