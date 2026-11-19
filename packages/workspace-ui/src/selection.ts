// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="./geojson.d.ts" />
/**
 * Selection: rendered features give an immediate *preselection*; the exact, indexed engine
 * query then decides the result for intersection, containment and proximity.
 */
import type { FeatureQuery } from "@solvor/contracts";
import type { Selection, Workspace } from "./store";

type Geometry = FeatureQuery["geometry"];

export function queryableDatasets(ws: Workspace): string[] {
  const s = ws.getState();
  const visible = new Set<string>();
  for (const info of s.styleLayers) {
    const publicOk = info.kind === "public" && s.catalog.datasets.find((d) => d.logicalId === info.datasetLogicalId)?.features;
    const userOk = info.kind === "user" && info.userDatasetId && s.datasets[info.userDatasetId]?.kind === "vector";
    if (info.queryableIds.length && (publicOk || userOk)) visible.add(info.datasetLogicalId);
  }
  return [...visible];
}

export async function runSelection(
  ws: Workspace,
  geometry: Geometry,
  method: Selection["method"],
  preselection: Record<string, number[]> = {},
): Promise<void> {
  const s = ws.getState();
  const datasets = queryableDatasets(ws).filter((d) => s.styleLayers.some((l) => l.datasetLogicalId === d && isLayerVisible(ws, l.layerId)));
  const predicate: FeatureQuery["predicate"] = method === "proximity" ? "dwithin" : s.predicate;
  ws.setState({ selection: { byDataset: preselection, method, predicate, truncated: false, pending: true }, popup: null });
  if (!datasets.length) {
    ws.setState({ selection: null });
    s.announce("No visible layers can be selected. Turn on a vector layer first.");
    return;
  }
  try {
    const results = await Promise.all(
      datasets.map(async (d) => {
        if (d.startsWith("user:") && s.transport.data) {
          // User datasets: the same exact predicates, evaluated by the user-data store.
          const id = d.slice(5);
          const r = await s.transport.data.select(s.projectId, id, {
            spatial: { geometry: geometry as GeoJSON.Geometry, predicate, ...(predicate === "dwithin" ? { distanceM: s.proximityM } : {}) },
            limit: 5000,
          });
          return { datasetLogicalId: d, ids: r.ids, truncated: r.truncated };
        }
        return s.transport.queryFeatures({
          datasetLogicalId: d,
          geometry,
          predicate,
          ...(predicate === "dwithin" ? { distanceM: s.proximityM } : {}),
          limit: 5000,
        });
      }),
    );
    const byDataset: Record<string, number[]> = {};
    let truncated = false;
    let total = 0;
    for (const r of results) {
      if (r.ids.length) byDataset[r.datasetLogicalId] = r.ids;
      truncated ||= r.truncated;
      total += r.ids.length;
    }
    ws.setState({ selection: { byDataset, method, predicate, truncated, pending: false }, panel: total ? "inspect" : ws.getState().panel });
    s.announce(`${total} feature${total === 1 ? "" : "s"} selected${truncated ? " (limit reached)" : ""}.`);
  } catch (e) {
    ws.setState({ selection: null });
    s.announce(`Selection failed: ${e instanceof Error ? e.message : String(e)}`);
  }
}

export function isLayerVisible(ws: Workspace, layerId: string): boolean {
  const s = ws.getState();
  let visible = false;
  const visit = (nodes: typeof s.doc.layerTree, parentVisible: boolean) => {
    for (const n of nodes) {
      if (n.kind === "group") visit(n.children, parentVisible && n.visible);
      else if (n.id === layerId) visible = parentVisible && n.visible;
    }
  };
  visit(s.doc.layerTree, true);
  return visible;
}

export function selectionCount(sel: Selection | null): number {
  return sel ? Object.values(sel.byDataset).reduce((n, ids) => n + ids.length, 0) : 0;
}

/** Approximate geodesic circle for proximity feedback (64 segments). */
export function circlePolygon([lon, lat]: [number, number], radiusM: number): Geometry {
  const pts: number[][] = [];
  const dLat = radiusM / 110_574;
  const dLon = radiusM / (111_320 * Math.cos((lat * Math.PI) / 180));
  for (let i = 0; i <= 64; i++) {
    const a = (i / 64) * 2 * Math.PI;
    pts.push([lon + dLon * Math.cos(a), lat + dLat * Math.sin(a)]);
  }
  return { type: "Polygon", coordinates: [pts] };
}
