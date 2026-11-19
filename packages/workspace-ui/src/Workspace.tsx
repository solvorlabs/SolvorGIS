import type { DataSetCatalog } from "@solvor/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { FirstUseTask, LiveRegion, MapTools, ModeChip, StatusBar, TopBar } from "./components/Chrome";
import { InspectPanel } from "./components/InspectPanel";
import { LayersPanel } from "./components/LayersPanel";
import { MapView } from "./components/MapView";
import { AnalyzePanel, BookmarksPanel, BrowsePanel, SharePanel } from "./components/Panels";
import { type Panel, type Workspace as WorkspaceStore, createWorkspace, startAutosave, useWs } from "./store";
import type { StoredProject, Transport } from "./transport";

export interface WorkspaceProps {
  transport: Transport;
  catalog: DataSetCatalog;
  project: StoredProject;
  onExit?: () => void;
  /** Called with a flush function the host can await before closing the window. */
  registerFlush?: (flush: () => Promise<void>) => void;
  topBarExtra?: React.ReactNode;
  publicBaseUrl?: string;
}

const PANEL_KEYS: Record<string, Panel | "layers"> = { "1": "browse", "2": "layers", "3": "inspect", "4": "analyze", "5": "share" };

function useKeyboard(ws: WorkspaceStore) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        ws.setState({ commandOpen: true });
        return;
      }
      if (e.altKey && PANEL_KEYS[e.key]) {
        e.preventDefault();
        const p = PANEL_KEYS[e.key];
        if (p === "layers") ws.setState({ layersOpen: !ws.getState().layersOpen });
        else ws.getState().togglePanel(p as Panel);
        return;
      }
      if (e.key === "Escape" && ws.getState().escape()) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ws]);
}

export function WorkspaceView({ ws, onExit, topBarExtra, publicBaseUrl }: { ws: WorkspaceStore; onExit?: () => void; topBarExtra?: React.ReactNode; publicBaseUrl?: string }) {
  const panel = useWs(ws, (s) => s.panel);
  const layersOpen = useWs(ws, (s) => s.layersOpen);
  const saveState = useWs(ws, (s) => s.saveState);
  const saveMessage = useWs(ws, (s) => s.saveMessage);
  useKeyboard(ws);
  return (
    <div className={`workspace ${layersOpen ? "layers-open" : ""} ${panel ? "panel-open" : ""}`}>
      <TopBar ws={ws} onExit={onExit} extra={topBarExtra} />
      {(saveState === "conflict" || saveState === "error") && (
        <div className="banner warning" role="alert">
          {saveMessage}
          {saveState === "conflict" && onExit && (
            <button type="button" className="btn" onClick={onExit}>
              Reload project
            </button>
          )}
        </div>
      )}
      <main className="stage" aria-label="Map workspace">
        {layersOpen && (
          <div className="side left">
            <LayersPanel ws={ws} />
          </div>
        )}
        <div className="map-area">
          <MapView ws={ws} />
          <MapTools ws={ws} />
          <ModeChip ws={ws} />
          <FirstUseTask ws={ws} />
          {!layersOpen && (
            <button type="button" className="btn layers-toggle" onClick={() => ws.setState({ layersOpen: true })}>
              Layers
            </button>
          )}
          <StatusBar ws={ws} />
        </div>
        {panel && (
          <div className="side right">
            {panel === "browse" && <BrowsePanel ws={ws} />}
            {panel === "inspect" && <InspectPanel ws={ws} />}
            {panel === "analyze" && <AnalyzePanel ws={ws} />}
            {panel === "share" && <SharePanel ws={ws} baseUrl={publicBaseUrl} />}
            {panel === "bookmarks" && <BookmarksPanel ws={ws} />}
            {panel === "layers" && <LayersPanel ws={ws} />}
          </div>
        )}
      </main>
      <LiveRegion ws={ws} />
    </div>
  );
}

export function Workspace({ transport, catalog, project, onExit, registerFlush, topBarExtra, publicBaseUrl }: WorkspaceProps) {
  const ws = useMemo(
    () => createWorkspace({ transport, catalog, projectId: project.id, revision: project.revision, doc: project.document }),
    // A new store per opened project.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [project.id, project.revision === 0],
  );
  // Keep host callbacks in refs: the autosave lifecycle must be exactly one per opened project
  // (re-running it would start a second, concurrent autosaver and cause false conflicts).
  const registerRef = useRef(registerFlush);
  registerRef.current = registerFlush;
  const projectRef = useRef(project);
  useEffect(() => {
    const project = projectRef.current;
    // Narrow screens start map-first with panels closed.
    if (window.innerWidth < 768) ws.setState({ layersOpen: false });
    const autosave = startAutosave(ws);
    registerRef.current?.(autosave.flush);
    const onHide = () => {
      if (document.visibilityState === "hidden") void autosave.flush();
    };
    document.addEventListener("visibilitychange", onHide);
    if (project.recoveredFromRevision) ws.getState().announce(`Recovered from revision ${project.recoveredFromRevision}: the latest save was incomplete.`);
    if (project.migratedFrom?.length) ws.getState().announce("This project was upgraded to the current format. A backup copy was kept.");
    return () => {
      document.removeEventListener("visibilitychange", onHide);
      void autosave.flush().finally(() => autosave.stop());
    };
  }, [ws]);
  return <WorkspaceView ws={ws} onExit={onExit} topBarExtra={topBarExtra} publicBaseUrl={publicBaseUrl} />;
}

export function useAsync<T>(fn: () => Promise<T>, deps: unknown[]): { data: T | null; error: string | null; reload: () => void } {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [n, setN] = useState(0);
  useEffect(() => {
    let live = true;
    setError(null);
    fn()
      .then((d) => live && setData(d))
      .catch((e: unknown) => live && setError(e instanceof Error ? e.message : String(e)));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, n]);
  return { data, error, reload: () => setN((x) => x + 1) };
}
