import { AttributionControl, Map as MlMap, type MapGeoJSONFeature, type MapMouseEvent, NavigationControl, ScaleControl } from "maplibre-gl";
import { useEffect, useRef, useState } from "react";
import { bearing, formatArea as formatAr, formatCoordinate, formatDistance as formatLen, type LngLat, lineLength, polygonArea } from "../geo";
import { attributesText, copyText } from "../clipboard";
import { notify } from "../notify";
import { ONLINE_TERRAIN_ID, TERRARIUM, basemapKind, basemapProperties, elevationAnywhere, onlineAllowed, outsideRegion, nearbyPlaces, pickBasemapFeature, reversePlace } from "../online";
import { type MenuItem, openMenu } from "./ContextMenu";
import { CopyIcon } from "./icons";
import { TILE_CACHE_TILES, attachTerrainCacheCleanup, ensureMapLibre } from "../maplibre";
import { circlePolygon, runSelection } from "../selection";
import { type Workspace, useWs } from "../store";
import { attachEditing, commitSketch, snappedPoint } from "../editing";
import { compileStyle, datasetOf, mapOverlayVisibility, mapRouteData, routeFeatures, setMapOverlayData } from "../style";
import { useActiveDownloads } from "../downloads";
import { loadEditTarget, runEdit } from "../userdata";
import { FeaturePopup } from "./FeaturePopup";
import { panes } from "./Compare";

type DrawGeom = { type: "Point" | "LineString" | "Polygon"; coordinates: unknown };

function fc(geoms: DrawGeom[]) {
  return { type: "FeatureCollection" as const, features: geoms.map((g) => ({ type: "Feature" as const, properties: {}, geometry: g })) };
}

const round = (v: number, d: number) => Math.round(v * 10 ** d) / 10 ** d;
/** Click-to-sketch editing tools (vertices added by clicks, finished with Enter/double-click). */
const SKETCH: string[] = ["edit-line", "edit-polygon", "edit-split"];

