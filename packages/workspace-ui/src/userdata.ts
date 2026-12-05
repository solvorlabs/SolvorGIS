/**
 * Workspace actions for user data: loading datasets, adding layers, and running edits through
 * one revision-checked path (the dataset revision drives map reloads, i.e. tile invalidation).
 */
import type { MapLayer } from "@solvor/contracts";
import type { DatasetRecord, EditOp, EditOutcome } from "./data";
import { errorText } from "./data";
import type { Workspace } from "./store";
import { HostError } from "./transport";

export async function loadDatasets(ws: Workspace): Promise<void> {
  const s = ws.getState();
  if (!s.transport.data || s.projectId === "public") return;
  try {
    const list = await s.transport.data.list(s.projectId);
    if (list.length === 0 && Object.keys(ws.getState().datasets).length === 0) return;
    ws.setState({ datasets: Object.fromEntries(list.map((d) => [d.id, d])) });
  } catch (e) {
    s.announce(`Could not load project layers: ${errorText(e)}`);
  }
}

export function upsertDataset(ws: Workspace, rec: DatasetRecord): void {
  ws.setState({ datasets: { ...ws.getState().datasets, [rec.id]: rec } });
}

export function newUserLayer(rec: DatasetRecord): MapLayer {
  return {
    kind: "layer",
    id: `lyr-${rec.id.slice(-10)}-${Math.random().toString(36).slice(2, 6)}`,
    name: rec.name,
    source: { userDatasetId: rec.id },
    visible: true,
    opacity: 1,
  };
}

/**
 * Save features fetched from an online service as a project layer, through the same upload and
 * import as a file, so they can be styled, edited and used offline.
 */
export async function importFeatures(
  ws: Workspace,
  fc: { type: "FeatureCollection"; features: unknown[] },
  name: string,
  fileName: string,
  extra?: Partial<MapLayer>,
): Promise<{ dataset: DatasetRecord; imported: number }> {
  return importFile(ws, new File([JSON.stringify(fc)], fileName, { type: "application/geo+json" }), name, extra);
}

/** Import a downloaded file (GeoJSON, GeoTIFF…) as a project layer and add it to the map. */
export async function importFile(
  ws: Workspace,
  file: File,
  name: string,
  extra?: Partial<MapLayer>,
  provenance?: Record<string, unknown>,
): Promise<{ dataset: DatasetRecord; imported: number }> {
  const s = ws.getState();
  const data = s.transport.data;
  if (!data) throw new Error("project layers are not available here");
  const probe = await data.upload([file]);
  const layer = probe.report.layers[0] ?? probe.report.rasters[0];
  if (!layer) throw new Error("the downloaded data could not be read");
  const r = await data.import(s.projectId, probe.uploadId, { key: layer.key, name, ...(provenance ? { provenance } : {}) });
  addUserLayer(ws, r.dataset, false, extra);
  return { dataset: r.dataset, imported: r.imported };
}

/** Add a dataset to the map (top of the tree) and register it. */
export function addUserLayer(ws: Workspace, rec: DatasetRecord, zoom = true, layer?: Partial<MapLayer>): void {
  upsertDataset(ws, rec);
  ws.getState().setTree((t) => [{ ...newUserLayer(rec), ...(layer ?? {}) }, ...t]);
  if (zoom && rec.bbox) ws.getState().mapApi?.fitBounds(rec.bbox);
  ws.getState().announce(`${rec.name} added to the map.`);
}

export function layersOfDataset(ws: Workspace, datasetId: string): MapLayer[] {
  const out: MapLayer[] = [];
  const walk = (ns: ReturnType<Workspace["getState"]>["doc"]["layerTree"]) => {
    for (const n of ns) {
      if (n.kind === "layer" && n.source.userDatasetId === datasetId) out.push(n);
      if (n.kind === "group") walk(n.children);
    }
  };
  walk(ws.getState().doc.layerTree);
  return out;
}

/** Apply an edit with the dataset's current revision; on a conflict, reload and report. */
export async function runEdit(ws: Workspace, datasetId: string, op: EditOp): Promise<EditOutcome | null> {
  const s = ws.getState();
  const rec = s.datasets[datasetId];
  if (!rec || !s.transport.data) return null;
  try {
    const out = await s.transport.data.edit(s.projectId, datasetId, { ...op, baseRevision: rec.revision });
    upsertDataset(ws, out.dataset);
    s.announce(`${out.label}.${out.invalid.length ? ` ${out.invalid.length} invalid geometr${out.invalid.length === 1 ? "y" : "ies"} flagged.` : ""}`);
    return out;
  } catch (e) {
    if (e instanceof HostError && e.code === "conflict") {
      const fresh = await s.transport.data.get(s.projectId, datasetId).catch(() => null);
      if (fresh) upsertDataset(ws, fresh);
    }
    const msg = errorText(e);
    s.announce(`Edit not applied: ${msg}`);
    if (s.editing?.datasetId === datasetId) ws.setState({ editing: { ...s.editing, message: msg } });
    throw e;
  }
}

export async function undoRedo(ws: Workspace, datasetId: string, which: "undo" | "redo"): Promise<EditOutcome | null> {
  const s = ws.getState();
  const rec = s.datasets[datasetId];
  if (!rec || !s.transport.data) return null;
  try {
    const out = await s.transport.data[which](s.projectId, datasetId, rec.revision);
    upsertDataset(ws, out.dataset);
    s.announce(`${out.label}.`);
    return out;
  } catch (e) {
    s.announce(errorText(e));
    return null;
  }
}

/** Load the exact geometry of a feature for the editor. */
export async function loadEditTarget(ws: Workspace, fid: number): Promise<void> {
  const s = ws.getState();
  const e = s.editing;
  if (!e || !s.transport.data) return;
  const page = await s.transport.data.table(s.projectId, e.datasetId, { fids: [fid], limit: 1, geometry: true });
  const row = page.rows[0];
  ws.setState({ editing: { ...e, fid, geometry: row?.geometry ?? null, message: null } });
}

export function isReadOnlyDataset(rec: DatasetRecord | undefined): boolean {
  return Boolean(rec?.source?.readOnly);
}
