/** Project document helpers: templates, layer tree operations and bookmarks (pure functions). */
import type { Bookmark, CatalogDataset, DataSetCatalog, LayerGroup, LayerNode, MapLayer, ProjectDocument } from "@solvor/contracts";
import { PROJECT_SCHEMA_VERSION } from "@solvor/contracts/constants";

export const PLACEHOLDER_ID = "project_00000000000000000000000000";

let counter = 0;
export function localId(prefix: string): string {
  counter = (counter + 1) % 1_000_000;
  return `${prefix}-${Date.now().toString(36)}${counter.toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

function layerFor(d: CatalogDataset, overrides: Partial<MapLayer> = {}): MapLayer {
  return {
    kind: "layer",
    id: localId("layer"),
    name: d.title,
    source: { datasetLogicalId: d.logicalId, revisionId: d.revisionId },
    visible: true,
    opacity: 1,
    ...overrides,
  };
}

function baseDoc(catalog: DataSetCatalog, name: string): ProjectDocument {
  return {
    id: PLACEHOLDER_ID,
    schemaVersion: PROJECT_SCHEMA_VERSION as 4,
    name,
    createdAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    dataSet: { id: catalog.id, version: catalog.version },
    basemap: "street",
    coordinatePreferences: { display: "decimal_degrees", distanceUnits: "metric" },
    views: [{ id: "main", center: [catalog.region.center[0] ?? 0, catalog.region.center[1] ?? 0], zoom: catalog.region.zoom, bearing: 0, pitch: 0 }],
    layerTree: [],
    bookmarks: [],
  };
}

/** First-use example: a small Delft map and one task to try. */
export function exampleProject(catalog: DataSetCatalog): ProjectDocument {
  const doc = baseDoc(catalog, `${catalog.region.name.split(",")[0]} example`);
  const ds = (id: string) => catalog.datasets.find((d) => d.logicalId === id);
  const group = (name: string, children: LayerNode[], visible = true): LayerGroup => ({
    kind: "group", id: localId("group"), name, visible, expanded: true, children,
  });
  const pick = (ids: string[], o: Partial<MapLayer> = {}) =>
    ids.map((i) => ds(i)).filter((d): d is CatalogDataset => Boolean(d)).map((d) => layerFor(d, o));
  doc.layerTree = [
    group("Points of interest", pick(["osm.pois"])),
    group("Base data", [...pick(["osm.buildings"], { opacity: 0.85 }), ...pick(["osm.water"])]),
    group("Imagery", pick(["sentinel2.truecolour"], { visible: false }), true),
  ];
  doc.views = [{ id: "main", center: [4.3577, 52.0118], zoom: 16, bearing: 0, pitch: 0 }];
  doc.firstUseTask = "inspect-building";
  // Phase 7: a chart and dashboard over the buildings, an A4 layout of the view, and a split
  // view (off) that compares the street map with the satellite imagery.
  const leaves = doc.layerTree.flatMap((n) => (n.kind === "group" ? n.children : [n]));
  const buildings = leaves.find((n) => n.kind === "layer" && n.source.datasetLogicalId === "osm.buildings");
  const imagery = leaves.find((n) => n.kind === "layer" && n.source.datasetLogicalId === "sentinel2.truecolour");
  if (buildings) {
    doc.charts = [{ id: "chart-buildings", title: "Buildings by type", layerId: buildings.id, type: "bar", field: "class", valueOp: "count", limit: 10 }];
    doc.dashboards = [
      {
        id: "dash-overview",
        name: "Overview",
        widgets: [
          { id: "w-map", kind: "map", order: 0, narrowOrder: 1 },
          { id: "w-buildings", kind: "chart", chartId: "chart-buildings", order: 1, narrowOrder: 0 },
        ],
      },
    ];
  }
  doc.comparison = { enabled: false, linked: true, orientation: "auto", active: "left", right: { basemap: "satellite", layers: imagery ? [imagery.id] : [] } };
  doc.layouts = [
    {
      id: "layout-a4",
      name: `${doc.name} – A4`,
      page: { preset: "A4", orientation: "landscape", widthMm: 297, heightMm: 210 },
      map: { center: [4.3577, 52.0118], scale: 5000, bearing: 0, margins: [22, 10, 16, 10] },
      elements: [
        { id: "el-title", type: "title", anchor: "topLeft", xMm: 10, yMm: 6, wMm: 200, hMm: 12, text: doc.name, sizePt: 18 },
        { id: "el-legend", type: "legend", anchor: "topRight", xMm: 14, yMm: 26, wMm: 60, hMm: 60, sizePt: 8 },
        { id: "el-north", type: "northArrow", anchor: "topRight", xMm: 14, yMm: 90, wMm: 12, hMm: 18 },
        { id: "el-scale", type: "scaleBar", anchor: "bottomLeft", xMm: 14, yMm: 20, wMm: 60, hMm: 8, units: "metric" },
        { id: "el-attr", type: "attribution", anchor: "bottomLeft", xMm: 10, yMm: 4, wMm: 277, hMm: 8, sizePt: 7 },
      ],
    },
  ];
  return doc;
}

export function blankProject(catalog: DataSetCatalog, name = "Untitled map"): ProjectDocument {
  return baseDoc(catalog, name);
}

export function newLayer(d: CatalogDataset): MapLayer {
  return layerFor(d);
}

// ---------------------------------------------------------------------------
// Layer tree (order: index 0 is drawn on top)
// ---------------------------------------------------------------------------

export function walk(nodes: LayerNode[], fn: (n: LayerNode, parents: LayerGroup[]) => void, parents: LayerGroup[] = []): void {
  for (const n of nodes) {
    fn(n, parents);
    if (n.kind === "group") walk(n.children, fn, [...parents, n]);
  }
}

export function findNode(nodes: LayerNode[], id: string): LayerNode | undefined {
  let found: LayerNode | undefined;
  walk(nodes, (n) => {
    if (n.id === id) found = n;
  });
  return found;
}

export function parentOf(nodes: LayerNode[], id: string): LayerGroup | null {
  let parent: LayerGroup | null = null;
  walk(nodes, (n, parents) => {
    if (n.id === id) parent = parents.at(-1) ?? null;
  });
  return parent;
}

/** Layers in drawing order from bottom to top with their effective (ancestor-aware) visibility. */
export function drawOrder(nodes: LayerNode[]): Array<{ layer: MapLayer; visible: boolean }> {
  const out: Array<{ layer: MapLayer; visible: boolean }> = [];
  walk(nodes, (n, parents) => {
    if (n.kind === "layer") out.push({ layer: n, visible: n.visible && parents.every((p) => p.visible) });
  });
  return out.reverse();
}

function mapTree(nodes: LayerNode[], fn: (n: LayerNode) => LayerNode | null): LayerNode[] {
  const out: LayerNode[] = [];
  for (const n of nodes) {
    const m = fn(n);
    if (!m) continue;
    out.push(m.kind === "group" ? { ...m, children: mapTree(m.children, fn) } : m);
  }
  return out;
}

export function updateNode(nodes: LayerNode[], id: string, patch: Partial<MapLayer> | Partial<LayerGroup>): LayerNode[] {
  return mapTree(nodes, (n) => (n.id === id ? ({ ...n, ...patch } as LayerNode) : n));
}

export function removeNode(nodes: LayerNode[], id: string): LayerNode[] {
  return mapTree(nodes, (n) => (n.id === id ? null : n));
}

function siblingsOf(nodes: LayerNode[], id: string): LayerNode[] | null {
  if (nodes.some((n) => n.id === id)) return nodes;
  for (const n of nodes) {
    if (n.kind === "group") {
      const s = siblingsOf(n.children, id);
      if (s) return s;
    }
  }
  return null;
}

/** Move a node up (towards the top of the drawing order) or down within its group. */
export function moveNode(nodes: LayerNode[], id: string, delta: -1 | 1): LayerNode[] {
  const copy = structuredClone(nodes) as LayerNode[];
  const sib = siblingsOf(copy, id);
  if (!sib) return nodes;
  const i = sib.findIndex((n) => n.id === id);
  const j = i + delta;
  if (j < 0 || j >= sib.length) return nodes;
  [sib[i], sib[j]] = [sib[j] as LayerNode, sib[i] as LayerNode];
  return copy;
}

/** Move `id` to a new parent (`null` = top level) at `index` (default: top of that group). */
export function reparentNode(nodes: LayerNode[], id: string, parentId: string | null, index = 0): LayerNode[] {
  const node = findNode(nodes, id);
  if (!node || id === parentId) return nodes;
  if (node.kind === "group" && parentId && findNode(node.children, parentId)) return nodes; // no cycles
  const without = removeNode(nodes, id);
  if (parentId === null) {
    const copy = [...without];
    copy.splice(Math.min(index, copy.length), 0, node);
    return copy;
  }
  return mapTree(without, (n) => {
    if (n.id !== parentId || n.kind !== "group") return n;
    const children = [...n.children];
    children.splice(Math.min(index, children.length), 0, node);
    return { ...n, children };
  });
}

/** Copy a layer or group (with new ids) and place the copy just above the original. */
export function duplicateNode(nodes: LayerNode[], id: string): { tree: LayerNode[]; copyId: string | null } {
  const node = findNode(nodes, id);
  if (!node) return { tree: nodes, copyId: null };
  const fresh = (n: LayerNode): LayerNode =>
    n.kind === "group" ? { ...structuredClone(n), id: localId("group"), children: n.children.map(fresh) } : { ...structuredClone(n), id: localId("layer") };
  const copy = { ...fresh(node), name: `${node.name} (copy)` } as LayerNode;
  const parent = parentOf(nodes, id);
  const siblings = parent ? parent.children : nodes;
  const index = siblings.findIndex((n) => n.id === id);
  const withCopy = parent === null ? [...nodes.slice(0, index), copy, ...nodes.slice(index)] : mapTree(nodes, (n) => (n.id === parent.id && n.kind === "group" ? { ...n, children: [...n.children.slice(0, index), copy, ...n.children.slice(index)] } : n));
  return { tree: withCopy, copyId: copy.id };
}

/** Move a node to the top or the bottom of its group. */
export function moveToEnd(nodes: LayerNode[], id: string, end: "top" | "bottom"): LayerNode[] {
  const parent = parentOf(nodes, id);
  const siblings = parent ? parent.children : nodes;
  return reparentNode(nodes, id, parent?.id ?? null, end === "top" ? 0 : siblings.length);
}

export function addGroup(nodes: LayerNode[], name: string): LayerNode[] {
  return [{ kind: "group", id: localId("group"), name, visible: true, expanded: true, children: [] }, ...nodes];
}

export function countLayers(nodes: LayerNode[]): number {
  let n = 0;
  walk(nodes, (x) => {
    if (x.kind === "layer") n++;
  });
  return n;
}

export function addBookmark(doc: ProjectDocument, name: string): ProjectDocument {
  const v = doc.views[0];
  if (!v) return doc;
  const bm: Bookmark = { id: localId("bm"), name, center: [v.center[0] ?? 0, v.center[1] ?? 0], zoom: v.zoom, bearing: v.bearing ?? 0, pitch: v.pitch ?? 0 };
  return { ...doc, bookmarks: [...doc.bookmarks, bm] };
}
