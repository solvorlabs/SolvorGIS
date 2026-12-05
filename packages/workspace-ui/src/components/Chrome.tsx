import { useEffect, useMemo, useRef, useState } from "react";
import { formatCoordinate, parseLocation } from "../geo";
import { drawOrder, findNode, updateNode } from "../project";
import { MODE_LABEL, type Mode, type Panel, type Workspace, useWs } from "../store";
import { THEME_LABEL, type ThemePref, setThemePref } from "../theme";
import { startTour } from "./Tour";
import { copyText } from "../clipboard";
import { redoAction, undoAction, useHistory } from "../history";
import { openMenu } from "./ContextMenu";
import { openDialog } from "./Dialogs";
import { onlineAllowed, outsideRegion, searchPlaces } from "../online";
import { useActiveDownloads } from "../downloads";

const NAV: Array<{ id: Panel; label: string; key: string }> = [
  { id: "browse", label: "Browse Data", key: "1" },
  { id: "layers", label: "Layers", key: "2" },
  { id: "inspect", label: "Inspect", key: "3" },
  { id: "analyze", label: "Analyze", key: "4" },
  { id: "share", label: "Share", key: "5" },
  { id: "add-data", label: "Add Data", key: "6" },
  { id: "offline", label: "Offline", key: "7" },
  { id: "imagery", label: "Imagery", key: "8" },
  { id: "terrain", label: "Terrain", key: "9" },
  { id: "directions", label: "Directions", key: "0" },
];

const NAV_TIP: Record<string, string> = {
  browse: "Find public data to add",
  layers: "Show or hide the layer list",
  inspect: "Selected features and attributes",
  analyze: "Run analysis tools",
  share: "Publish, print and download",
  "add-data": "Import files and services",
  offline: "Packages for use without a network",
  imagery: "Satellite images, time and weather",
  terrain: "Elevation, profiles and 3D",
  directions: "Routes between places",
};

const TOOL_TIP: Record<string, string> = {
  inspect: "Click a feature to see its details",
  "select-box": "Select features inside a box",
  "select-polygon": "Select features inside a polygon",
  "select-freehand": "Select by drawing freehand",
  "select-proximity": "Select features near a point",
  "measure-distance": "Measure a distance",
  "measure-area": "Measure an area",
  "measure-bearing": "Measure a bearing",
  elevation: "Read the elevation at a point",
};

const SAVE_TEXT = { saved: "Saved", dirty: "Unsaved changes", saving: "Saving…", error: "Save failed", conflict: "Conflict" } as const;

interface Command {
  id: string;
  category: "Places" | "Coordinates" | "Locations" | "Actions" | "Tools" | "Layers" | "Bookmarks" | "Basemaps";
  label: string;
  hint?: string;
  run: () => void;
}

