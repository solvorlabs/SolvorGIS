/**
 * Split view (Phase 7): a second map pane with its own basemap and layer set. Linked panes share
 * centre, zoom (so scale) and bearing. Camera sync uses an origin tag on the synthetic move (the
 * follower's own events are ignored, so the panes never echo each other) and coalesces to one
 * update per animation frame. The comparison settings live in the project document.
 */
import type { Comparison, LayerNode, ProjectDocument } from "@solvor/contracts";
import { AttributionControl, Map as MlMap, NavigationControl, ScaleControl } from "maplibre-gl";
import { useEffect, useRef, useState } from "react";
import { TILE_CACHE_TILES, ensureMapLibre } from "../maplibre";
import { drawOrder } from "../project";
import { type Workspace, useWs } from "../store";
import { compileStyle } from "../style";
import { type BaseStyle, automatedSession, basemapPlan, loadBaseStyle, planKey } from "../basemaps";

/** The live map of each pane (transient; registered by the panes themselves). */
export const panes: { left: MlMap | null; right: MlMap | null } = { left: null, right: null };

const SYNC = "solvorSync";
const round = (v: number, d: number) => Math.round(v * 10 ** d) / 10 ** d;

export function comparisonOf(doc: ProjectDocument): Comparison {
  return doc.comparison ?? { enabled: false, linked: true, orientation: "auto", active: "left", right: { layers: [] } };
}

/** The document as the right pane shows it: its basemap and only its chosen layers. */
export function rightDoc(doc: ProjectDocument): ProjectDocument {
  const c = comparisonOf(doc);
  const shown = new Set(c.right?.layers ?? []);
  const walk = (ns: LayerNode[]): LayerNode[] =>
    ns.map((n) => (n.kind === "group" ? { ...n, visible: true, children: walk(n.children) } : { ...n, visible: shown.has(n.id) }));
  return { ...doc, basemap: c.right?.basemap ?? doc.basemap, layerTree: walk(doc.layerTree) };
}

export function setComparison(ws: Workspace, patch: Partial<Comparison>) {
  ws.getState().update((d) => ({ ...d, comparison: { ...comparisonOf(d), ...patch } }));
}

/**
 * Link two maps. A move on either pane schedules one `jumpTo` of the other per frame, tagged so
 * the follower's resulting move events are not sent back. Returns the unlink function.
 */
export function linkMaps(a: MlMap, b: MlMap, linked: () => boolean): () => void {
  let raf = 0;
  let from: MlMap | null = null;
  // The camera both panes were last brought to. A move that leaves a pane's camera there (a
  // resize, a restyle) is not a change and is not sent on.
  let last: { lng: number; lat: number; zoom: number; bearing: number } | null = null;
  const cam = (m: MlMap) => {
    const c = m.getCenter();
    return { lng: c.lng, lat: c.lat, zoom: m.getZoom(), bearing: m.getBearing() };
  };
  const unchanged = (m: MlMap) => {
    if (!last) return false;
    const c = cam(m);
    return Math.abs(c.lng - last.lng) < 1e-9 && Math.abs(c.lat - last.lat) < 1e-9 && Math.abs(c.zoom - last.zoom) < 1e-9 && Math.abs(c.bearing - last.bearing) < 1e-9;
  };
  const follow = (src: MlMap) => (e: object) => {
    if ((e as Record<string, unknown>)[SYNC] || !linked() || unchanged(src)) return;
    from = src;
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      const s = from;
      from = null;
      if (!s) return;
      const to = s === a ? b : a;
      last = cam(s);
      to.jumpTo({ center: s.getCenter(), zoom: s.getZoom(), bearing: s.getBearing() }, { [SYNC]: true });
    });
  };
  const fa = follow(a);
  const fb = follow(b);
  a.on("move", fa);
  b.on("move", fb);
  return () => {
    a.off("move", fa);
    b.off("move", fb);
    if (raf) cancelAnimationFrame(raf);
  };
}

