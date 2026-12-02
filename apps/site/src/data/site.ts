import release from "./release.json";

export const SITE = {
  name: "Solvor GIS",
  short: "SGIS",
  company: "Solvor",
  companyUrl: "https://solvor.co.in",
  url: "https://gis.solvor.co.in",
  app: "https://trygis.solvor.co.in",
  downloads: release.baseUrl,
  email: "contactus.solvor@gmail.com",
  github: "https://github.com/solvorlabs/SolvorGIS",
  /** The newest release; each download row shows the version of its own file. */
  version: release.version,
  released: "2026-12-02",
};

/** Release dates by version (a platform can stay on an earlier release). */
export const RELEASED: Record<string, string> = { "0.2.0": "2026-12-02", "0.1.0": "2026-11-27" };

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
