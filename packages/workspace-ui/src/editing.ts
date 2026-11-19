// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="./geojson.d.ts" />
/**
 * Map editing interactions for user datasets: vertex dragging, moving a feature, snapping to
 * nearby vertices/edges of rendered features, and the editing overlay (shape + vertices).
 * Drawing new features and split lines reuse MapView's click-to-sketch machinery; this module
 * owns the drag-based tools. Every change is committed through `runEdit` (revision-checked).
 */
import type { Map as MlMap, MapMouseEvent } from "maplibre-gl";
import type { LngLat } from "./geo";
import type { Workspace } from "./store";
import { loadEditTarget, runEdit } from "./userdata";

const SNAP_PX = 10;

type Pos = number[];

/** All coordinate arrays (rings/lines) of a geometry, with a setter path for each vertex. */
function rings(g: GeoJSON.Geometry): Pos[][] {
  switch (g.type) {
    case "Point":
      return [[g.coordinates]];
    case "MultiPoint":
    case "LineString":
      return [g.coordinates];
    case "MultiLineString":
    case "Polygon":
      return g.coordinates;
    case "MultiPolygon":
      return g.coordinates.flat();
    default:
      return [];
  }
}

export function vertices(g: GeoJSON.Geometry | null): LngLat[] {
  if (!g) return [];
  const out: LngLat[] = [];
  for (const r of rings(g)) {
    const closed = r.length > 3 && r[0]?.[0] === r.at(-1)?.[0] && r[0]?.[1] === r.at(-1)?.[1];
    for (let i = 0; i < r.length - (closed ? 1 : 0); i++) out.push([r[i]?.[0] ?? 0, r[i]?.[1] ?? 0]);
  }
  return out;
}

/** Return a copy of `g` with vertex number `k` (in `vertices()` order) moved to `p`. */
export function moveVertex(g: GeoJSON.Geometry, k: number, p: LngLat): GeoJSON.Geometry {
  const copy = structuredClone(g);
  let n = 0;
  for (const r of rings(copy)) {
    const closed = r.length > 3 && r[0]?.[0] === r.at(-1)?.[0] && r[0]?.[1] === r.at(-1)?.[1];
    const len = r.length - (closed ? 1 : 0);
    if (k < n + len) {
      const i = k - n;
      r[i] = [p[0], p[1]];
      if (closed && i === 0) r[r.length - 1] = [p[0], p[1]];
      return copy;
    }
    n += len;
  }
  return copy;
}

export function translateGeometry(g: GeoJSON.Geometry, dx: number, dy: number): GeoJSON.Geometry {
  const copy = structuredClone(g);
  for (const r of rings(copy)) for (const c of r) {
    c[0] = (c[0] ?? 0) + dx;
    c[1] = (c[1] ?? 0) + dy;
  }
  return copy;
}

function nearestOnSegment(px: number, py: number, ax: number, ay: number, bx: number, by: number): [number, number, number] {
  const dx = bx - ax;
  const dy = by - ay;
  const len2 = dx * dx + dy * dy;
  const t = len2 === 0 ? 0 : Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / len2));
  const x = ax + t * dx;
  const y = ay + t * dy;
  return [x, y, Math.hypot(px - x, py - y)];
}