/** The right pane: a display map (identify and tools stay in the left, primary pane). */
export function ComparePane({ ws }: { ws: Workspace }) {
  const container = useRef<HTMLDivElement>(null);
  const mapRef = useRef<MlMap | null>(null);
  const doc = useWs(ws, (s) => s.doc);
  const datasets = useWs(ws, (s) => s.datasets);
  const crossFilter = useWs(ws, (s) => s.crossFilter);
  const catalog = useWs(ws, (s) => s.catalog);
  const network = useWs(ws, (s) => s.network);
  const mainStatus = useWs(ws, (s) => s.basemapStatus);
  const mainBase = useWs(ws, (s) => s.baseStyle);
  const [rightBase, setRightBase] = useState<BaseStyle | null>(null);

  // The right pane's basemap: the left pane's when it is the same, else loaded for this pane.
  const rightBasemap = rightDoc(doc).basemap;
  useEffect(() => {
    const s = ws.getState();
    const plan = basemapPlan(rightDoc(s.doc), { online: network && !s.transport.offline, automated: automatedSession() });
    if (mainStatus && planKey(plan) === mainStatus.key) {
      setRightBase(mainBase);
      return;
    }
    if (plan.mode === "installed" || plan.mode === "none" || plan.mode === "missing") {
      setRightBase(null);
      return;
    }
    let live = true;
    loadBaseStyle(plan, { transport: s.transport, projectId: s.projectId, datasets: s.datasets })
      .then((b) => live && setRightBase(b))
      .catch(() => live && setRightBase(null));
    return () => {
      live = false;
    };
  }, [rightBasemap, doc.basemaps, network, mainStatus, mainBase, ws]);

  useEffect(() => {
    ensureMapLibre();
    const s = ws.getState();
    const c = comparisonOf(s.doc);
    const left = panes.left;
    const v = c.linked || !c.right?.view ? (left ? { center: left.getCenter().toArray(), zoom: left.getZoom(), bearing: left.getBearing() } : s.doc.views[0]) : c.right.view;
    const compiled = compileStyle(s.catalog, rightDoc(s.doc), s.transport, { projectId: s.projectId, datasets: s.datasets, crossFilter: s.crossFilter });
    const map = new MlMap({
      container: container.current as HTMLDivElement,
      style: compiled.style,
      center: [v?.center[0] ?? 0, v?.center[1] ?? 0],
      zoom: v?.zoom ?? 12,
      bearing: v?.bearing ?? 0,
      attributionControl: false,
      boxZoom: false,
      maxPitch: 0,
      maxTileCacheSize: TILE_CACHE_TILES,
      maxTileCacheZoomLevels: 3,
    });
    mapRef.current = map;
    panes.right = map;
    map.addControl(new NavigationControl({ showCompass: true, visualizePitch: false }), "top-right");
    map.addControl(new ScaleControl({ unit: s.doc.coordinatePreferences?.distanceUnits ?? "metric", maxWidth: 120 }), "bottom-left");
    map.addControl(new AttributionControl({ compact: true }), "bottom-right");
    map.getCanvas().setAttribute("aria-label", "Comparison map (right pane). Use arrow keys to pan, plus and minus to zoom.");
    map.getCanvas().setAttribute("role", "application");
    (container.current as HTMLDivElement & { __map?: MlMap }).__map = map;
    map.on("idle", () => container.current?.setAttribute("data-idle", "1"));
    map.on("movestart", () => container.current?.setAttribute("data-idle", "0"));
    map.on("dataloading", () => container.current?.setAttribute("data-idle", "0"));
    // Unlinked, the right pane keeps its own saved view.
    map.on("moveend", (e: object) => {
      const st = ws.getState();
      const cc = comparisonOf(st.doc);
      if ((e as Record<string, unknown>)[SYNC] || cc.linked || st.readOnly) return;
      const ctr = map.getCenter();
      const view = { id: "right", center: [round(ctr.lng, 6), round(ctr.lat, 6)], zoom: round(map.getZoom(), 2), bearing: round(map.getBearing(), 1), pitch: 0 };
      setComparison(ws, { right: { ...(cc.right ?? {}), view: view as never } });
    });
    let unlink: () => void = () => undefined;
    const relink = () => {
      unlink();
      const l = panes.left;
      if (!l) return;
      unlink = linkMaps(l, map, () => comparisonOf(ws.getState().doc).linked);
      if (comparisonOf(ws.getState().doc).linked) map.jumpTo({ center: l.getCenter(), zoom: l.getZoom(), bearing: l.getBearing() }, { [SYNC]: true });
    };
    relink();
    // Turning the link on snaps the right pane to the left one.
    const unsub = ws.subscribe((st, prev) => {
      if (comparisonOf(st.doc).linked && !comparisonOf(prev.doc).linked) relink();
    });
    return () => {
      unsub();
      unlink();
      panes.right = null;
      map.remove();
      mapRef.current = null;
    };
  }, [ws]);

  const first = useRef(true);
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    if (first.current) {
      first.current = false;
      return;
    }
    const st = ws.getState();
    map.setStyle(compileStyle(catalog, rightDoc(doc), st.transport, { projectId: st.projectId, datasets, crossFilter, base: rightBase }).style, { diff: true });
  }, [doc, datasets, crossFilter, catalog, ws, rightBase]);

  return <div ref={container} className="map-canvas" data-testid="map-right" />;
}