export function MapView({ ws, label = "Map" }: { ws: Workspace; label?: string }) {
  const container = useRef<HTMLDivElement>(null);
  const mapRef = useRef<MlMap | null>(null);
  const draw = useRef<{ pts: LngLat[]; boxStart: LngLat | null; free: boolean }>({ pts: [], boxStart: null, free: false });
  const scaleRef = useRef<ScaleControl | null>(null);
  const [, tick] = useState(0);
  const layerTree = useWs(ws, (s) => s.doc.layerTree);
  const basemap = useWs(ws, (s) => s.doc.basemap);
  const time = useWs(ws, (s) => s.doc.time);
  const catalog = useWs(ws, (s) => s.catalog);
  const selection = useWs(ws, (s) => s.selection);
  const measure = useWs(ws, (s) => s.measure);
  const mode = useWs(ws, (s) => s.mode);
  const popup = useWs(ws, (s) => s.popup);
  const datasets = useWs(ws, (s) => s.datasets);
  const view3d = useWs(ws, (s) => s.view3d);
  const overlay = useWs(ws, (s) => s.overlay);
  // Areas being downloaded, outlined on the map until their download ends.
  const downloads = useActiveDownloads(ws);
  const areasKey = JSON.stringify(downloads.map((d) => d.bbox).filter(Boolean));
  const areasRef = useRef<Array<[number, number, number, number]>>([]);
  areasRef.current = JSON.parse(areasKey) as Array<[number, number, number, number]>;
  const crossFilter = useWs(ws, (s) => s.crossFilter);
  const baseStyle = useWs(ws, (s) => s.baseStyle);
  const units = useWs(ws, (s) => s.doc.coordinatePreferences?.distanceUnits ?? "metric");

  // --- create the map once -------------------------------------------------
  useEffect(() => {
    ensureMapLibre();
    const s = ws.getState();
    const compiled = compileStyle(s.catalog, s.doc, s.transport, { projectId: s.projectId, datasets: s.datasets, view3d: view3dCtx(s), crossFilter: s.crossFilter, base: s.baseStyle, overlays: {} });
    const v = s.doc.views[0];
    const map = new MlMap({
      container: container.current as HTMLDivElement,
      style: compiled.style,
      center: [v?.center[0] ?? 0, v?.center[1] ?? 0],
      zoom: v?.zoom ?? 12,
      bearing: v?.bearing ?? 0,
      pitch: v?.pitch ?? 0,
      attributionControl: false,
      boxZoom: false,
      maxPitch: 0,
      dragRotate: true,
      keyboard: true,
      // Memory budget: keep a bounded tile cache, so panning around a dense project does
      // not grow the renderer and GPU memory without limit.
      maxTileCacheSize: TILE_CACHE_TILES,
      maxTileCacheZoomLevels: 3,
    });
    const detachTerrainCacheCleanup = attachTerrainCacheCleanup(map);
    ws.setState({ styleLayers: compiled.layers, missingDatasets: compiled.missingDatasets, timeGaps: compiled.timeGaps });
    mapRef.current = map;
    panes.left = map;
    map.addControl(new NavigationControl({ showCompass: true, visualizePitch: false }), "top-right");
    const scale = new ScaleControl({ unit: units, maxWidth: 140 });
    scaleRef.current = scale;
    map.addControl(scale, "bottom-left");
    map.addControl(new AttributionControl({ compact: true }), "bottom-right");
    map.getCanvas().setAttribute("aria-label", `${label}. Use arrow keys to pan, plus and minus to zoom.`);
    map.getCanvas().setAttribute("role", "application");

    const queryableIds = () => ws.getState().styleLayers.flatMap((l) => l.queryableIds).filter((id) => map.getLayer(id));
    const infoForStyleLayer = (id: string) => ws.getState().styleLayers.find((l) => l.styleLayerIds.includes(id));

    const renderedFeatures = (features: MapGeoJSONFeature[]) => {
      const out: Array<{ datasetLogicalId: string; layerName: string; id: number; properties: Record<string, unknown> }> = [];
      const seen = new Set<string>();
      for (const f of features) {
        const info = infoForStyleLayer(f.layer.id);
        if (!info || f.id === undefined) continue;
        const key = `${info.datasetLogicalId}:${f.id}`;
        if (seen.has(key)) continue;
        seen.add(key);
        const st0 = ws.getState();
        const name = info.userDatasetId ? (st0.datasets[info.userDatasetId]?.name ?? "Layer") : (datasetOf(st0.catalog, info.datasetLogicalId)?.title ?? info.datasetLogicalId);
        out.push({ datasetLogicalId: info.datasetLogicalId, layerName: name, id: Number(f.id), properties: f.properties ?? {} });
      }
      return out;
    };

    ws.setState({
      mapApi: {
        flyTo: (center, zoom, b) => map.easeTo({ center, zoom: zoom ?? map.getZoom(), bearing: b ?? map.getBearing(), duration: 600 }),
        fitBounds: (b) => map.fitBounds([[b[0], b[1]], [b[2], b[3]]], { padding: 40, duration: 600, maxZoom: 18 }),
        renderedFeatures: () => renderedFeatures(map.queryRenderedFeatures({ layers: queryableIds() })),
        resetNorth: () => map.resetNorth(),
        bounds: () => {
          const b = map.getBounds();
          return [b.getWest(), b.getSouth(), b.getEast(), b.getNorth()];
        },
      },
    });

    const setDraw = (geoms: DrawGeom[]) => setMapOverlayData(map, "draw", fc(geoms));

    map.on("load", () => ws.setState({ mapReady: true }));
    // Test/automation hooks: readiness flag and the map handle on the container element.
    (container.current as HTMLDivElement & { __map?: MlMap }).__map = map;
    map.on("idle", () => container.current?.setAttribute("data-idle", "1"));
    map.on("movestart", () => container.current?.setAttribute("data-idle", "0"));
    map.on("dataloading", () => container.current?.setAttribute("data-idle", "0"));
    map.on("move", () => {
      const zoom = map.getZoom();
      const bearing = map.getBearing();
      const state = ws.getState();
      if (zoom !== state.zoom || bearing !== state.bearing) ws.setState({ zoom, bearing });
      // Only an open popup needs to be reprojected as the map moves.
      if (ws.getState().popup) tick((t) => t + 1);
    });
    map.on("moveend", () => {
      const c = map.getCenter();
      const next = { id: "main", center: [round(c.lng, 6), round(c.lat, 6)], zoom: round(map.getZoom(), 2), bearing: round(map.getBearing(), 1), pitch: 0 };
      const cur = ws.getState().doc.views[0];
      if (cur && cur.center[0] === next.center[0] && cur.center[1] === next.center[1] && cur.zoom === next.zoom && (cur.bearing ?? 0) === next.bearing) return;
      if (ws.getState().readOnly) return;
      ws.getState().update((d) => ({ ...d, views: [next, ...d.views.slice(1)] as unknown as typeof d.views }));
    });
    let raf = 0;
    map.on("mousemove", (e) => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        ws.setState({ cursor: [e.lngLat.lng, e.lngLat.lat] });
        const st = ws.getState();
        if (st.mode === "inspect") {
          const hit = map.queryRenderedFeatures([[e.point.x - 3, e.point.y - 3], [e.point.x + 3, e.point.y + 3]], { layers: queryableIds() });
          map.getCanvas().style.cursor = hit.length ? "pointer" : "";
        } else if (st.mode === "edit-vertex" || st.mode === "edit-move") {
          map.getCanvas().style.cursor = "move";
        } else {
          map.getCanvas().style.cursor = "crosshair";
        }
      });
      const st = ws.getState();
      const d = draw.current;
      const p: LngLat = [e.lngLat.lng, e.lngLat.lat];
      if (st.mode === "select-box" && d.boxStart) {
        const [x0, y0] = d.boxStart;
        setDraw([{ type: "Polygon", coordinates: [[[x0, y0], [p[0], y0], p, [x0, p[1]], [x0, y0]]] }]);
      } else if (st.mode === "select-freehand" && d.free) {
        const last = d.pts.at(-1);
        const lp = last ? map.project(last) : null;
        if (!lp || Math.hypot(lp.x - e.point.x, lp.y - e.point.y) > 4) d.pts.push(p);
        setDraw([{ type: "LineString", coordinates: d.pts }]);
      } else if ((st.mode === "select-polygon" || st.mode.startsWith("measure-") || SKETCH.includes(st.mode)) && d.pts.length && !st.measure.done) {
        const pts = [...d.pts, p];
        const poly = st.mode === "measure-area" || st.mode === "select-polygon" || st.mode === "edit-polygon";
        setDraw([{ type: poly ? "Polygon" : "LineString", coordinates: poly ? [[...pts, pts[0] as LngLat]] : pts }, ...pts.map((q) => ({ type: "Point" as const, coordinates: q }))]);
      }
    });

    map.on("mousedown", (e: MapMouseEvent) => {
      const st = ws.getState();
      if (st.readOnly && st.mode !== "inspect") return;
      if (st.mode === "select-box" || (st.mode === "inspect" && e.originalEvent.shiftKey && !st.readOnly)) {
        if (st.mode !== "select-box") ws.setState({ mode: "select-box" });
        draw.current.boxStart = [e.lngLat.lng, e.lngLat.lat];
        map.dragPan.disable();
      } else if (st.mode === "select-freehand") {
        draw.current = { pts: [[e.lngLat.lng, e.lngLat.lat]], boxStart: null, free: true };
        map.dragPan.disable();
      }
    });

    map.on("mouseup", (e: MapMouseEvent) => {
      const st = ws.getState();
      const d = draw.current;
      if (st.mode === "select-box" && d.boxStart) {
        const [x0, y0] = d.boxStart;
        const [x1, y1] = [e.lngLat.lng, e.lngLat.lat];
        d.boxStart = null;
        if (st.mode !== "select-box") map.dragPan.enable();
        if (Math.abs(x1 - x0) < 1e-7 || Math.abs(y1 - y0) < 1e-7) return setDraw([]);
        const ring = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        const a = map.project([x0, y0]);
        const b = map.project([x1, y1]);
        const pre = groupPre(map.queryRenderedFeatures([[Math.min(a.x, b.x), Math.min(a.y, b.y)], [Math.max(a.x, b.x), Math.max(a.y, b.y)]], { layers: queryableIds() }));
        void runSelection(ws, { type: "Polygon", coordinates: [ring] }, "box", pre).then(() => setDraw([]));
      } else if (st.mode === "select-freehand" && d.free) {
        d.free = false;
        if (d.pts.length < 3) return setDraw([]);
        const ring = [...d.pts, d.pts[0] as LngLat];
        void runSelection(ws, { type: "Polygon", coordinates: [ring] }, "freehand").then(() => setDraw([]));
        d.pts = [];
      }
    });

    const groupPre = (features: MapGeoJSONFeature[]) => {
      const pre: Record<string, number[]> = {};
      for (const f of renderedFeatures(features)) (pre[f.datasetLogicalId] ??= []).push(f.id);
      return pre;
    };

    map.on("click", async (e: MapMouseEvent) => {
      const st = ws.getState();
      const p: LngLat = [e.lngLat.lng, e.lngLat.lat];
      const d = draw.current;
      if (st.pick) {
        const cb = st.pick;
        ws.setState({ pick: null });
        cb(p);
        return;
      }
      switch (st.mode) {
        case "edit-vertex":
        case "edit-move":
        case "inspect": {
          const hits = renderedFeatures(map.queryRenderedFeatures([[e.point.x - 4, e.point.y - 4], [e.point.x + 4, e.point.y + 4]], { layers: queryableIds() }));
          const ed = st.editing;
          // While editing, a click on a feature of the edited layer makes it the edit target.
          const own = ed ? hits.find((h) => h.datasetLogicalId === `user:${ed.datasetId}`) : undefined;
          if (ed && own) {
            await loadEditTarget(ws, own.id);
            ws.setState({ selection: { byDataset: { [own.datasetLogicalId]: [own.id] }, method: "click", truncated: false, pending: false } });
            st.announce(`Feature ${own.id} ready to edit.`);
            if (st.mode !== "inspect") return;
          }
          if (st.mode !== "inspect") return;
          const top = hits[0];
          if (!top) {
            ws.setState({ popup: null, selection: null, rasterValues: null });
            // Features of the basemap (buildings, places, roads) can be identified anywhere.
            const baseLayers = map.getStyle().layers.filter((l) => l.id.startsWith("ob-"));
            const symbolIds = baseLayers.filter((l) => l.type === "symbol").map((l) => l.id);
            const shapeIds = baseLayers.filter((l) => l.type === "fill" || l.type === "fill-extrusion" || l.type === "line").map((l) => l.id);
            // Labels and icons get a wider target than shapes.
            const box = (r: number): [[number, number], [number, number]] => [[e.point.x - r, e.point.y - r], [e.point.x + r, e.point.y + r]];
            const raw = [...(symbolIds.length ? map.queryRenderedFeatures(box(8), { layers: symbolIds }) : []), ...(shapeIds.length ? map.queryRenderedFeatures(box(4), { layers: shapeIds }) : [])];
            const bf = pickBasemapFeature(raw.map((f) => ({ sourceLayer: f.sourceLayer, properties: (f.properties ?? {}) as Record<string, unknown>, id: f.id })));
            if (bf) {
              const kind = basemapKind(bf.sourceLayer ?? "");
              ws.setState({ popup: { lngLat: p, datasetLogicalId: "basemap", layerName: kind, id: Number(bf.id ?? 0), properties: basemapProperties(bf.properties) } });
              st.announce(`${kind}: ${String(bf.properties["name:en"] ?? bf.properties.name ?? bf.properties.class ?? "")}`);
              if (st.doc.firstUseTask === "inspect-building" && bf.sourceLayer === "building" && !st.readOnly) st.update((doc) => ({ ...doc, firstUseTask: "done" }));
              return;
            }
            await identifyRaster(ws, map, p);
            return;
          }
          ws.setState({
            popup: { lngLat: p, ...top },
            selection: { byDataset: { [top.datasetLogicalId]: [top.id] }, method: "click", truncated: false, pending: false },
          });
          st.announce(`${top.layerName}: ${String(top.properties.name ?? `feature ${top.id}`)} selected.`);
          if (st.doc.firstUseTask === "inspect-building" && top.datasetLogicalId === "osm.buildings" && !st.readOnly) {
            st.update((doc) => ({ ...doc, firstUseTask: "done" }));
          }
          return;
        }
        case "select-polygon":
        case "measure-distance":
        case "measure-area":
          if (st.measure.done) d.pts = [];
          d.pts.push(p);
          ws.setState({ measure: { points: [...d.pts], done: false } });
          return;
        case "edit-line":
        case "edit-polygon":
        case "edit-split": {
          const q = snappedPoint(map, ws, e);
          if (st.measure.done) d.pts = [];
          d.pts.push(q);
          ws.setState({ measure: { points: [...d.pts], done: false } });
          return;
        }
        case "edit-point": {
          const ed = st.editing;
          if (!ed) return;
          const q = snappedPoint(map, ws, e);
          try {
            await runEdit(ws, ed.datasetId, { op: "create", features: [{ geometry: { type: "Point", coordinates: q } }], allowInvalid: ed.allowInvalid });
          } catch {
            // reported by runEdit
          }
          return;
        }
        case "measure-bearing":
          if (st.measure.done || d.pts.length >= 2) d.pts = [];
          d.pts.push(p);
          ws.setState({ measure: { points: [...d.pts], done: d.pts.length === 2 } });
          if (d.pts.length === 2) setDraw([{ type: "LineString", coordinates: d.pts }, ...d.pts.map((q) => ({ type: "Point" as const, coordinates: q }))]);
          return;
        case "select-proximity": {
          setDraw([circlePolygon(p, st.proximityM), { type: "Point", coordinates: p }]);
          await runSelection(ws, { type: "Point", coordinates: p }, "proximity");
          return;
        }
        case "elevation": {
          setDraw([{ type: "Point", coordinates: p }]);
          ws.setState({ measure: { points: [p], done: true, elevations: undefined } });
          try {
            const { z, source } = await elevationAnywhere((pts) => st.transport.sampleElevation(pts), ws.getState(), p);
            ws.setState({ measure: { points: [p], done: true, elevations: [z], elevationSource: source } });
            st.announce(z === null ? "No elevation data here." : `Elevation ${z.toFixed(1)} metres.`);
          } catch (err) {
            st.announce(`Elevation failed: ${String(err)}`);
          }
          return;
        }
        default:
          return;
      }
    });

    // Right-click menu. A right-drag rotates the map, so only a click without movement opens it.
    let rightDown: { x: number; y: number } | null = null;
    const onRightDown = (ev: MouseEvent) => {
      if (ev.button === 2) rightDown = { x: ev.clientX, y: ev.clientY };
    };
    map.getCanvasContainer().addEventListener("mousedown", onRightDown, true);
    map.on("contextmenu", (e: MapMouseEvent) => {
      const oe = e.originalEvent;
      const moved = rightDown && Math.hypot(oe.clientX - rightDown.x, oe.clientY - rightDown.y) > 5;
      rightDown = null;
      if (moved) return;
      const keyboard = !oe.clientX && !oe.clientY;
      const ll = keyboard ? map.getCenter() : e.lngLat;
      const pt = keyboard ? map.project(ll) : e.point;
      const rect = map.getContainer().getBoundingClientRect();
      const st = ws.getState();
      const p: LngLat = [ll.lng, ll.lat];
      const display = st.doc.coordinatePreferences?.display ?? "decimal_degrees";
      const shown = formatCoordinate(p, display);
      const other = display === "dms" ? formatCoordinate(p, "decimal_degrees") : formatCoordinate(p, "dms");
      const hits = renderedFeatures(map.queryRenderedFeatures([[pt.x - 4, pt.y - 4], [pt.x + 4, pt.y + 4]], { layers: queryableIds() }));
      const top = hits[0];
      const items: MenuItem[] = [
        { label: "Copy coordinates", run: () => void copyText(shown, "Coordinates") },
        { label: display === "dms" ? "Copy as decimal degrees" : "Copy as degrees, minutes, seconds", run: () => void copyText(other, "Coordinates") },
      ];
      if (top) {
        const name = typeof top.properties.name === "string" ? top.properties.name : null;
        items.push(
          {
            label: name ? `Details of ${name.length > 28 ? `${name.slice(0, 27)}…` : name}` : `${top.layerName.replace(/s$/, "")} details`,
            divider: true,
            run: () => ws.setState({ mode: "inspect", popup: { lngLat: p, ...top }, selection: { byDataset: { [top.datasetLogicalId]: [top.id] }, method: "click", truncated: false, pending: false } }),
          },
          { label: "Copy feature attributes", run: () => void copyText(attributesText(top.properties), "Attributes") },
        );
        if (top.datasetLogicalId.startsWith("user:")) items.push({ label: "Open attribute table", run: () => ws.setState({ tableDatasetId: top.datasetLogicalId.slice(5) }) });
      }
      const loc = st.transport.data?.location;
      const remote = onlineAllowed(st) && outsideRegion(p, st.catalog.region.bbox);
      if (remote) {
        items.push({
          label: "What's here?",
          divider: true,
          run: () =>
            void reversePlace(p)
              .then((r) =>
                notify(r ? `${r.label} (${r.category}), ${r.distanceM < 15 ? "here" : `${Math.round(r.distanceM)} m away`} · online` : "Nothing recorded here", {
                  action: r ? { label: "Copy", run: () => void copyText(r.label, "Place") } : undefined,
                  ms: 9000,
                }),
              )
              .catch((err: unknown) => notify(`Could not look up this place: ${err instanceof Error ? err.message : String(err)}`, { tone: "error" })),
        });
        items.push({
          label: "What's nearby?",
          run: () => {
            notify("Looking for places nearby…", { ms: 4000 });
            void nearbyPlaces(p, 500, 6)
              .then((list) => {
                if (!list.length) return notify("No named places within 500 m (OpenStreetMap)", { ms: 7000 });
                const text = list.map((n) => `${n.name} (${n.kind.toLowerCase()}, ${Math.round(n.distanceM)} m)`).join(" · ");
                const first = list[0];
                notify(`Nearby: ${text} · online`, {
                  ms: 15000,
                  action: first ? { label: `Directions to ${first.name.length > 18 ? `${first.name.slice(0, 17)}…` : first.name}`, run: () => ws.setState({ routeStops: [{ lon: p[0], lat: p[1], label: shown }, { lon: first.lon, lat: first.lat, label: first.name }], panel: "directions" }) } : undefined,
                });
              })
              .catch((err: unknown) => notify(`Could not look for places nearby: ${err instanceof Error ? err.message : String(err)}`, { tone: "error" }));
          },
        });
      } else if (loc) {
        items.push({
          label: "What's here?",
          divider: true,
          run: () =>
            void loc
              .reverse(st.projectId, { lon: p[0], lat: p[1], limit: 1 })
              .then((r) => {
                const near = r.nearest[0];
                const area = [...r.admin].sort((a, b) => b.level - a.level)[0];
                const text = near ? `${near.label} (${near.category}), ${Math.round(near.distance)} ${near.units} away` : area ? `In ${area.name}` : (r.message ?? "Nothing recorded here");
                notify(text, { action: { label: "Copy", run: () => void copyText(near?.label ?? area?.name ?? shown, "Place") }, ms: 9000 });
              })
              .catch((err: unknown) => notify(`Could not look up this place: ${err instanceof Error ? err.message : String(err)}`, { tone: "error" })),
        });
        items.push({
          label: "What's nearby?",
          run: () =>
            void loc
              .reverse(st.projectId, { lon: p[0], lat: p[1], limit: 6, radiusM: 500 })
              .then((r) => {
                if (!r.nearest.length) return notify(r.message ?? "No places recorded within 500 m", { ms: 7000 });
                notify(`Nearby: ${r.nearest.map((n) => `${n.label} (${n.category.toLowerCase()}, ${Math.round(n.distance)} ${n.units})`).join(" · ")}`, { ms: 15000 });
              })
              .catch((err: unknown) => notify(`Could not look for places nearby: ${err instanceof Error ? err.message : String(err)}`, { tone: "error" })),
        });
      }
      items.push({
        label: "Elevation here",
        divider: !loc && !remote,
        run: () =>
          void elevationAnywhere((pts) => st.transport.sampleElevation(pts), ws.getState(), p)
            .then(({ z, source }) => notify(z === null ? "No elevation data here" : `Elevation ${z.toFixed(1)} m${source === "online" ? " (Terrain Tiles, online)" : ""}`, { ms: 6000 }))
            .catch((err: unknown) => notify(`Elevation not available: ${err instanceof Error ? err.message : String(err)}`, { tone: "error" })),
      });
      // Outside the region, directions use the online route service.
      if ((loc?.route || remote) && !st.readOnly) {
        const stop = (i: "first" | "last") => () => {
          const stops = [...ws.getState().routeStops];
          stops[i === "first" ? 0 : stops.length - 1] = { lon: p[0], lat: p[1], label: shown };
          ws.setState({ routeStops: stops, panel: "directions" });
        };
        items.push({ label: "Directions from here", run: stop("first") }, { label: "Directions to here", run: stop("last") });
      }
      items.push(
        {
          label: "Measure distance from here",
          divider: true,
          run: () => {
            ws.getState().setMode("measure-distance");
            map.fire("click", { lngLat: ll, point: pt, originalEvent: oe } as unknown as MapMouseEvent);
          },
        },
        { label: "Centre map here", run: () => map.easeTo({ center: ll, duration: 400 }) },
        { label: "Zoom in here", run: () => map.easeTo({ center: ll, zoom: map.getZoom() + 1.5, duration: 400 }) },
      );
      openMenu({ x: rect.left + pt.x, y: rect.top + pt.y }, items, { label: "Map actions", title: shown });
    });

    map.on("dblclick", (e) => {
      const st = ws.getState();
      if (st.mode === "select-polygon" || st.mode === "measure-distance" || st.mode === "measure-area" || SKETCH.includes(st.mode)) {
        e.preventDefault();
        finishDrawing();
      }
    });

    const finishDrawing = () => {
      const st = ws.getState();
      const d = draw.current;
      // dblclick also fires two clicks: drop the duplicate final vertex.
      const pts = d.pts.filter((q, i, a) => i === 0 || q[0] !== a[i - 1]?.[0] || q[1] !== a[i - 1]?.[1]);
      if (st.mode === "select-polygon") {
        if (pts.length >= 3) {
          const ring = [...pts, pts[0] as LngLat];
          void runSelection(ws, { type: "Polygon", coordinates: [ring] }, "polygon").then(() => setDraw([]));
        }
        d.pts = [];
        ws.setState({ measure: { points: [], done: false } });
      } else if (SKETCH.includes(st.mode)) {
        d.pts = [];
        ws.setState({ measure: { points: [], done: false } });
        setDraw([]);
        void commitSketch(ws, pts).catch(() => undefined);
      } else if (st.mode === "measure-distance" || st.mode === "measure-area") {
        ws.setState({ measure: { points: pts, done: true } });
        d.pts = pts;
        const area = st.mode === "measure-area";
        setDraw([{ type: area ? "Polygon" : "LineString", coordinates: area ? [[...pts, pts[0] as LngLat]] : pts }, ...pts.map((q) => ({ type: "Point" as const, coordinates: q }))]);
        st.announce(area ? `Area ${polygonArea(pts).area.toFixed(0)} square metres.` : `Distance ${lineLength(pts).toFixed(0)} metres.`);
      }
    };

    // Keyboard drawing: Space adds a vertex at the map centre, Enter finishes, Backspace undoes.
    const onKey = (ev: KeyboardEvent) => {
      const st = ws.getState();
      const target = ev.target as HTMLElement | null;
      if (target && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
      const drawing = ["select-polygon", "measure-distance", "measure-area", "measure-bearing", "select-proximity", "elevation", "edit-point", ...SKETCH].includes(st.mode);
      if (!drawing || target !== map.getCanvas()) {
        if (ev.key === "Enter" && drawing) finishDrawing();
        return;
      }
      if (ev.key === " ") {
        ev.preventDefault();
        const c = map.getCenter();
        map.fire("click", { lngLat: c, point: map.project(c), originalEvent: ev } as unknown as MapMouseEvent);
      } else if (ev.key === "Enter") {
        ev.preventDefault();
        finishDrawing();
      } else if (ev.key === "Backspace" && draw.current.pts.length) {
        ev.preventDefault();
        draw.current.pts.pop();
        ws.setState({ measure: { points: [...draw.current.pts], done: false } });
      }
    };
    window.addEventListener("keydown", onKey);
    const detachEditing = attachEditing(map, ws);

    // Clear the sketch whenever the mode changes.
    const unsubMode = ws.subscribe((s, prev) => {
      if (s.mode !== prev.mode) {
        draw.current = { pts: [], boxStart: null, free: false };
        // Drag-based tools own the mouse: disable panning *before* the drag starts, otherwise
        // the map moves under the sketch and the selected shape differs from what was drawn.
        if (s.mode === "select-box" || s.mode === "select-freehand") map.dragPan.disable();
        else map.dragPan.enable();
        if (s.mode === "select-polygon" || s.mode.startsWith("measure") || s.mode === "elevation" || s.mode.startsWith("edit-")) map.doubleClickZoom.disable();
        else map.doubleClickZoom.enable();
        setDraw([]);
      }
    });

    return () => {
      window.removeEventListener("keydown", onKey);
      map.getCanvasContainer().removeEventListener("mousedown", onRightDown, true);
      detachEditing();
      detachTerrainCacheCleanup();
      unsubMode();
      ws.setState({ mapApi: null, mapReady: false });
      if (panes.left === map) panes.left = null;
      map.remove();
      mapRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ws]);

  // --- restyle on document changes (diffed; camera and feature-state survive) ----
  const firstStyle = useRef(true);
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    if (firstStyle.current) {
      firstStyle.current = false; // the constructor already applied this style
      return;
    }
    const st = ws.getState();
    const compiled = compileStyle(catalog, { basemap, time, layerTree }, st.transport, {
      projectId: st.projectId, datasets, view3d: view3dCtx(st), crossFilter, base: baseStyle,
      overlays: mapOverlayVisibility(map), routeData: mapRouteData(map),
    });
    map.setStyle(compiled.style, { diff: true });
    // Paint-only style diffs do not fire dataloading, but still need a render before idle.
    if (!map.loaded()) container.current?.setAttribute("data-idle", "0");
    ws.setState({ styleLayers: compiled.layers, missingDatasets: compiled.missingDatasets, timeGaps: compiled.timeGaps });
  }, [layerTree, basemap, time, catalog, ws, datasets, view3d, crossFilter, baseStyle]);

  // --- the scale bar follows the project's units (Settings → Units and coordinates)
  useEffect(() => {
    scaleRef.current?.setUnit(units);
  }, [units]);

  // --- 3D camera: tilt allowed only in 3D; leaving 3D returns to a flat, north-up view ---------
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    if (view3d.enabled) {
      map.setMaxPitch(85);
      map.easeTo({ pitch: 60, duration: 0 });
    } else {
      map.easeTo({ pitch: 0, duration: 0 });
      map.setMaxPitch(0);
    }
  }, [view3d.enabled]);

  // --- Route overlay: apply new route data or restore it if the source was recreated.
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    const data = routeFeatures(overlay, areasRef.current);
    const apply = () => setMapOverlayData(map, "route", data);
    if (map.isStyleLoaded()) apply();
    else map.once("idle", apply);
    map.on("styledata", apply);
    return () => {
      map.off("styledata", apply);
      map.off("idle", apply);
    };
  }, [overlay, areasKey, ws]);

  // --- selection highlight via feature-state ---------------------------------
  const highlighted = useRef<Array<{ source: string; sourceLayer?: string; id: number }>>([]);
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    const apply = () => {
      for (const f of highlighted.current) map.removeFeatureState(f, "selected");
      highlighted.current = [];
      if (!selection) return;
      const infos = ws.getState().styleLayers;
      for (const [ds, ids] of Object.entries(selection.byDataset)) {
        const info = infos.find((l) => l.datasetLogicalId === ds);
        const d = ds.startsWith("user:") ? undefined : datasetOf(catalog, ds);
        const source = info?.sourceId ?? d?.tiles?.source;
        const sourceLayer = info?.sourceLayer ?? d?.tiles?.sourceLayer;
        if (!source || !map.getSource(source)) continue;
        for (const id of ids.slice(0, 20_000)) {
          const f = sourceLayer ? { source, sourceLayer, id } : { source, id };
          map.setFeatureState(f, { selected: true });
          highlighted.current.push(f);
        }
      }
    };
    if (map.isStyleLoaded()) apply();
    else map.once("idle", apply);
  }, [selection, catalog, ws, datasets]);

  // --- measurement sketch for keyboard/click updates --------------------------
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !measure.points.length || mode === "select-polygon") return;
    const pts = measure.points;
    const geoms: DrawGeom[] = pts.map((q) => ({ type: "Point", coordinates: q }));
    if (pts.length > 1) geoms.unshift(mode === "measure-area" ? { type: "Polygon", coordinates: [[...pts, pts[0] as LngLat]] } : { type: "LineString", coordinates: pts });
    setMapOverlayData(map, "draw", fc(geoms));
  }, [measure, mode]);

  const map = mapRef.current;
  const popupPoint = popup && map ? map.project(popup.lngLat) : null;
  return (
    <div className="map-shell">
      <div ref={container} className="map-canvas" data-testid="map" />
      {popup && popupPoint && <FeaturePopup ws={ws} x={popupPoint.x} y={popupPoint.y} />}
      {mode !== "inspect" && (
        <div className="crosshair" aria-hidden="true">
          +
        </div>
      )}
      <MeasureReadout ws={ws} units={units} />
    </div>
  );
}