/** Snap a screen point to the nearest vertex (preferred) or edge of rendered features. */
export function snap(map: MlMap, ws: Workspace, x: number, y: number, extra: GeoJSON.Geometry[] = []): { lngLat: LngLat; kind: "vertex" | "edge" } | null {
  const layers = ws.getState().styleLayers.flatMap((l) => l.queryableIds).filter((id) => map.getLayer(id));
  const feats = layers.length ? map.queryRenderedFeatures([[x - SNAP_PX, y - SNAP_PX], [x + SNAP_PX, y + SNAP_PX]], { layers }) : [];
  const geoms = [...feats.map((f) => f.geometry), ...extra];
  let best: { lngLat: LngLat; kind: "vertex" | "edge"; d: number } | null = null;
  for (const g of geoms) {
    for (const r of rings(g)) {
      const pts = r.map((c) => map.project([c[0] ?? 0, c[1] ?? 0]));
      pts.forEach((p, i) => {
        const d = Math.hypot(p.x - x, p.y - y);
        if (d <= SNAP_PX && (!best || best.kind === "edge" || d < best.d)) {
          const c = r[i] ?? [0, 0];
          best = { lngLat: [c[0] ?? 0, c[1] ?? 0], kind: "vertex", d };
        }
      });
      if (best && (best as { kind: string }).kind === "vertex") continue;
      for (let i = 1; i < pts.length; i++) {
        const a = pts[i - 1];
        const b = pts[i];
        if (!a || !b) continue;
        const [sx, sy, d] = nearestOnSegment(x, y, a.x, a.y, b.x, b.y);
        if (d <= SNAP_PX && (!best || (best.kind === "edge" && d < best.d))) {
          const ll = map.unproject([sx, sy]);
          best = { lngLat: [ll.lng, ll.lat], kind: "edge", d };
        }
      }
    }
  }
  if (!best) return null;
  const b: { lngLat: LngLat; kind: "vertex" | "edge" } = best;
  return { lngLat: b.lngLat, kind: b.kind };
}

/** Where a click lands, snapped when snapping is on. */
export function snappedPoint(map: MlMap, ws: Workspace, e: MapMouseEvent): LngLat {
  const ed = ws.getState().editing;
  if (ed?.snapping) {
    const s = snap(map, ws, e.point.x, e.point.y);
    if (s) return s.lngLat;
  }
  return [e.lngLat.lng, e.lngLat.lat];
}

export function setOverlay(map: MlMap, shape: GeoJSON.Geometry | null, showVertices: boolean, snapAt: LngLat | null = null): void {
  const src = map.getSource("edit") as { setData?: (d: unknown) => void } | undefined;
  if (!src?.setData) return;
  const features: GeoJSON.Feature[] = [];
  if (shape) {
    features.push({ type: "Feature", properties: { role: "shape" }, geometry: shape });
    if (showVertices) for (const v of vertices(shape)) features.push({ type: "Feature", properties: { role: "vertex" }, geometry: { type: "Point", coordinates: v } });
  }
  if (snapAt) features.push({ type: "Feature", properties: { role: "snap" }, geometry: { type: "Point", coordinates: snapAt } });
  src.setData({ type: "FeatureCollection", features });
}