/** The map area: one pane, or two (side by side, or stacked on narrow screens). */
export function MapSplit({ ws, children }: { ws: Workspace; children: React.ReactNode }) {
  const doc = useWs(ws, (s) => s.doc);
  const c = comparisonOf(doc);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const activate = (side: "left" | "right") => {
    if (!c.enabled || c.active === side) return;
    if (readOnly) ws.setState({ doc: { ...ws.getState().doc, comparison: { ...c, active: side } } });
    else setComparison(ws, { active: side });
  };
  const active = c.active ?? "left";
  // Activate a pane when a gesture on it ends (or it gains keyboard focus), never at pointer
  // down: a document change at the start of a drag would cancel the map's pan.
  const pointer = useRef(false);
  const handlers = (side: "left" | "right") => ({
    onPointerDownCapture: () => {
      pointer.current = true;
    },
    onPointerUpCapture: () => {
      pointer.current = false;
      activate(side);
    },
    onFocusCapture: () => {
      if (!pointer.current) activate(side);
    },
  });
  // A resize of either pane (orientation change, panel toggle) must re-measure both maps.
  useEffect(() => {
    const t = setTimeout(() => {
      panes.left?.resize();
      panes.right?.resize();
    }, 0);
    return () => clearTimeout(t);
  }, [c.enabled, c.orientation]);
  return (
    <div className={`map-split ${c.enabled ? `split orient-${c.orientation ?? "auto"}` : ""}`} data-testid="map-split">
      <div className={`pane left ${c.enabled && active === "left" ? "active" : ""}`} {...handlers("left")}>
        {children}
        {c.enabled && <span className="pane-badge" aria-hidden="true">{active === "left" ? "Left · active" : "Left"}</span>}
      </div>
      {c.enabled && (
        <div className={`pane right ${active === "right" ? "active" : ""}`} {...handlers("right")} role="region" aria-label="Comparison pane">
          <ComparePane ws={ws} />
          <span className="pane-badge" aria-hidden="true">{active === "right" ? "Right · active" : "Right"}</span>
          {c.linked && <span className="pane-link" title="Panes are linked">⛓ Linked</span>}
        </div>
      )}
    </div>
  );
}

const BASEMAPS = ["street", "satellite", "terrain", "none"] as const;

export function ComparePanel({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const c = comparisonOf(doc);
  const layers = drawOrder(doc.layerTree).map((x) => x.layer).reverse();
  const shown = new Set(c.right?.layers ?? []);
  const set = (patch: Partial<Comparison>) => {
    if (readOnly) ws.setState({ doc: { ...ws.getState().doc, comparison: { ...comparisonOf(ws.getState().doc), ...patch } } });
    else setComparison(ws, patch);
  };
  const toggleLayer = (id: string, on: boolean) => {
    const next = new Set(shown);
    if (on) next.add(id);
    else next.delete(id);
    set({ right: { ...(c.right ?? {}), layers: layers.map((l) => l.id).filter((x) => next.has(x)) } });
  };
  return (
    <section className="panel compare-panel" aria-label="Compare">
      <header className="panel-head">
        <h2>Compare</h2>
        <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close compare" onClick={() => ws.getState().openPanel(null)}>
          ×
        </button>
      </header>
      <label className="check">
        <input
          type="checkbox"
          data-testid="compare-enabled"
          checked={c.enabled}
          onChange={(e) => {
            set({ enabled: e.target.checked });
            ws.getState().announce(e.target.checked ? "Split view on. The right pane shows the layers chosen below." : "Split view off.");
          }}
        />
        Split view
      </label>
      <label className="check">
        <input
          type="checkbox"
          data-testid="compare-linked"
          checked={c.linked}
          disabled={!c.enabled}
          onChange={(e) => {
            set({ linked: e.target.checked });
            ws.getState().announce(e.target.checked ? "Panes linked: they share centre, scale and bearing." : "Panes unlinked: each pane keeps its own view.");
          }}
        />
        Link panes (centre, scale and bearing)
      </label>
      <label className="field">
        Layout
        <select value={c.orientation ?? "auto"} onChange={(e) => set({ orientation: e.target.value as Comparison["orientation"] })} disabled={!c.enabled}>
          <option value="auto">Automatic (stacked on narrow screens)</option>
          <option value="side">Side by side</option>
          <option value="stacked">Stacked</option>
        </select>
      </label>
      <fieldset className="compare-right">
        <legend>Right pane</legend>
        <label className="field">
          Basemap
          <select value={c.right?.basemap ?? doc.basemap} onChange={(e) => set({ right: { ...(c.right ?? {}), basemap: e.target.value as (typeof BASEMAPS)[number] } })}>
            {BASEMAPS.map((b) => (
              <option key={b} value={b}>
                {b[0]?.toUpperCase()}
                {b.slice(1)}
              </option>
            ))}
          </select>
        </label>
        {layers.length === 0 && <p className="muted">Add layers to the project to compare them.</p>}
        <ul className="plain-list" aria-label="Layers in the right pane">
          {layers.map((l) => (
            <li key={l.id}>
              <label className="check">
                <input type="checkbox" checked={shown.has(l.id)} data-testid={`compare-layer-${l.id}`} onChange={(e) => toggleLayer(l.id, e.target.checked)} />
                {l.name}
              </label>
            </li>
          ))}
        </ul>
        <p className="muted">The left pane shows the layers ticked in the Layers list; the right pane shows the layers ticked here.</p>
      </fieldset>
      <p className="muted">Active pane: {c.active === "right" ? "right" : "left"}. Map tools, identify and selection work in the left pane.</p>
    </section>
  );
}
