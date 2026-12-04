// /sitemap.xml: every page of the site, with the date its source last changed in git (or the
// release date where git history is not available). Search engines read it via robots.txt.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { COMPARISONS } from "../data/compare";
import { SITE } from "../data/site";

const here = path.dirname(fileURLToPath(import.meta.url));
const sources = Object.keys(import.meta.glob("./**/*.{astro,md}")).filter((k) => !k.endsWith("/404.astro") && !k.includes("["));

function route(key: string): string {
  const p = key.replace(/^\.\//, "").replace(/\.(astro|md)$/, "").replace(/(^|\/)index$/, "");
  return p ? `/${p}/` : "/";
}

function lastmod(key: string): string {
  try {
    const out = execFileSync("git", ["log", "-1", "--format=%cs", "--", path.join(here, key)], { encoding: "utf8" }).trim();
    if (/^\d{4}-\d{2}-\d{2}$/.test(out)) return out;
  } catch {
    // No git (a copied build folder): fall back to the release date.
  }
  return SITE.released;
}

export function GET() {
  // Dynamic routes: one URL per entry, dated by the data file they are built from.
  const compare = COMPARISONS.map((c) => ({ loc: new URL(`/compare/${c.slug}/`, SITE.url).toString(), lastmod: lastmod("../data/compare.ts") }));
  const urls = sources
    .map((k) => ({ loc: new URL(route(k), SITE.url).toString(), lastmod: lastmod(k) }))
    .concat(compare)
    .sort((a, b) => a.loc.length - b.loc.length || a.loc.localeCompare(b.loc));
  const body = `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${urls.map((u) => `  <url><loc>${u.loc}</loc><lastmod>${u.lastmod}</lastmod></url>`).join("\n")}
</urlset>
`;
  return new Response(body, { headers: { "Content-Type": "application/xml; charset=utf-8" } });
}