function MeasureReadout({ ws, units }: { ws: Workspace; units: "metric" | "imperial" }) {
  const mode = useWs(ws, (s) => s.mode);
  const m = useWs(ws, (s) => s.measure);
  if (SKETCH.includes(mode) || mode === "edit-point") {
    const hint = mode === "edit-point" ? "Click to add a point." : mode === "edit-split" ? "Draw a line across the selected feature; double-click or Enter to split." : "Click to add vertices; double-click or press Enter to finish.";
    return (
      <output className="measure-readout" data-testid="measure-readout" aria-live="polite">
        {hint}
      </output>
    );
  }
  if (!mode.startsWith("measure") && mode !== "elevation") return null;
  let text = "Click on the map to start. Double-click or press Enter to finish.";
  if ((mode === "measure-distance" || mode === "measure-area") && m.points.length > 0 && !m.done) text = "Click the next point. Double-click or press Enter to finish.";
  if (mode === "measure-distance" && m.points.length > 1) text = `Distance ${formatLen(lineLength(m.points), units)}`;
  if (mode === "measure-area" && m.points.length > 2) {
    const a = polygonArea(m.points);
    text = `Area ${formatAr(a.area, units)} · perimeter ${formatLen(a.perimeter, units)}`;
  }
  if (mode === "measure-bearing") {
    text = m.points.length === 2 ? (() => {
      const b = bearing(m.points[0] as LngLat, m.points[1] as LngLat);
      return `Bearing ${b.bearing.toFixed(1)}° · distance ${formatLen(b.distance, units)}`;
    })() : "Click the start point, then the end point.";
  }
  if (mode === "elevation") {
    text = m.points.length === 0 ? "Click a point to read its elevation." : m.elevations === undefined ? "Sampling…" : m.elevations[0] === null ? "No elevation data at this point." : `Elevation ${(m.elevations[0] as number).toFixed(2)} m (${m.elevationSource === "online" ? "Terrain Tiles, online" : "Copernicus DEM, EGM2008"})`;
  }
  const result = /^(Distance|Area|Bearing|Elevation) /.test(text);
  return (
    <output className="measure-readout" data-testid="measure-readout" aria-live="polite">
      {text}
      {result && (
        <button type="button" className="readout-copy" data-tip="Copy the measurement" aria-label="Copy the measurement" onClick={() => void copyText(text, "Measurement")}>
          <CopyIcon />
        </button>
      )}
    </output>
  );
}