export function useCommands(ws: Workspace, query: string): Command[] {
  const doc = useWs(ws, (s) => s.doc);
  const mapApi = useWs(ws, (s) => s.mapApi);
  return useMemo(() => {
    const out: Command[] = [];
    const loc = parseLocation(query);
    if (loc?.kind === "point") {
      out.push({ id: "goto", category: "Locations", label: `Go to ${formatCoordinate(loc.lngLat)}`, hint: loc.note ?? "latitude, longitude", run: () => mapApi?.flyTo(loc.lngLat, Math.max(15, ws.getState().zoom)) });
    } else if (loc?.kind === "bbox") {
      out.push({ id: "bbox", category: "Locations", label: `Zoom to box ${loc.bounds.map((v) => v.toFixed(4)).join(", ")}`, run: () => mapApi?.fitBounds(loc.bounds) });
    }
    for (const n of NAV) out.push({ id: `panel-${n.id}`, category: "Actions", label: `Open ${n.label}`, hint: `Alt+${n.key}`, run: () => ws.setState({ panel: n.id === "layers" ? null : n.id, layersOpen: n.id === "layers" ? true : ws.getState().layersOpen }) });
    out.push({ id: "panel-bookmarks", category: "Actions", label: "Open Bookmarks", run: () => ws.setState({ panel: "bookmarks" }) });
    out.push({ id: "panel-population", category: "Actions", label: "Open Population", run: () => ws.setState({ panel: "population" }) });
    out.push({ id: "panel-compare", category: "Actions", label: "Open Compare (split view)", run: () => ws.setState({ panel: "compare" }) });
    out.push({ id: "panel-dashboard", category: "Actions", label: "Open Dashboard (charts)", run: () => ws.setState({ panel: "dashboard" }) });
    out.push({ id: "panel-print", category: "Actions", label: "Open Print layout", run: () => ws.setState({ panel: "print" }) });
    out.push({ id: "panel-help", category: "Actions", label: "Open Help", run: () => ws.setState({ panel: "help" }) });
    out.push({ id: "product-tour", category: "Actions", label: "Take the product tour", run: () => startTour() });
    out.push({ id: "undo", category: "Actions", label: "Undo", hint: "Ctrl+Z", run: () => undoAction(ws) });
    out.push({ id: "redo", category: "Actions", label: "Redo", hint: "Ctrl+Y", run: () => redoAction(ws) });
    out.push({ id: "settings", category: "Actions", label: "Settings", hint: "Ctrl+,", run: () => openDialog("settings") });
    out.push({ id: "about", category: "Actions", label: "About Solvor GIS", run: () => openDialog("about") });
    out.push({ id: "report", category: "Actions", label: "Report a problem", run: () => openDialog("report") });
    out.push({ id: "copy-centre", category: "Actions", label: "Copy map centre coordinates", run: () => { const b = mapApi?.bounds(); if (b) void copyText(formatCoordinate([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], doc.coordinatePreferences?.display ?? "decimal_degrees"), "Coordinates"); } });
    for (const t of ["light", "dark", "system"] as ThemePref[]) out.push({ id: `theme-${t}`, category: "Actions", label: `Theme: ${THEME_LABEL[t]}`, run: () => setThemePref(t) });
    out.push({ id: "north", category: "Actions", label: "Reset map to north", run: () => mapApi?.resetNorth() });
    for (const m of Object.keys(MODE_LABEL) as Mode[]) out.push({ id: `mode-${m}`, category: "Tools", label: MODE_LABEL[m], run: () => ws.getState().setMode(m) });
    for (const b of ["street", "satellite", "terrain"] as const) out.push({ id: `bm-${b}`, category: "Basemaps", label: `${b[0]?.toUpperCase()}${b.slice(1)} basemap`, run: () => ws.getState().update((d) => ({ ...d, basemap: b })) });
    for (const { layer } of drawOrder(doc.layerTree).reverse()) {
      out.push({ id: `layer-${layer.id}`, category: "Layers", label: `${layer.visible ? "Hide" : "Show"} ${layer.name}`, run: () => ws.getState().setTree((t) => updateNode(t, layer.id, { visible: !(findNode(t, layer.id) as typeof layer).visible })) });
    }
    for (const b of doc.bookmarks) out.push({ id: `bmk-${b.id}`, category: "Bookmarks", label: b.name, run: () => mapApi?.flyTo([b.center[0] ?? 0, b.center[1] ?? 0], b.zoom, b.bearing ?? 0) });
    const q = query.trim().toLowerCase();
    return out.filter((c) => c.category === "Locations" || !q || c.label.toLowerCase().includes(q));
  }, [query, doc, mapApi, ws]);
}

