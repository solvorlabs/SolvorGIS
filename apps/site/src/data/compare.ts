/**
 * Comparison pages (/compare/ and /compare/<slug>/). Statements about other products come from
 * their public documentation; keep them factual, neutral and dated (CHECKED), and say plainly
 * where the other product is the better choice. No prices, ratings or version numbers of other
 * products: those change and are easy to get wrong.
 */
export const CHECKED = "December 2026";

export interface Comparison {
  slug: string;
  /** The other product, as people search for it. */
  name: string;
  /** Short name used in table headings. */
  short: string;
  title: string;
  description: string;
  lede: string;
  /** [topic, Solvor GIS, the other product] */
  rows: [string, string, string][];
  solvorFits: string[];
  otherFits: string[];
  together: string;
  faqs: { q: string; a: string }[];
  trademark: string;
}

export const COMPARISONS: Comparison[] = [
  {
    slug: "qgis",
    name: "QGIS",
    short: "QGIS",
    title: "QGIS alternative for offline maps and analysis",
    description:
      "Solvor GIS and QGIS compared: both are free and open source. Solvor GIS ships offline maps, search, routing and population in signed region packs and has a matching web app; QGIS has the larger toolset and plugins.",
    lede:
      "Both are free and open source. QGIS is the established, general-purpose desktop GIS with a huge toolset and plugin ecosystem. Solvor GIS is younger and smaller, built so that a whole region (maps, search, routing, population, imagery and elevation) works with no connection, with the same projects in a browser.",
    rows: [
      ["Price and licence", "Free; MIT License", "Free; GNU GPL"],
      ["Desktop platforms", "Windows 11, Linux (Ubuntu 24.04 and later); no macOS build yet", "Windows, macOS, Linux"],
      ["Web app", "Included: the same workspace and project format in the browser", "Not part of the desktop app; QGIS Server and third-party tools publish projects to the web"],
      ["Offline basemap, search and routing", "Built in: a signed region pack installs the street, satellite and terrain basemaps, place and address search, routing and population for a city or country", "Works offline with data you prepare yourself; online basemaps, geocoding and routing usually come from plugins and web services"],
      ["Population", "WorldPop at 100 m, with age and sex groups for installed regions", "Load population data yourself"],
      ["Analysis", "About 40 analysis tools: overlay, joins, proximity, clustering, density, raster calculator, zonal statistics, terrain and water, drive-time areas", "Hundreds of Processing tools, GRASS integration and many more from plugins"],
      ["Satellite imagery", "Built-in search of public satellite imagery, cloud masks, indices and change over time", "Through plugins, for example the Semi-Automatic Classification Plugin"],
      ["Data formats", "Common vector and raster files (Shapefile, GeoJSON, GeoPackage, KML, CSV, Excel, GeoTIFF, COG, JPEG2000, GeoParquet) and OGC services", "Nearly every format GDAL supports, plus databases such as PostGIS"],
      ["Print", "Print layouts to PDF, SVG, PNG, JPEG and GeoTIFF", "Mature print layouts, atlases and reports"],
      ["Extending it", "No plugins or scripting yet", "Python (PyQGIS) and a large plugin repository"],
      ["Learning curve", "A smaller interface built around common tasks", "A large interface built for GIS professionals"],
    ],
    solvorFits: [
      "You work in the field, on a ship or behind a strict firewall, and need maps, search, routing and population with no connection at all.",
      "You want one install that brings a ready-made region, instead of collecting and preparing basemaps, address data and road networks yourself.",
      "Your team uses both desktops and browsers and wants the same project in both.",
      "You need the common GIS tasks and prefer a smaller interface to learn.",
    ],
    otherFits: [
      "You need a specialised tool, format or database that Solvor GIS does not have yet, or the depth of the Processing toolbox and GRASS.",
      "You automate work with Python or depend on a particular plugin.",
      "You are on macOS and want a desktop app.",
      "You build atlases, map series or complex cartography.",
    ],
    together:
      "The two work side by side. Solvor GIS opens the GeoPackage, Shapefile, GeoJSON and GeoTIFF files QGIS writes, and its exports open in QGIS, so you can prepare data in one and take it into the field in the other.",
    faqs: [
      { q: "Is Solvor GIS a replacement for QGIS?", a: "For many common tasks, yes, especially offline: maps, editing, analysis, imagery, terrain, search, routing, population and print. For specialised tools, Python scripting, plugins or macOS, QGIS is the better choice today, and the two can be used together on the same files." },
      { q: "Is Solvor GIS free like QGIS?", a: "Yes. Both are free to use, including for commercial work. Solvor GIS is under the MIT License and QGIS under the GNU GPL." },
      { q: "Can Solvor GIS open QGIS projects?", a: "Not .qgz project files. It opens the data files QGIS uses, such as GeoPackage, Shapefile, GeoJSON, KML and GeoTIFF." },
    ],
    trademark: "QGIS is a trademark of QGIS.ORG.",
  },
  {
    slug: "arcgis",
    name: "ArcGIS",
    short: "ArcGIS Pro",
    title: "Free ArcGIS alternative for Windows, Linux and the web",
    description:
      "Solvor GIS compared with ArcGIS Pro and ArcGIS Online: a free, open-source GIS with offline region packs, a web app and no licences or credits, next to Esri's full commercial platform.",
    lede:
      "ArcGIS Pro and ArcGIS Online are Esri's commercial platform, standard in many organisations, with a very broad toolset, enterprise features and paid licences. Solvor GIS is a free, open-source GIS for the common tasks that works fully offline and also runs in a browser, with no licences, sign-in or credits for the desktop app.",
    rows: [
      ["Price and licence", "Free, including commercial use; MIT License; no sign-in or credits for the desktop app", "Paid, licensed per user by Esri; some analysis is in extensions or higher licence levels; some online services use credits"],
      ["Desktop platforms", "Windows 11, Linux (Ubuntu 24.04 and later)", "ArcGIS Pro runs on Windows only"],
      ["Web app", "Included: the same workspace and projects in the browser; share read-only maps by link", "ArcGIS Online and ArcGIS Enterprise: a full web GIS with apps, dashboards and sharing"],
      ["Working offline", "Fully offline once a region pack is installed: basemaps, search, routing, population, imagery and elevation", "Works with local data; the licence must be taken offline in advance, and offline basemaps, geocoding and routing need prepared packages or data"],
      ["Routing and drive-time areas", "Built in, offline for installed regions and online anywhere", "Network Analyst with your own network data, or ArcGIS Online services that use credits"],
      ["Analysis", "About 40 analysis tools for overlay, joins, proximity, clustering, density, rasters, terrain, water and places", "Thousands of geoprocessing tools across many extensions"],
      ["Imagery", "Search of public satellite imagery, cloud masks, indices and change over time", "Extensive imagery and remote sensing tools, and the ArcGIS Living Atlas"],
      ["Data formats", "Shapefile, GeoJSON, GeoPackage, KML, CSV, Excel, GeoTIFF, COG, JPEG2000, GeoParquet, OGC services; not file geodatabases", "The file geodatabase and a very wide range of formats and databases"],
      ["Extending it", "No plugins or scripting yet", "ArcPy, ModelBuilder, the ArcGIS API for Python and SDKs"],
      ["Source code", "Open source on GitHub", "Closed source"],
    ],
    solvorFits: [
      "You need GIS without licence costs, sign-in or credits, for example in a school, a non-profit, a small firm or a project with many occasional users.",
      "You work offline for long periods and need maps, search, routing and population with no connection.",
      "You use Linux, or want the same tool on Windows, Linux and in the browser.",
      "You want open-source software whose data you control and whose code you can read.",
    ],
    otherFits: [
      "Your organisation runs ArcGIS Enterprise or ArcGIS Online, or exchanges file geodatabases and Esri services.",
      "You need the breadth of Esri's extensions: advanced network, 3D, imagery, utility networks, parcel fabrics.",
      "You automate work with ArcPy or ModelBuilder.",
      "You need vendor support contracts and Esri training.",
    ],
    together:
      "Many teams use both: Solvor GIS reads Shapefile, GeoPackage, KML and GeoTIFF exported from ArcGIS Pro, and its own exports open in ArcGIS. That lets people without an ArcGIS licence view, edit and analyse the same data, or take it offline.",
    faqs: [
      { q: "Is there a free alternative to ArcGIS?", a: "Yes. Solvor GIS and QGIS are both free and open source. Solvor GIS covers the common tasks (maps, editing, analysis, imagery, terrain, routing, population and print), works fully offline with region packs, and has a web app with the same projects." },
      { q: "Does Solvor GIS open ArcGIS files?", a: "It opens Shapefiles, GeoPackages, KML and GeoTIFFs exported from ArcGIS. It does not open file geodatabases (.gdb) or ArcGIS project files (.aprx) yet; export to GeoPackage or Shapefile first." },
      { q: "Does Solvor GIS need a licence or credits?", a: "No. The desktop app needs no account, licence or credits. The web app needs a free account." },
    ],
    trademark: "ArcGIS, ArcGIS Pro and ArcGIS Online are trademarks of Esri.",
  },
  {
    slug: "google-earth-pro",
    name: "Google Earth Pro",
    short: "Google Earth Pro",
    title: "Google Earth Pro alternative with offline maps and GIS tools",
    description:
      "Solvor GIS compared with Google Earth Pro: both are free. Google Earth Pro is the best way to look at the world's imagery; Solvor GIS adds offline maps, editing, analysis, routing, population and print layouts.",
    lede:
      "Both are free desktop apps. Google Earth Pro is a superb viewer for Google's imagery, 3D cities and historical photos, with placemarks, measurements and tours. Solvor GIS is a full GIS: it imports and edits data, runs analysis, routes and counts population, makes print layouts, and works without a connection.",
    rows: [
      ["Price and licence", "Free; open source (MIT)", "Free; closed source; Google's imagery is used under Google's terms"],
      ["Platforms", "Windows 11, Linux, and a web app", "Windows, macOS, Linux; Google Earth also runs in the browser"],
      ["Imagery", "Public satellite imagery (Sentinel-2 and others) with dates, cloud masks, band combinations and indices", "Google's high-resolution imagery, historical imagery and 3D buildings"],
      ["Working offline", "Fully offline once a region pack is installed", "Needs a connection; only a limited cache of places already viewed"],
      ["Your data", "Import and edit Shapefile, GeoJSON, GeoPackage, KML, CSV, Excel, GeoTIFF and more, with an attribute table", "KML and KMZ; Pro also imports Shapefiles, CSV and image overlays; placemarks, paths and polygons"],
      ["Analysis", "Overlay, joins, proximity, clustering, density, raster calculator, zonal statistics, terrain and water", "Measurement and elevation profiles; no geoprocessing"],
      ["Search and routing", "Place and address search, directions, best stop order and drive-time areas, offline for installed regions", "Search and driving directions, online"],
      ["Population", "WorldPop population for any area", "Not available"],
      ["Output", "Print layouts with legend and scale to PDF, SVG, PNG, JPEG and GeoTIFF", "Saved images and recorded tours"],
    ],
    solvorFits: [
      "You need to analyse or edit data, not just view it: buffers, overlays, counts, statistics, drive-time areas or population.",
      "You need maps and search with no connection.",
      "You make maps for reports with legends, scale bars and a layout.",
      "You want imagery you can process, with dates, cloud masks and indices.",
    ],
    otherFits: [
      "You want the sharpest imagery of a place and its history, or 3D views of cities.",
      "You make fly-through tours and presentations.",
      "You use macOS.",
    ],
    together:
      "KML moves both ways: open placemarks and paths from Google Earth Pro in Solvor GIS to analyse them, and export layers from Solvor GIS to KML to view them in Google Earth.",
    faqs: [
      { q: "Is Solvor GIS like Google Earth?", a: "Both show the world on a map, but Solvor GIS is a GIS: you can import, edit and analyse data, route, count population and print layouts, and it works offline. Google Earth Pro is mainly for viewing Google's imagery and 3D cities." },
      { q: "Can I open my Google Earth KML files?", a: "Yes. Solvor GIS imports KML and KMZ, and exports layers to KML." },
      { q: "Does Solvor GIS have Google's imagery?", a: "No. It uses public imagery such as Sentinel-2 and Copernicus data, which you can process, plus any imagery service or file you add." },
    ],
    trademark: "Google Earth is a trademark of Google LLC.",
  },
];