/** Identify on raster layers: values of every band at the point, read from the stored file
 * (stored and physical values), from the topmost visible raster layer that covers it. */
async function identifyRaster(ws: Workspace, map: MlMap, p: LngLat) {
  const st = ws.getState();
  const eo = st.transport.data?.eo;
  if (!eo) return;
  const order = st.styleLayers.filter((l) => l.userDatasetId && st.datasets[l.userDatasetId]?.kind === "raster").reverse();
  for (const l of order) {
    const rec = st.datasets[l.userDatasetId as string];
    const visible = l.styleLayerIds.some((id) => map.getLayer(id) && map.getLayoutProperty(id, "visibility") !== "none");
    if (!rec || !visible) continue;
    const b = rec.bbox;
    if (b && (p[0] < b[0] || p[0] > b[2] || p[1] < b[1] || p[1] > b[3])) continue;
    try {
      const values = await eo.value(st.projectId, rec.id, p[0], p[1]);
      if (!values.inside) continue;
      ws.setState({ rasterValues: { lngLat: p, layerName: rec.name, datasetId: rec.id, values } });
      const first = values.bands?.[0];
      st.announce(`${rec.name}: ${first?.nodata ? "no data" : `${first?.value}`} at the clicked point.`);
      return;
    } catch {
      // try the next raster layer
    }
  }
}

/** The 3D part of the style context (terrain tiles from the chosen elevation source). */
function view3dCtx(st: ReturnType<Workspace["getState"]>) {
  const v = st.view3d;
  if (v.enabled && v.source === ONLINE_TERRAIN_ID) return { enabled: true, exaggeration: v.exaggeration, buildings: v.buildings, terrainUrl: TERRARIUM, terrainEncoding: "terrarium" as const };
  const url = v.enabled && v.source ? (st.transport.data?.eo?.terrainTileUrl?.(st.projectId === "public" ? "" : st.projectId, v.source) ?? null) : null;
  return { enabled: v.enabled, exaggeration: v.exaggeration, buildings: v.buildings, terrainUrl: url };
}
