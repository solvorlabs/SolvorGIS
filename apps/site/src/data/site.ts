import release from "./release.json";

export const SITE = {
  name: "Solvor GIS",
  /** Other ways people write the name (structured data, so searches for them find this site). */
  alternateNames: ["SolvorGIS", "Solvor-GIS", "SGIS"],
  company: "Solvor",
  companyUrl: "https://solvor.co.in",
  url: "https://gis.solvor.co.in",
  app: "https://trygis.solvor.co.in",
  downloads: release.baseUrl,
  email: "contactus.solvor@gmail.com",
  github: "https://github.com/solvorlabs/SolvorGIS",
  /** Solvor's social profiles (@solvorlabs), shown in the footer and in structured data. */
  social: [
    { label: "Instagram", url: "https://www.instagram.com/solvorlabs/" },
    { label: "X (Twitter)", url: "https://x.com/solvorlabs" },
    { label: "LinkedIn", url: "https://www.linkedin.com/company/solvorlabs/" },
  ],
  twitter: "@solvorlabs",
  /** The newest release; each download row shows the version of its own file. */
  version: release.version,
  released: "2026-12-05",
};

/** Search and social previews: the default image and the phrases people search for. */
export const SEO = {
  image: "/og/solvor-gis.png",
  imageAlt: "Solvor GIS: a GIS that keeps working offline. Maps, editing, analysis, imagery, terrain, routing and print. Windows, Linux and web.",
  tagline: "Free, open-source GIS software that works offline",
  /** One sentence used where a page has no description of its own (feeds, structured data). */
  summary:
    "Solvor GIS is free, open-source (MIT) GIS software for Windows, Linux and the web: maps, data import and editing, spatial analysis, satellite imagery, terrain, routing, population and print, fully offline once a region is installed.",
};

/** The feature tour video (apps/video). The MP4 is published with the downloads, not in git. */
export const VIDEO = {
  title: "Solvor GIS feature tour",
  description: "A 5-minute tour of Solvor GIS, the free offline GIS: the map workspace, your own data, editing, spatial analysis, satellite imagery, terrain, directions and population, print, working anywhere and fully offline.",
  url: `${release.baseUrl}/media/solvor-gis-tour-0.2.0.mp4`,
  poster: "/video/tour-poster.webp",
  captions: "/video/tour.en.vtt",
  /** ISO 8601 duration and the date it was published. */
  duration: "PT4M51S",
  uploaded: "2026-12-03",
  chapters: [
    ["0:00", "Introduction"], ["0:10", "One workspace"], ["0:46", "Inspect, select and measure"], ["1:06", "Bring your data"],
    ["1:30", "Edit and query"], ["1:49", "Spatial analysis"], ["2:13", "Satellite imagery"], ["2:35", "Terrain and 3D"],
    ["2:48", "Places, routes and people"], ["3:10", "Style, print and share"], ["3:30", "Anywhere in the world"],
    ["4:05", "Works offline"], ["4:24", "Desktop and web"], ["4:39", "Get Solvor GIS"],
  ] as [string, string][],
};

export function videoSchema(): Record<string, unknown> {
  const toSeconds = (t: string) => t.split(":").reduce((s, x) => s * 60 + Number(x), 0);
  return {
    "@type": "VideoObject",
    name: VIDEO.title,
    description: VIDEO.description,
    thumbnailUrl: new URL(VIDEO.poster, SITE.url).toString(),
    uploadDate: VIDEO.uploaded,
    duration: VIDEO.duration,
    contentUrl: VIDEO.url,
    embedUrl: `${SITE.url}/#tour`,
    inLanguage: "en",
    publisher: { "@id": `${SITE.companyUrl}/#organization` },
    hasPart: VIDEO.chapters.map(([t, name], i) => ({
      "@type": "Clip", name, startOffset: toSeconds(t),
      endOffset: toSeconds(VIDEO.chapters[i + 1]?.[0] ?? "4:51"),
      url: `${SITE.url}/?t=${toSeconds(t)}#tour`,
    })),
  };
}

