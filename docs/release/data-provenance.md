# Data provenance

Every layer in Solvor GIS records where it came from (provider, revision, licence, attribution,
the transformations applied). You can read this in **Layer details → Source and lineage**. Exports
and printed maps carry the attributions of the layers they show. This page lists the sources the
app uses.

## Installed data (works offline)

Region packs are built from pinned inputs by `pipelines/public-data/build_dataset.py`, then signed
(Ed25519) and verified byte for byte before use. A pack's `catalog.json` names the exact revisions.

| Source | Used for | Licence | Attribution |
| --- | --- | --- | --- |
| OpenStreetMap, through Geofabrik extracts (pinned dated file and replication time) | Map tiles, feature layers, place search index, routing graph | ODbL 1.0 | © OpenStreetMap contributors |
| Copernicus Sentinel-2 L2A (Element 84 Earth Search, one pinned scene per pack) | Satellite basemap and imagery layer | Copernicus Sentinel data terms (free, with attribution) | Contains modified Copernicus Sentinel data (year of the scene) |
| Copernicus DEM GLO-30 (AWS open data) | Elevation, hillshade, terrain tools, profiles | Copernicus DEM licence (free, with attribution) | Copernicus DEM GLO-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the EU and ESA |
| WorldPop Global2 R2025A, constrained, 100 m | Population layer and counts (total, female, male, age groups) | CC BY 4.0 | WorldPop (www.worldpop.org), University of Southampton |
| Natural Earth 1:50m | Small-scale overview map | Public domain | Made with Natural Earth |
| Noto Sans (protomaps basemaps-assets, pinned commit) | Map labels | SIL Open Font License 1.1 | — |

Each packed region shows its own revisions in Layer details. Built so far:
- the Delft example, which ships with the app;
- Luxembourg City;
- the Netherlands, country-wide (imagery and elevation for an area around Utrecht).

## Online sources (used only with a connection, never in test sessions)

| Service | Used for | Terms |
| --- | --- | --- |
| OpenFreeMap | Default street basemaps | OpenStreetMap data, ODbL; free service, fair use |
| VersaTiles | Alternative street basemaps | OpenStreetMap data, ODbL |
| EOX Sentinel-2 cloudless 2016 | Satellite basemap anywhere | CC BY 4.0, EOX IT Services GmbH |
| AWS Terrain Tiles (Mapzen) | Hillshade and 3D anywhere | open data; SRTM, Copernicus and other sources |
| Copernicus DEM GLO-30 (AWS) | "Get elevation for this view" | as above |
| Photon (komoot) | Place search and "What's here?" anywhere | OpenStreetMap data, ODbL; fair use |
| Overpass API | OpenStreetMap layers for any area (Browse Data → Data for this area) | OpenStreetMap data, ODbL; fair use |
| FOSSGIS Valhalla (valhalla1.openstreetmap.de) | Directions, drive-time areas and travel matrices anywhere | OpenStreetMap data; [FOSSGIS terms](https://www.fossgis.de/arbeitsgruppen/osm-server/nutzungsbedingungen/), fair use |
| WorldPop API v3 | Population anywhere | CC BY 4.0 |
| STAC catalogues (Copernicus Data Space, Earth Search, Planetary Computer) | Satellite scene search | each provider's terms |
| NOAA NCEI (GHCN-Daily) | Weather station records | public domain (US government) |
| Open-Meteo | Weather forecasts and reanalysis | CC BY 4.0 |

**What leaves the device.**
- Nothing is sent unless you use an online feature.
- Search text, places you look up, route stops, areas you count and the map area for tiles go
  only to the service that answers them (About shows this list).
- There is no usage telemetry.
- Problem reports are built only when you ask, shown in full, and sent by you.