/** Place search and coordinate parsing on the host (debounced; stale answers dropped). */
function usePlaces(ws: Workspace, query: string): { commands: Command[]; message: string | null } {
  const api = useWs(ws, (s) => s.transport.data?.location);
  const projectId = useWs(ws, (s) => s.projectId);
  const [res, setRes] = useState<{ commands: Command[]; message: string | null }>({ commands: [], message: null });
  useEffect(() => {
    const q = query.trim();
    if (q.length < 2 || (!api && !onlineAllowed(ws.getState()))) {
      setRes({ commands: [], message: null });
      return;
    }
    const localDelay = 32;
    const onlineDelay = 180;
    const onlineAt = performance.now() + onlineDelay;
    const request = new AbortController();
    const { signal } = request;
    let onlineTimer: ReturnType<typeof setTimeout> | undefined;
    const t = setTimeout(() => {
      const b = ws.getState().mapApi?.bounds();
      const near: [number, number] | undefined = b ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : undefined;
      const coords = api && /\d/.test(q)
        ? api.coordinates(q, undefined, signal).catch(() => null)
        : Promise.resolve(null);
      const local = api ? api.search(projectId, { q, near, limit: 6 }, signal).catch(() => null) : Promise.resolve(null);
      void Promise.all([local, coords]).then(([r, c]) => {
        if (signal.aborted) return;
        const out: Command[] = [];
        const mark = (lon: number, lat: number, label: string) => ws.setState({ overlay: { ...ws.getState().overlay, place: { lon, lat, label } } });
        for (const [i, cand] of (c?.candidates ?? []).entries()) {
          out.push({
            id: `coord-${i}`,
            category: "Coordinates",
            label: `Go to ${cand.display.decimal}`,
            hint: `${cand.interpretation}${cand.conversion ? ` · ${cand.conversion}` : ""} · ${cand.display.utm}`,
            run: () => {
              mark(cand.lon, cand.lat, cand.display.decimal);
              ws.getState().mapApi?.flyTo([cand.lon, cand.lat], Math.max(15, ws.getState().zoom));
            },
          });
        }
        for (const h of r?.hits ?? []) {
          out.push({
            id: `place-${h.id}`,
            category: "Places",
            label: h.label,
            hint: `${h.category}${h.partial ? ` · ${h.partial}` : ""}`,
            run: () => {
              mark(h.lon, h.lat, h.name);
              const wide = h.bbox[2] - h.bbox[0] > 0.002 || h.bbox[3] - h.bbox[1] > 0.002;
              if (wide && (h.kind === "admin" || h.kind === "street" || h.kind === "place")) ws.getState().mapApi?.fitBounds(h.bbox);
              else ws.getState().mapApi?.flyTo([h.lon, h.lat], Math.max(17, ws.getState().zoom));
              ws.getState().announce(`${h.label} (${h.category})`);
            },
          });
        }
        const top = r?.hits?.[0];
        if (top) {
          out.push({
            id: "route-to-top",
            category: "Places",
            label: `Directions to ${top.name}`,
            run: () => {
              const stops = [...ws.getState().routeStops];
              stops[stops.length - 1] = { lon: top.lon, lat: top.lat, label: top.name };
              ws.setState({ routeStops: stops, panel: "directions" });
            },
          });
        }
        setRes({ commands: out, message: out.length === 0 ? (r?.message ?? null) : null });
        // Places anywhere: online search when the installed index has nothing, or the map is
        // outside the installed region.
        const st = ws.getState();
        const away = near ? outsideRegion(near, st.catalog.region.bbox) : false;
        if (!onlineAllowed(st) || (!away && (r?.hits?.length ?? 0) > 0) || c?.candidates?.length) return;
        const searchOnline = () => void searchPlaces(q, near, 6, signal)
          .then((places) => {
            if (signal.aborted || !places.length) return;
            const known = new Set((r?.hits ?? []).map((h) => h.name.toLowerCase()));
            const online: Command[] = places
              .filter((p) => !known.has(p.name.toLowerCase()))
              .map((p) => ({
                id: `online-${p.id}`,
                category: "Places" as const,
                label: p.label,
                hint: `${p.category} · online`,
                run: () => {
                  mark(p.lon, p.lat, p.name);
                  if (p.bbox && (p.bbox[2] - p.bbox[0] > 0.002 || p.bbox[3] - p.bbox[1] > 0.002)) ws.getState().mapApi?.fitBounds(p.bbox);
                  else ws.getState().mapApi?.flyTo([p.lon, p.lat], Math.max(16, ws.getState().zoom));
                  ws.getState().announce(`${p.label} (${p.category})`);
                },
              }));
            setRes({ commands: [...out, ...online], message: null });
          })
          .catch(() => undefined);
        const wait = onlineAt - performance.now();
        if (wait > 0) onlineTimer = setTimeout(searchOnline, wait);
        else searchOnline();
      });
    }, api ? localDelay : onlineDelay);
    return () => {
      clearTimeout(t);
      clearTimeout(onlineTimer);
      request.abort();
    };
  }, [api, projectId, query, ws]);
  return res;
}

