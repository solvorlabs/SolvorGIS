/** What the style editor, charts and legends need to know about a vector layer of the project. */
import type { MapLayer } from "@solvor/contracts";
import type { CartoSource } from "./data";
import { drawOrder, findNode } from "./project";
import type { WorkspaceState } from "./store";
import { colorFor, datasetOf } from "./style";

export interface LayerField {
  name: string;
  numeric: boolean;
}

export interface VectorLayerInfo {
  layer: MapLayer;
  name: string;
  source: CartoSource;
  fields: LayerField[];
  /** point | line | polygon | any */
  geometry: string;
  /** Colour of a single-symbol rendering (the layer's colour or its default). */
  fallback: string;
  featureCount: number | null;
}

export function vectorLayerInfo(s: Pick<WorkspaceState, "doc" | "catalog" | "datasets">, layerId: string): VectorLayerInfo | null {
  const n = findNode(s.doc.layerTree, layerId);
  if (!n || n.kind !== "layer") return null;
  const src = n.source;
  if (src.userDatasetId) {
    const rec = s.datasets[src.userDatasetId];
    if (!rec || rec.kind !== "vector") return null;
    const g = rec.geometryType.replace("Multi", "").toLowerCase();
    return {
      layer: n,
      name: n.name,
      source: { kind: "dataset", id: rec.id },
      fields: rec.fields.map((f) => ({ name: f.name, numeric: f.type === "integer" || f.type === "real" })),
      geometry: g === "linestring" ? "line" : g === "polygon" || g === "point" ? g : "any",
      fallback: n.style?.color ?? colorFor(n.id),
      featureCount: rec.featureCount,
    };
  }
  if (src.datasetLogicalId) {
    const d = datasetOf(s.catalog, src.datasetLogicalId);
    if (!d || d.kind !== "vector" || !d.features) return null;
    return {
      layer: n,
      name: n.name,
      source: { kind: "public", logicalId: d.logicalId },
      fields: (d.attributes ?? []).map((a) => ({ name: a.name, numeric: a.type !== "string" })),
      geometry: d.geometryType ?? "any",
      fallback: n.style?.color ?? d.defaultStyle?.color ?? "#3388cc",
      featureCount: d.featureCount ?? null,
    };
  }
  return null;
}

/** Vector layers that summaries and charts can read, top layer first. */
export function chartableLayers(s: Pick<WorkspaceState, "doc" | "catalog" | "datasets">): VectorLayerInfo[] {
  return drawOrder(s.doc.layerTree)
    .reverse()
    .map(({ layer }) => vectorLayerInfo(s, layer.id))
    .filter((x): x is VectorLayerInfo => !!x);
}