/** schema.org description of the application (home and download pages). Only facts: no ratings. */
export function appSchema(): Record<string, unknown> {
  const urls = [installer, deb, appimage].flatMap((f) => (f ? [f.url] : []));
  return {
    "@type": "SoftwareApplication",
    "@id": `${SITE.url}/#software`,
    name: SITE.name,
    alternateName: SITE.alternateNames,
    description: SEO.summary,
    url: `${SITE.url}/`,
    applicationCategory: "DesignApplication",
    applicationSubCategory: "Geographic information system (GIS)",
    operatingSystem: "Windows 11, Linux (Ubuntu 24.04 or later), web browser",
    softwareVersion: SITE.version,
    datePublished: SITE.released,
    isAccessibleForFree: true,
    offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
    license: "https://opensource.org/license/mit",
    downloadUrl: urls,
    installUrl: `${SITE.url}/download/`,
    screenshot: `${SITE.url}/screens/workspace.webp`,
    featureList: [
      "Offline maps and region packs", "Data import: Shapefile, GeoJSON, GeoPackage, KML, CSV, Excel, GeoTIFF, COG, JPEG2000, GeoParquet",
      "WMS, WFS, OGC API, REST and STAC services", "Vector editing with snapping, undo and validation", "Spatial analysis: buffer, overlay, joins, clustering, density",
      "Raster calculator, reclassify, weighted overlay, zonal statistics", "Satellite imagery search, cloud masks, spectral indices, change detection",
      "Terrain: slope, aspect, hillshade, contours, elevation profiles, 3D", "Hydrology: flow, watersheds and streams",
      "Place search, directions, drive-time areas, travel matrices", "Population estimates for any area", "Print layouts and PDF, SVG, PNG, GeoTIFF export",
      "Web app with the same projects",
    ],
    publisher: { "@id": `${SITE.companyUrl}/#organization` },
    sameAs: [SITE.github],
  };
}

/** Release dates by version (a platform can stay on an earlier release). */
export const RELEASED: Record<string, string> = { "0.3.0": "2026-12-05", "0.2.0": "2026-12-02", "0.1.0": "2026-11-27" };

export type ReleaseFile = (typeof release.files)[number];
export const files: ReleaseFile[] = release.files;
/** The newest file of a kind whose name ends with `ext`. */
export const file = (kind: string, ext: string) => files.find((f) => f.kind === kind && f.name.endsWith(ext));
export const installer = file("desktop", "_x64-setup.exe");
export const deb = file("desktop", ".deb");
export const appimage = file("desktop", ".AppImage");
/** Every release version on the page, newest first, each with its checksum list. */
export const versions: string[] = release.versions ?? [release.version];
export const packs = files.filter((f) => f.name.endsWith(".sgispack"));
export const toolPacks = files.filter((f) => f.name.endsWith(".sgistool"));

export function size(bytes: number): string {
  if (bytes >= 1 << 30) return `${(bytes / (1 << 30)).toFixed(1)} GB`;
  if (bytes >= 1 << 20) return `${Math.round(bytes / (1 << 20))} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export const NAV = [
  { href: "/#features", label: "Features" },
  { href: "/docs/", label: "Docs" },
  { href: "/try/", label: "Try online" },
  { href: "/changelog/", label: "Changelog" },
  { href: "/support/", label: "Support" },
];

export const DOCS = [
  { group: "Start", items: [
    { href: "/docs/", label: "Overview" },
    { href: "/docs/install/", label: "Install" },
    { href: "/docs/getting-started/", label: "Getting started" },
  ] },
  { group: "Guides", items: [
    { href: "/docs/offline/", label: "Working offline and region packs" },
    { href: "/docs/tutorials/", label: "Tutorials" },
    { href: "/docs/features/", label: "Features in detail" },
  ] },
  { group: "Reference", items: [
    { href: "/requirements/", label: "System requirements" },
    { href: "/faq/", label: "FAQ and troubleshooting" },
    { href: "/changelog/", label: "Changelog" },
  ] },
];