function SearchBox({ ws }: { ws: Workspace }) {
  const open = useWs(ws, (s) => s.commandOpen);
  const [q, setQ] = useState("");
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const local = useCommands(ws, q);
  const places = usePlaces(ws, q);
  // Host coordinate parsing replaces the local one when it answered.
  const commands = places.commands.some((c) => c.category === "Coordinates") ? [...places.commands, ...local.filter((c) => c.category !== "Locations")] : [...places.commands, ...local];
  useEffect(() => {
    if (open) input.current?.focus();
  }, [open]);
  useEffect(() => setActive(0), [q]);
  const run = (c: Command | undefined) => {
    if (!c) return;
    c.run();
    ws.setState({ commandOpen: false });
    setQ("");
    input.current?.blur();
  };
  const grouped = commands.slice(0, 40).reduce<Record<string, Command[]>>((acc, c) => ((acc[c.category] ??= []).push(c), acc), {});
  let index = -1;
  return (
    <div className="search" data-tour="search" role="combobox" aria-expanded={open} aria-haspopup="listbox" aria-owns={open ? "command-results" : undefined}>
      <input
        ref={input}
        type="search"
        value={q}
        placeholder="Search places, addresses, coordinates, tools (Ctrl+K)"
        aria-label="Search places, addresses, coordinates, tools and layers"
        // Points at the results only while they are shown (ARIA references must resolve).
        aria-controls={open ? "command-results" : undefined}
        aria-activedescendant={open ? `cmd-${active}` : undefined}
        onFocus={() => ws.setState({ commandOpen: true })}
        onBlur={() => setTimeout(() => ws.setState({ commandOpen: false }), 150)}
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            setActive((a) => Math.min(a + 1, commands.length - 1));
            e.preventDefault();
          } else if (e.key === "ArrowUp") {
            setActive((a) => Math.max(a - 1, 0));
            e.preventDefault();
          } else if (e.key === "Enter") run(commands[active]);
          else if (e.key === "Escape") {
            ws.setState({ commandOpen: false });
            input.current?.blur();
          }
        }}
      />
      {open && (
        <div id="command-results" className="command-results" role="listbox">
          {Object.entries(grouped).map(([cat, cs]) => (
            <div key={cat} role="group" aria-label={cat}>
              <div className={`command-cat ${cat === "Locations" || cat === "Places" || cat === "Coordinates" ? "loc" : ""}`}>{cat}</div>
              {cs.map((c) => {
                index++;
                const i = index;
                return (
                  <div key={c.id} id={`cmd-${i}`} role="option" aria-selected={i === active} className={`command ${i === active ? "active" : ""}`} onMouseDown={(e) => (e.preventDefault(), run(c))}>
                    {c.label}
                    {c.hint && <span className="muted"> {c.hint}</span>}
                  </div>
                );
              })}
            </div>
          ))}
          {commands.length === 0 && <div className="command muted">{places.message ?? "No matches. Try a place, an address or coordinates like 52.0116, 4.3571"}</div>}
          {commands.length > 0 && places.message && <div className="command muted">{places.message}</div>}
        </div>
      )}
    </div>
  );
}

