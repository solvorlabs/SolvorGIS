/**
 * Label fonts for merged styles. (Kept apart from maplibre.ts so style compilation does not load
 * the renderer.)
 */
import { hostedAssetRoute, loadHostedAsset } from "./mapAssetBatch";
/**
 * Fonts for map labels come from two places: the installed data set (the project's own labels)
 * and an online basemap's font server (its labels). A style that merges both points its
 * `glyphs` at `sgisfont://<id>/{fontstack}/{range}.pbf`; the handler tries the installed font
 * first when it has it, then the provider, and falls back to the installed regular font.
 */
interface GlyphRoute {
  local: string;
  remote?: string;
  hosted?: { prefix: string; endpoint: string };
}
const routes = new Map<string, GlyphRoute>();
const LOCAL_FONTS = new Set(["Noto Sans Regular", "Noto Sans Medium"]);

/** Register a font route and return the `glyphs` template that uses it. */
export function glyphsTemplate(local: string, remote: string | undefined): string {
  const hosted = remote ? undefined : hostedAssetRoute(local);
  if (!remote && !hosted) return local;
  const id = String(Math.abs(hash(`${local}|${remote}`)));
  routes.set(id, { local, remote, hosted });
  return `sgisfont://${id}/{fontstack}/{range}.pbf`;
}

function hash(s: string): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (Math.imul(31, h) + s.charCodeAt(i)) | 0;
  return h;
}

export async function glyphRequest(url: string, signal: AbortSignal): Promise<ArrayBuffer> {
  const m = /^sgisfont:\/\/([^/]+)\/([^/]+)\/(\d+-\d+)\.pbf$/.exec(url);
  const route = m ? routes.get(m[1] as string) : undefined;
  if (!m || !route) throw new Error(`unknown font request ${url}`);
  const stack = decodeURIComponent(m[2] as string);
  const range = m[3] as string;
  const first = stack.split(",")[0]?.trim() ?? stack;
  const fill = (tpl: string, font: string) => tpl.replace("{fontstack}", encodeURIComponent(font)).replace("{range}", range);
  if (route.hosted) {
    const url = fill(route.local, stack);
    return loadHostedAsset(route.hosted.endpoint, url, decodeURIComponent(url.slice(route.hosted.prefix.length)), signal);
  }
  const order: string[] = [];
  if (LOCAL_FONTS.has(first)) order.push(fill(route.local, first));
  if (route.remote) order.push(fill(route.remote, stack));
  order.push(fill(route.local, "Noto Sans Regular"));
  let last: unknown = null;
  for (const u of order) {
    try {
      const r = await fetch(u, { signal });
      if (r.ok) return await r.arrayBuffer();
      last = new Error(`HTTP ${r.status}`);
    } catch (e) {
      if (signal.aborted) throw e;
      last = e;
    }
  }
  throw last instanceof Error ? last : new Error("font not available");
}

