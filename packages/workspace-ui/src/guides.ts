/**
 * Short how-to guides for everything a user brings in themselves: basemaps, files, links, web
 * services, satellite images, scanned maps, weather, elevation data and offline packages. Each
 * guide says where to start, the steps, and the limits worth knowing. Shown in the Guide dialog
 * (from "How to" links next to each feature, and from Help).
 */
export interface Guide {
  id: GuideId;
  title: string;
  /** Where in the app this starts. */
  where: string;
  intro: string;
  steps: string[];
  notes?: string[];
}

export type GuideId =
  | "basemaps"
  | "basemaps-offline"
  | "basemaps-custom"
  | "osm-data"
  | "anywhere"
  | "add-files"
  | "add-link"
  | "services"
  | "imagery"
  | "georef"
  | "weather"
  | "terrain"
  | "packages";

export const GUIDES: Guide[] = [
  {
    id: "basemaps",
    title: "Choose a basemap",
    where: "Layers → Basemap → Settings",
    intro: "The basemap is the map under your layers. Street, Satellite and Terrain load online from free providers and cover the whole world.",
    steps: [
      "Pick Street, Satellite, Terrain or None in the basemap gallery of the layer list.",
      "To change the look, open Settings under Basemap, then Map styles, and choose a provider for each kind (for example OpenFreeMap Positron for a quiet map under your data).",
      "Under “Where the map comes from”, keep Online, or choose “Only maps stored on this device” to never load map tiles from the internet.",
    ],
    notes: [
      "With no connection, Solvor GIS shows your offline areas, or the map stored with the installed data, which only covers the installed region.",
      "Providers ask for attribution. Solvor GIS shows it on the map and on prints.",
      "Print and export include the basemap on screen as an image at the export resolution, with its attribution.",
    ],
  },
  {
    id: "basemaps-offline",
    title: "Use basemaps without a network",
    where: "Layers → Basemap → Settings → Offline areas (desktop app)",
    intro: "Download the part of a basemap you need before you go offline. Areas are stored with the project on this device.",
    steps: [
      "Move the map to the area you need.",
      "Open Settings under Basemap, then Offline areas.",
      "Choose the basemap (Street, Satellite or Terrain), give the area a name and set “Most detail”. The estimate shows tiles and size.",
      "Select Download. When it finishes, the area is used automatically whenever there is no connection.",
    ],
    notes: [
      "OpenFreeMap allows up to 3,000 tiles or 50 MB per download, enough for a large city at street level. For a bigger area, download several areas or lower the detail.",
      "VersaTiles styles cannot be downloaded; use an OpenFreeMap style for offline areas.",
      "Offline areas are not yet included in offline project packages.",
    ],
  },
  {
    id: "basemaps-custom",
    title: "Bring your own basemap",
    where: "Layers → Basemap → Add (or Settings → Your basemaps)",
    intro: "Use any map as the background: a map service you have access to, a tile file of your region, or an aerial or drone image.",
    steps: [
      "Select Add in the basemap gallery.",
      "Choose the type: a map style link (style.json), a raster tiles link with {z}, {x} and {y}, a PMTiles link, a tile file (.pmtiles or .mbtiles), or an image file (GeoTIFF).",
      "Give it a name and the attribution its owner asks for (for example “© OpenStreetMap contributors”), then select Add basemap. It becomes the active basemap.",
    ],
    notes: [
      "Tile files work offline. To make one for your region, export an MBTiles file from QGIS (Processing → Generate XYZ tiles (MBTiles)), or cut a PMTiles file from the free Protomaps world map: pmtiles extract https://build.protomaps.com/<date>.pmtiles city.pmtiles --bbox=<west,south,east,north>",
      "Vector tile files in the OpenMapTiles or Protomaps layout get a full street-map style; other layouts get a simple neutral style.",
      "Links must allow use from other sites (CORS), and PMTiles links must allow range requests. Respect each service's terms of use.",
    ],
  },
  {
    id: "osm-data",
    title: "Get data for any area",
    where: "Browse Data → Data for this area",
    intro: "Outside the installed region, Browse Data lists the same layers for the area on screen, from free online sources, and saves them in the project as editable layers.",
    steps: [
      "Move and zoom the map to the area you need, then open Browse Data.",
      "Under Data for this area, select Get for this view on a layer: buildings, roads and paths, railways, water bodies, waterways, land use and parks, shops and amenities, place names or administrative boundaries. They keep the installed layers' colours.",
      "Satellite imagery: Find scenes for this view searches Sentinel-2 scenes. Hillshade: use the Terrain basemap. Elevation: Get elevation for this view adds the Copernicus DEM (30 m) for the terrain tools. Population: opens the online WorldPop tools.",
      "For anything else, type an OpenStreetMap tag under Any OpenStreetMap tag, for example amenity=school, and select Get data.",
      "The features are imported like a file: style them, open the table, analyse them, or use them offline.",
    ],
    notes: [
      "Areas are limited by layer (for example about 12 km² for buildings) to keep downloads fair; zoom in for dense cities.",
      "The data comes from the public Overpass API, which is shared and sometimes busy: Solvor GIS retries and tries a second server.",
      "OpenStreetMap data is © OpenStreetMap contributors under the ODbL; keep the attribution when you share results.",
    ],
  },
  {
    id: "anywhere",
    title: "Work outside the installed region",
    where: "Anywhere on the map",
    intro: "The installed data covers one region. With a connection, the main tools also work everywhere else.",
    steps: [
      "Search: places and addresses anywhere come from an online search (marked “online”) when the installed index has no match.",
      "New projects: choose “New blank project” and search the place where you want to work.",
      "Click buildings, places and roads on the basemap to see what they are; right-click → What's here? names the nearest place, and What's nearby? lists named places within 500 m.",
      "Elevation, profiles and 3D use the online Terrain Tiles where no elevation model is installed; 3D buildings come from the basemap.",
      "Terrain tools (slope, aspect, hillshade, contours, watersheds): Terrain or Browse Data → Get elevation for this view adds the Copernicus DEM (30 m) for the view, up to 1° on each side.",
      "Population: the Population panel counts people in the view or in each area of a layer, and adds population maps (WorldPop, 100 m, 2015–2030).",
      "Data: Browse Data → Data for this area brings the same layers for the area on screen into the project.",
      "Directions, optimised stop order, drive-time areas (with population) and, in Analyze, drive-time areas, service areas and travel matrices use the public FOSSGIS Valhalla server (OpenStreetMap data) when a place is outside the installed roads.",
      "Offline packages of an area elsewhere include the basemap for that area, downloaded when the package is built.",
    ],
    notes: [
      "The FOSSGIS route server is free with fair use and has no availability guarantee; Solvor GIS sends at most one request per second, only when you ask for a route.",
      "Outside the installed roads, service areas are approximate polygons, not exact reachable roads; travel matrices take up to 50 × 50 places.",
      "WorldPop is free without an account up to 1,000 requests a day.",
      "Online lookups send what you search, where you click, your route stops and the areas you count to Photon (komoot), AWS (Terrain Tiles, Copernicus DEM), the Overpass API, FOSSGIS and WorldPop; nothing is sent in offline mode.",
    ],
  },
  {
    id: "add-files",
    title: "Import your files",
    where: "Add Data (Alt+6)",
    intro: "Bring your own vector and raster data into the project. Imported data is stored with the project, so you can edit it, analyse it and use it offline.",
    steps: [
      "Open Add Data and drop files on the drop area, or select Choose files.",
      "Check what was found: each layer or image with its feature count and coordinate system. Untick anything you do not want.",
      "For CSV or Excel, pick the longitude and latitude columns (or a WKT column). If the coordinate system is not detected, type it (for example EPSG:28992).",
      "Select Import. Each layer is added to the map; open its attribute table from the layer list.",
    ],
    notes: [
      "Formats: GeoJSON, GeoPackage, Shapefile (all parts, or a .zip), KML/KMZ, CSV, Excel, GeoParquet, FlatGeobuf, GeoTIFF/COG and JPEG2000.",
      "Rows that cannot be read are listed with the reason; the rest are imported.",
    ],
  },
  {
    id: "add-link",
    title: "Import data from a link",
    where: "Add Data → Or a web address",
    intro: "Import a file that is published on the web, such as an open-data GeoJSON or a Cloud-Optimized GeoTIFF.",
    steps: [
      "Copy the file's address (it should end in the file, for example …/parks.geojson or …/image.tif).",
      "Paste it in Add Data under “Or a web address” and select Read.",
      "Check the result as for files, then select Import. A copy is stored with the project.",
    ],
    notes: ["Cloud-Optimized GeoTIFFs are read in parts, so only the area you need is downloaded.", "Addresses on private networks are refused by the hosted service."],
  },
  {
    id: "services",
    title: "Connect a web service",
    where: "Add Data → Connect a service",
    intro: "Show data from a map or data service: live map images and tiles, or a downloaded copy of features.",
    steps: [
      "Open Add Data and go to Connect a service.",
      "Choose the type: WMS (map images), WFS or OGC API – Features (features), REST/JSON feed, STAC catalogue, raster tiles (XYZ), vector tiles (XYZ) or a PMTiles archive.",
      "Paste the service address and select Connect. For WMS, WFS and OGC API, pick the layer, feature type or collection.",
      "Select Add to map (WMS and tiles stay live and need a connection) or Download snapshot (WFS, OGC API, REST and STAC are copied into the project, can be edited and work offline).",
    ],
    notes: [
      "A new layer goes to the top of the layer list. To use a tile service as a background, add it as your own basemap instead (Layers → Basemap → Add).",
      "REST and STAC snapshots can be refreshed later from the layer's Details.",
      "Live layers are not printed yet.",
    ],
  },
  {
    id: "imagery",
    title: "Find satellite images",
    where: "Imagery (Alt+8)",
    intro: "Search public satellite catalogues (STAC) for scenes over the current map view, add them to the map and compare dates.",
    steps: [
      "Move the map to your area and open Imagery.",
      "Choose a STAC API and collection (for example Sentinel-2), set the dates and the highest cloud cover, then select Search.",
      "On a scene, select Add with the band or image you want; it is clipped to the view, stored with the project with its date, and the time slider can step through scenes.",
      "To use the results later without a network, select Save results for offline.",
    ],
    notes: ["Click a scene on the map to read its pixel values.", "Some catalogues (for example Copernicus Data Space) need a user account and cannot be downloaded without one."],
  },
  {
    id: "georef",
    title: "Place a scanned map (georeference)",
    where: "Imagery → Georeference",
    intro: "Put a scanned or photographed map without coordinates in its place on the map.",
    steps: [
      "Import the scan as an image (Add Data). It has no position yet.",
      "Open Georeference and choose the scan.",
      "Click a point on the scan, then click the same place on the map (or use Add a point by typing). Repeat for points spread over the scan: the affine model needs 3, polynomial 2 needs 6 and polynomial 3 needs 10.",
      "Select Fit and check each point's residual, then Preview, then Georeference. The result is a georeferenced GeoTIFF in the project.",
    ],
    notes: ["Points on a straight line cannot fit a model; spread them out."],
  },
  {
    id: "weather",
    title: "Add weather and climate data",
    where: "Imagery → Weather and climate",
    intro: "Bring weather station records or a forecast into the project and chart them over time.",
    steps: [
      "Station file: download a station file from NOAA GHCN-Daily (.csv, .dly or .gz), choose it, fill in the station id and, if the file has none, its longitude and latitude, then select Import.",
      "Station observations: enter a NOAA station id and dates to download observations directly.",
      "Forecast or reanalysis: move the map to the place and choose a product (Open-Meteo); the values at the map centre are added.",
    ],
    notes: ["Downloads need a connection; imported records stay with the project and work offline."],
  },
  {
    id: "terrain",
    title: "Use your own elevation data",
    where: "Terrain (Alt+9)",
    intro: "Profiles, slope, contours, watersheds and 3D use an elevation model (DEM). Bring your own for better detail or another area.",
    steps: [
      "Import a DEM as a GeoTIFF (Add Data). Each pixel should hold an elevation in metres.",
      "Open Terrain: the DEM appears under Elevation sources with its resolution and vertical reference.",
      "Choose it as the Profile source for elevation profiles and in 3D, or use it in Analyze for slope, aspect, hillshade, contours and flow tools.",
      "No DEM of your own? With a connection, Get elevation for this view (Terrain) adds the Copernicus DEM (30 m) for the area on screen.",
    ],
    notes: ["The installed data includes the Copernicus DEM (30 m) for the installed region; elsewhere the same model is downloaded for the view (up to 1° on each side)."],
  },
  {
    id: "packages",
    title: "Take a project offline",
    where: "Offline (Alt+7)",
    intro: "An offline package carries a project with its public data and your layers, so it opens in the desktop app with no network.",
    steps: [
      "Open Offline, choose the area and what to include, and select Estimate size.",
      "Select Build package. Share the package link, or save it as a .sgispack file.",
      "In the desktop app: on the start screen choose Import offline package, then paste the link or choose the .sgispack file. Downloads resume if they are interrupted.",
    ],
    notes: [
      "Include the basemap for this area: the on-screen online basemap is downloaded for the package area when the package is built (within the provider's limits) and opens offline with the project.",
      "Older .solvorpack files still open.",
    ],
  },
];

export function guideById(id: string | undefined): Guide | undefined {
  return GUIDES.find((g) => g.id === id);
}