export function TopBar({ ws, onExit, extra }: { ws: Workspace; onExit?: () => void; extra?: React.ReactNode }) {
  const name = useWs(ws, (s) => s.doc.name);
  const panel = useWs(ws, (s) => s.panel);
  const layersOpen = useWs(ws, (s) => s.layersOpen);
  const saveState = useWs(ws, (s) => s.saveState);
  const saveMessage = useWs(ws, (s) => s.saveMessage);
  const offline = useWs(ws, (s) => s.transport.offline);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const downloads = useActiveDownloads(ws);
  return (
    <header className="topbar">
      {onExit && (
        <button data-tip="All projects" type="button" className="icon-btn" aria-label="All projects" onClick={onExit} title="All projects">
          ☰
        </button>
      )}
      <input
        className="project-name"
        value={name}
        aria-label="Project name"
        readOnly={readOnly}
        onChange={(e) => e.target.value.trim() && ws.getState().update((d) => ({ ...d, name: e.target.value.slice(0, 200) }))}
      />
      {!readOnly && (
        <span className={`save-state ${saveState}`} role="status" title={saveMessage ?? undefined} data-testid="save-state">
          {SAVE_TEXT[saveState]}
          {offline ? " · offline" : ""}
        </span>
      )}
      {!readOnly && <UndoRedo ws={ws} />}
      <SearchBox ws={ws} />
      <nav className="primary-nav" aria-label="Workspace" data-tour="nav">
        {NAV.map((n) => {
          const pressed = n.id === "layers" ? layersOpen : panel === n.id;
          const running = downloads.filter((d) => d.panel === n.id).length;
          return (
            <button data-tip={running ? `${NAV_TIP[n.id]} · ${running === 1 ? "1 download" : `${running} downloads`} running` : NAV_TIP[n.id]}
              key={n.id}
              type="button"
              data-tour={`nav-${n.id}`}
              className={`nav-btn ${pressed ? "active" : ""}`}
              aria-pressed={pressed}
              aria-keyshortcuts={`Alt+${n.key}`}
              onClick={() => (n.id === "layers" ? ws.setState({ layersOpen: !layersOpen }) : ws.getState().togglePanel(n.id))}
            >
              {n.label}
              {running > 0 && (
                <span className="nav-busy" data-testid={`nav-busy-${n.id}`}>
                  <span className="sr-only"> (downloading)</span>
                </span>
              )}
            </button>
          );
        })}
      </nav>
      <button type="button" className="icon-btn settings-btn" aria-label="Settings" aria-keyshortcuts="Control+," data-tip="Settings: theme, units and start-up" data-testid="open-settings" onClick={() => openDialog("settings")}>
        <svg width="18" height="18" viewBox="0 0 20 20" aria-hidden="true">
          <path
            d="M10 12.6a2.6 2.6 0 1 0 0-5.2 2.6 2.6 0 0 0 0 5.2Zm6.3-1.4.1-1.2-.1-1.2 1.6-1.3-1.6-2.8-2 .7a6.6 6.6 0 0 0-2-1.2L12 2.1H8.8l-.4 2.1c-.7.3-1.4.7-2 1.2l-2-.7-1.6 2.8 1.6 1.3-.1 1.2.1 1.2-1.6 1.3 1.6 2.8 2-.7c.6.5 1.3.9 2 1.2l.4 2.1H12l.4-2.1c.7-.3 1.4-.7 2-1.2l2 .7 1.6-2.8Z"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.3"
            strokeLinejoin="round"
          />
        </svg>
      </button>
      {extra}
    </header>
  );
}

