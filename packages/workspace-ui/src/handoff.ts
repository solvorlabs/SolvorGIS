/**
 * Publish and download handoffs (Phase 7): the legend of the visible layers, the attribution of
 * their sources, and a portable style document. The legend comes from `legendEntries`, the same
 * function the map styles and the print scene (Rust mirror) use, so every output agrees.
 */
import type { DataSetCatalog, ProjectDocument } from "@solvor/contracts";
import { choiceFor, isBuiltInKind } from "./basemaps";

/** Attribution HTML from a provider as plain text. */
const plainText = (html: string) => html.replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim();
import { type LegendEntry, legendEntries } from "./cartography";
import type { DatasetRecord } from "./data";
import { drawOrder } from "./project";
import { colorFor, datasetOf } from "./style";

export interface LegendGroup {
  layerId: string;
  name: string;
  entries: LegendEntry[];
}

interface Ctx {
  doc: ProjectDocument;
  catalog: DataSetCatalog;
  datasets: Record<string, DatasetRecord>;
}

function geometryOf(c: Ctx, layer: ReturnType<typeof drawOrder>[number]["layer"]): string | null {
  const src = layer.source;
  if (src.userDatasetId) {
    const rec = c.datasets[src.userDatasetId];
    if (!rec || rec.kind !== "vector") return null;
    const g = rec.geometryType.replace("Multi", "").toLowerCase();
    return g === "linestring" ? "line" : g === "polygon" || g === "point" ? g : "polygon";
  }
  if (src.datasetLogicalId) {
    const d = datasetOf(c.catalog, src.datasetLogicalId);
    return d?.kind === "vector" ? (d.geometryType ?? "polygon") : null;
  }
  return null;
}

/** Legend groups of the visible vector layers, top layer first (as on the map). */
export function projectLegend(c: Ctx): LegendGroup[] {
  const out: LegendGroup[] = [];
  for (const { layer, visible } of [...drawOrder(c.doc.layerTree)].reverse()) {
    if (!visible) continue;
    const g = geometryOf(c, layer);
    if (!g) continue;
    const d = layer.source.datasetLogicalId ? datasetOf(c.catalog, layer.source.datasetLogicalId) : undefined;
    const st = { ...(d?.defaultStyle ?? {}), ...(layer.style ?? {}) };
    const fallback = st.color ?? (layer.source.userDatasetId ? colorFor(layer.id) : "#3388cc");
    out.push({ layerId: layer.id, name: layer.name, entries: legendEntries(st.renderer, layer.name, g, fallback) });
  }
  return out;
}

/** Attribution of the basemap and of every visible layer's source. */
export function projectAttribution(c: Ctx): string[] {
  const set = new Set<string>();
  const src = (k: string) => (c.catalog.sources as Record<string, { attribution?: string }>)[k]?.attribution;
  const osm = src("osm") ?? "© OpenStreetMap contributors";
  const imagery = src("imagery");
  const hillshade = src("hillshade");
  if (c.doc.basemap === "satellite" && imagery) set.add(imagery);
  if (c.doc.basemap === "terrain" && hillshade) set.add(hillshade);
  if (isBuiltInKind(c.doc.basemap)) set.add(osm);
  // The online or custom basemap shown on screen (print uses the installed data above).
  if (isBuiltInKind(c.doc.basemap)) set.add(plainText(choiceFor(c.doc, c.doc.basemap).provider.attribution));
  else if (c.doc.basemap.startsWith("custom:")) {
    const cb = c.doc.basemaps?.custom?.find((x) => `custom:${x.id}` === c.doc.basemap);
    if (cb?.attribution) set.add(cb.attribution);
  }
  for (const { layer, visible } of drawOrder(c.doc.layerTree)) {
    if (!visible) continue;
    const s = layer.source;
    if (s.datasetLogicalId) {
      const d = datasetOf(c.catalog, s.datasetLogicalId);
      if (d?.attribution) set.add(d.attribution);
    } else if (s.userDatasetId) {
      const a = (c.datasets[s.userDatasetId]?.source as { attribution?: string } | null | undefined)?.attribution;
      if (a) set.add(a);
    } else if (s.service?.attribution) {
      set.add(s.service.attribution);
    }
  }
  return [...set];
}

/** A portable description of the project's cartography: styles, labels, legend, attribution. */
export function styleDocument(c: Ctx): Record<string, unknown> {
  return {
    format: "solvor-style",
    version: 1,
    project: c.doc.name,
    basemap: c.doc.basemap,
    layers: drawOrder(c.doc.layerTree)
      .reverse()
      .map(({ layer, visible }) => ({
        id: layer.id,
        name: layer.name,
        visible,
        opacity: layer.opacity,
        source: layer.source.datasetLogicalId ? { public: layer.source.datasetLogicalId } : layer.source.userDatasetId ? { dataset: c.datasets[layer.source.userDatasetId]?.name ?? layer.source.userDatasetId } : { service: layer.source.service?.url ?? null },
        style: layer.style ?? null,
      })),
    legend: projectLegend(c).map((g) => ({ layer: g.name, entries: g.entries })),
    attribution: projectAttribution(c),
  };
}

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** The legend as a standalone SVG (for documents and slides). */
export function legendSvg(title: string, groups: LegendGroup[], attribution: string[]): string {
  const rows: string[] = [];
  let y = 28;
  const W = 280;
  rows.push(`<text x="12" y="20" font-size="14" font-weight="bold">${esc(title)}</text>`);
  for (const g of groups) {
    y += 8;
    rows.push(`<text x="12" y="${y + 10}" font-size="12" font-weight="bold">${esc(g.name)}</text>`);
    y += 16;
    g.entries.forEach((e, i) => {
      const yy = y + i * 18;
      const ramp = e.ramp;
      if (e.swatch === "ramp" && ramp) {
        const id = `r${g.layerId}${i}`.replace(/[^a-zA-Z0-9]/g, "");
        rows.push(`<defs><linearGradient id="${id}">${ramp.map((c, k) => `<stop offset="${(k / Math.max(1, ramp.length - 1)) * 100}%" stop-color="${c}"/>`).join("")}</linearGradient></defs>`);
        rows.push(`<rect x="12" y="${yy}" width="40" height="12" fill="url(#${id})"/>`);
      } else if (e.swatch === "line") {
        rows.push(`<rect x="12" y="${yy + 5}" width="20" height="3" fill="${e.color}"/>`);
      } else if (e.swatch === "point") {
        rows.push(`<circle cx="18" cy="${yy + 6}" r="5" fill="${e.color}" stroke="#333" stroke-width="0.5"/>`);
      } else {
        rows.push(`<rect x="12" y="${yy}" width="20" height="12" fill="${e.color}" stroke="${e.outline ?? "#555"}" stroke-width="0.6"/>`);
      }
      rows.push(`<text x="${e.swatch === "ramp" ? 60 : 40}" y="${yy + 10}" font-size="11">${esc(e.label)}</text>`);
    });
    y += g.entries.length * 18;
  }
  y += 10;
  for (const a of attribution) {
    rows.push(`<text x="12" y="${y}" font-size="9" fill="#555">${esc(a)}</text>`);
    y += 12;
  }
  const H = y + 6;
  return `<?xml version="1.0" encoding="UTF-8"?>\n<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" font-family="Noto Sans, Arial, sans-serif"><rect width="100%" height="100%" fill="#ffffff"/>${rows.join("")}</svg>\n`;
}