/** Attach the drag-based editing tools; returns a cleanup function. */
export function attachEditing(map: MlMap, ws: Workspace): () => void {
  let drag: { kind: "vertex"; index: number } | { kind: "move"; start: LngLat } | null = null;
  let temp: GeoJSON.Geometry | null = null;

  const onDown = (e: MapMouseEvent) => {
    const s = ws.getState();
    const ed = s.editing;
    if (!ed?.geometry || ed.fid === null) return;
    if (s.mode === "edit-vertex") {
      const vs = vertices(ed.geometry);
      let hit = -1;
      let bestD = 9;
      vs.forEach((v, i) => {
        const p = map.project(v);
        const d = Math.hypot(p.x - e.point.x, p.y - e.point.y);
        if (d < bestD) {
          bestD = d;
          hit = i;
        }
      });
      if (hit >= 0) {
        e.preventDefault();
        map.dragPan.disable();
        drag = { kind: "vertex", index: hit };
        temp = ed.geometry;
      }
    } else if (s.mode === "edit-move") {
      const info = s.styleLayers.find((l) => l.userDatasetId === ed.datasetId);
      const layers = (info?.queryableIds ?? []).filter((id) => map.getLayer(id));
      const hit = map.queryRenderedFeatures([[e.point.x - 4, e.point.y - 4], [e.point.x + 4, e.point.y + 4]], { layers }).some((f) => Number(f.id) === ed.fid);
      if (hit) {
        e.preventDefault();
        map.dragPan.disable();
        drag = { kind: "move", start: [e.lngLat.lng, e.lngLat.lat] };
        temp = ed.geometry;
      }
    }
  };

  const onMove = (e: MapMouseEvent) => {
    const s = ws.getState();
    const ed = s.editing;
    if (!ed) return;
    if (!drag || !ed.geometry) {
      // Show the snap target while drawing new features.
      if (ed.snapping && (s.mode === "edit-point" || s.mode === "edit-line" || s.mode === "edit-polygon" || s.mode === "edit-split")) {
        const sn = snap(map, ws, e.point.x, e.point.y);
        setOverlay(map, ed.geometry, false, sn?.lngLat ?? null);
      }
      return;
    }
    if (drag.kind === "vertex") {
      const others = ed.snapping ? snap(map, ws, e.point.x, e.point.y) : null;
      const p: LngLat = others ? others.lngLat : [e.lngLat.lng, e.lngLat.lat];
      temp = moveVertex(ed.geometry, drag.index, p);
      setOverlay(map, temp, true, others?.lngLat ?? null);
    } else {
      temp = translateGeometry(ed.geometry, e.lngLat.lng - drag.start[0], e.lngLat.lat - drag.start[1]);
      setOverlay(map, temp, false);
    }
  };

  const onUp = async () => {
    const s = ws.getState();
    const ed = s.editing;
    if (!drag || !ed || ed.fid === null) return;
    drag = null;
    map.dragPan.enable();
    const g = temp;
    temp = null;
    if (!g || g === ed.geometry) return;
    try {
      await runEdit(ws, ed.datasetId, { op: "setGeometry", changes: [{ fid: ed.fid, geometry: g }], allowInvalid: ed.allowInvalid });
      await loadEditTarget(ws, ed.fid);
    } catch {
      // runEdit reported the reason; put the overlay back.
      setOverlay(map, ed.geometry, s.mode === "edit-vertex");
    }
  };

  map.on("mousedown", onDown);
  map.on("mousemove", onMove);
  map.on("mouseup", onUp);
  const unsub = ws.subscribe((st, prev) => {
    if (st.editing?.geometry !== prev.editing?.geometry || st.mode !== prev.mode || st.editing !== prev.editing) {
      setOverlay(map, st.editing?.geometry ?? null, st.mode === "edit-vertex");
    }
  });
  return () => {
    map.off("mousedown", onDown);
    map.off("mousemove", onMove);
    map.off("mouseup", onUp);
    unsub();
  };
}

/** Create or split from a finished sketch. */
export async function commitSketch(ws: Workspace, pts: LngLat[]): Promise<boolean> {
  const s = ws.getState();
  const ed = s.editing;
  if (!ed) return false;
  if (s.mode === "edit-line" && pts.length >= 2) {
    await runEdit(ws, ed.datasetId, { op: "create", features: [{ geometry: { type: "LineString", coordinates: pts } }], allowInvalid: ed.allowInvalid });
    return true;
  }
  if (s.mode === "edit-polygon" && pts.length >= 3) {
    await runEdit(ws, ed.datasetId, { op: "create", features: [{ geometry: { type: "Polygon", coordinates: [[...pts, pts[0] as LngLat]] } }], allowInvalid: ed.allowInvalid });
    return true;
  }
  if (s.mode === "edit-split" && pts.length >= 2) {
    if (ed.fid === null) {
      s.announce("Select the feature to split first.");
      return false;
    }
    const out = await runEdit(ws, ed.datasetId, { op: "split", fid: ed.fid, line: { type: "LineString", coordinates: pts } });
    ws.setState({ editing: { ...ed, fid: null, geometry: null } });
    return Boolean(out);
  }
  return false;
}