function UndoRedo({ ws }: { ws: Workspace }) {
  const h = useHistory(ws);
  const editing = useWs(ws, (s) => s.editing);
  // While a layer is being edited, its own history answers (the buttons stay available).
  return (
    <span className="undo-redo" role="group" aria-label="Undo and redo">
      <button type="button" className="icon-btn" aria-label="Undo" aria-keyshortcuts="Control+Z" data-tip={editing ? "Undo the last feature edit" : h.undo ? `Undo: ${h.undo}` : "Nothing to undo"} disabled={!editing && !h.undo} data-testid="undo" onClick={() => undoAction(ws)}>
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M5.5 3 2.5 6l3 3M2.5 6h7a4 4 0 0 1 0 8h-2" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      <button type="button" className="icon-btn" aria-label="Redo" aria-keyshortcuts="Control+Y" data-tip={editing ? "Redo the last feature edit" : h.redo ? `Redo: ${h.redo}` : "Nothing to redo"} disabled={!editing && !h.redo} data-testid="redo" onClick={() => redoAction(ws)}>
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M10.5 3l3 3-3 3M13.5 6h-7a4 4 0 0 0 0 8h2" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
    </span>
  );
}

const TOOLS: Array<{ mode: Mode; icon: string; group: "select" | "measure" }> = [
  { mode: "inspect", icon: "⌖", group: "select" },
  { mode: "select-box", icon: "▭", group: "select" },
  { mode: "select-polygon", icon: "⬠", group: "select" },
  { mode: "select-freehand", icon: "✎", group: "select" },
  { mode: "select-proximity", icon: "◎", group: "select" },
  { mode: "measure-distance", icon: "📏", group: "measure" },
  { mode: "measure-area", icon: "▱", group: "measure" },
  { mode: "measure-bearing", icon: "∠", group: "measure" },
  { mode: "elevation", icon: "⛰", group: "measure" },
];

export function MapTools({ ws }: { ws: Workspace }) {
  const mode = useWs(ws, (s) => s.mode);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const tools = readOnly ? TOOLS.filter((t) => t.mode === "inspect" || t.group === "measure").filter((t) => t.mode !== "elevation") : TOOLS;
  return (
    <div className="map-tools" role="toolbar" aria-label="Map tools" aria-orientation="vertical" data-tip-side="right" data-tour="tools">
      {tools.map((t, i) => (
        <span key={t.mode} style={{ display: "contents" }}>
          {i > 0 && tools[i - 1]?.group !== t.group && <span className="tool-sep" aria-hidden="true" />}
          <button data-tip={TOOL_TIP[t.mode]} type="button" className={`tool ${mode === t.mode ? "active" : ""}`} aria-pressed={mode === t.mode} aria-label={MODE_LABEL[t.mode]} title={MODE_LABEL[t.mode]} onClick={() => ws.getState().setMode(t.mode)} data-testid={`tool-${t.mode}`}>
            <span aria-hidden="true">{t.icon}</span>
          </button>
        </span>
      ))}
      <span className="tool-sep" aria-hidden="true" />
      <button data-tip="Saved views" type="button" className="tool" aria-label="Bookmarks" title="Bookmarks" onClick={() => ws.getState().togglePanel("bookmarks")}>
        <span aria-hidden="true">★</span>
      </button>
      {/* Compare, dashboard and print panels open in the workspace's side panel; the read-only public viewer has none. */}
      {!readOnly && (
        <>
          <span className="tool-sep" aria-hidden="true" />
          <button data-tip="Compare two maps side by side" type="button" className="tool" aria-label="Compare" title="Compare (split view)" data-testid="open-compare" data-tour="views" onClick={() => ws.getState().togglePanel("compare")}>
            <span aria-hidden="true">◫</span>
          </button>
          <button data-tip="Charts that filter the map" type="button" className="tool" aria-label="Dashboard" title="Dashboard (charts)" data-testid="open-dashboard" data-tour="views" onClick={() => ws.getState().togglePanel("dashboard")}>
            <span aria-hidden="true">▥</span>
          </button>
          <button data-tip="Print and export the map" type="button" className="tool" aria-label="Print layout" title="Print layout and export" data-testid="open-print" data-tour="views" onClick={() => ws.getState().togglePanel("print")}>
            <span aria-hidden="true">⎙</span>
          </button>
          <button data-tip="Help and keyboard shortcuts" type="button" className="tool" aria-label="Help" title="Help" data-testid="open-help" onClick={() => ws.getState().togglePanel("help")}>
            <span aria-hidden="true">?</span>
          </button>
        </>
      )}
    </div>
  );
}