/** The short table on /compare/: one row per topic, columns in COMPARISONS order after Solvor GIS. */
export const OVERVIEW: { topic: string; solvor: string; others: Record<string, string> }[] = [
  { topic: "Price", solvor: "Free, open source (MIT)", others: { qgis: "Free, open source (GPL)", arcgis: "Paid licences per user", "google-earth-pro": "Free, closed source" } },
  { topic: "Desktop", solvor: "Windows, Linux", others: { qgis: "Windows, macOS, Linux", arcgis: "Windows (ArcGIS Pro)", "google-earth-pro": "Windows, macOS, Linux" } },
  { topic: "In the browser", solvor: "Yes, same projects", others: { qgis: "Through QGIS Server and other tools", arcgis: "ArcGIS Online, ArcGIS Enterprise", "google-earth-pro": "Google Earth on the web" } },
  { topic: "Offline maps, search and routing", solvor: "Built in with region packs", others: { qgis: "With data you prepare", arcgis: "With prepared packages and an offline licence", "google-earth-pro": "No" } },
  { topic: "Analysis", solvor: "About 40 tools", others: { qgis: "Hundreds of tools and plugins", arcgis: "Thousands of tools", "google-earth-pro": "Measurement only" } },
  { topic: "Scripting and plugins", solvor: "Not yet", others: { qgis: "Python, plugins", arcgis: "ArcPy, ModelBuilder, SDKs", "google-earth-pro": "KML only" } },
];