export function ModeChip({ ws }: { ws: Workspace }) {
  const mode = useWs(ws, (s) => s.mode);
  if (mode === "inspect") return null;
  return (
    <div className="mode-chip" role="status" data-testid="mode-chip">
      <strong>{MODE_LABEL[mode]}</strong>
      <span>{mode.startsWith("select-polygon") || mode.startsWith("measure-d") || mode === "measure-area" ? "Click to add points · double-click or Enter to finish" : mode === "select-box" ? "Drag a box" : mode === "select-freehand" ? "Drag to draw" : "Click the map"} · Space adds a point at the centre · Esc exits</span>
      <button data-tip="Leave this tool (Esc)" type="button" className="btn" onClick={() => ws.getState().escape()}>
        Exit
      </button>
    </div>
  );
}

export function StatusBar({ ws }: { ws: Workspace }) {
  const cursor = useWs(ws, (s) => s.cursor);
  const zoom = useWs(ws, (s) => s.zoom);
  const bearing = useWs(ws, (s) => s.bearing);
  const display = useWs(ws, (s) => s.doc.coordinatePreferences?.display ?? "decimal_degrees");
  const center = useWs(ws, (s) => s.doc.views[0]?.center);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const shown = cursor ?? (center as [number, number] | undefined);
  return (
    <div className="statusbar" aria-label="Map position">
      <button data-tip="Switch coordinate format"
        type="button"
        className="coord"
        title="Switch coordinate format"
        data-testid="cursor-coords"
        onContextMenu={(e) =>
          shown &&
          openMenu(
            e,
            [
              { label: "Copy coordinates", run: () => void copyText(formatCoordinate(shown, display), "Coordinates") },
              { label: display === "dms" ? "Show decimal degrees" : "Show degrees, minutes, seconds", disabled: readOnly, run: () => ws.getState().update((d) => ({ ...d, coordinatePreferences: { ...d.coordinatePreferences, display: display === "dms" ? "decimal_degrees" : "dms" } })) },
            ],
            { label: "Coordinate actions" },
          )
        }
        onClick={() => !readOnly && ws.getState().update((d) => ({ ...d, coordinatePreferences: { ...d.coordinatePreferences, display: display === "dms" ? "decimal_degrees" : "dms" } }))}
      >
        {shown ? formatCoordinate(shown, display) : "—"}
      </button>
      <span>z {zoom.toFixed(2)}</span>
      <span title="Map bearing">{Math.abs(bearing) < 0.05 ? "N up" : `${((bearing % 360) + 360) % 360 < 0.05 ? 0 : (((bearing % 360) + 360) % 360).toFixed(0)}°`}</span>
    </div>
  );
}

export function FirstUseTask({ ws }: { ws: Workspace }) {
  const task = useWs(ws, (s) => s.doc.firstUseTask);
  if (task !== "inspect-building") return null;
  return (
    <aside className="first-use" aria-label="Try this">
      <strong>Try this:</strong> click a building on the map to see what is recorded about it.
      <button data-tip="Hide this tip" type="button" className="link-btn" onClick={() => ws.getState().update((d) => ({ ...d, firstUseTask: "done" }))}>
        Dismiss
      </button>
    </aside>
  );
}

export function LiveRegion({ ws }: { ws: Workspace }) {
  const msg = useWs(ws, (s) => s.announcement);
  return (
    <div className="sr-only" role="status" aria-live="polite" data-testid="announcer">
      {msg}
    </div>
  );
}
