import type { DataSetCatalog } from "@solvor/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { FirstUseTask, LiveRegion, MapTools, ModeChip, StatusBar, TopBar } from "./components/Chrome";
import { AddDataPanel } from "./components/AddData";
import { AttributeTable } from "./components/AttributeTable";
import { DetailsPanel } from "./components/DetailsPanel";
import { EditToolbar } from "./components/EditTools";
import { InspectPanel } from "./components/InspectPanel";
import { OfflinePanel } from "./components/OfflinePanel";
import { LayersPanel } from "./components/LayersPanel";
import { MapView } from "./components/MapView";
import { AnalyzePanel } from "./components/AnalyzePanel";
import { GeorefPanel, ImageryPanel, RasterPopup, TimeBar } from "./components/Imagery";
import { TerrainPanel } from "./components/Terrain";
import { DirectionsPanel } from "./components/Directions";
import { PopulationPanel } from "./components/Population";
import { ComparePanel, MapSplit } from "./components/Compare";
import { DashboardPanel, FilterChip } from "./components/Dashboard";
import { PrintPanel } from "./components/Print";
import { notify } from "./notify";
import { HelpPanel } from "./components/Help";
import { ProductTour } from "./components/Tour";
import { ContextMenuHost } from "./components/ContextMenu";
import { CrashGuard } from "./components/CrashGuard";
import { DialogHost, openDialog } from "./components/Dialogs";
import { Notices } from "./components/Notices";
import { attachHistory, redoAction, undoAction } from "./history";
import { attachBasemaps } from "./basemapLoader";
import { isTextField } from "./clipboard";
import { BookmarksPanel, BrowsePanel, SharePanel } from "./components/Panels";
import { refreshJobs } from "./analysis";
import { type Panel, type Workspace as WorkspaceStore, createWorkspace, startAutosave, useWs } from "./store";
import type { StoredProject, Transport } from "./transport";
import { loadDatasets, upsertDataset } from "./userdata";

export interface WorkspaceProps {
  transport: Transport;
  catalog: DataSetCatalog;
  project: StoredProject;
  onExit?: () => void;
  /** Called with a flush function the host can await before closing the window. */
  registerFlush?: (flush: () => Promise<void>) => void;
  topBarExtra?: React.ReactNode;
  publicBaseUrl?: string;
  /** Desktop: open another local project (e.g. one created from an offline package). */
  onOpenProject?: (id: string) => void;
  /** Start the product tour by itself once per app start (off in automated test sessions). */
  tour?: boolean;
}

const PANEL_NAME: Record<Panel, string> = {
  browse: "Browse Data",
  layers: "Layers",
  inspect: "Inspect",
  analyze: "Analyze",
  share: "Share",
  bookmarks: "Bookmarks",
  "add-data": "Add Data",
  offline: "Offline",
  details: "Layer details",
  imagery: "Imagery",
  georef: "Georeferencing",
  terrain: "Terrain",
  directions: "Directions",
  population: "Population",
  compare: "Compare",
  dashboard: "Dashboard",
  print: "Print layout",
  help: "Help",
};

const PANEL_KEYS: Record<string, Panel | "layers"> = { "1": "browse", "2": "layers", "3": "inspect", "4": "analyze", "5": "share", "6": "add-data", "7": "offline", "8": "imagery", "9": "terrain", "0": "directions" };


function useKeyboard(ws: WorkspaceStore) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();
      if (mod && !e.altKey && (key === "z" || key === "y") && !isTextField(e.target)) {
        e.preventDefault();
        if (key === "y" || e.shiftKey) redoAction(ws);
        else undoAction(ws);
        return;
      }
      if (mod && e.key === ",") {
        e.preventDefault();
        openDialog("settings");
        return;
      }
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

export function WorkspaceView({ ws, onExit, topBarExtra, publicBaseUrl, onOpenProject, tour = true }: { ws: WorkspaceStore; onExit?: () => void; topBarExtra?: React.ReactNode; publicBaseUrl?: string; onOpenProject?: (id: string) => void; tour?: boolean }) {
  const panel = useWs(ws, (s) => s.panel);
  const layersOpen = useWs(ws, (s) => s.layersOpen);
  const saveState = useWs(ws, (s) => s.saveState);
  const saveMessage = useWs(ws, (s) => s.saveMessage);
  const table = useWs(ws, (s) => s.tableDatasetId);
  useKeyboard(ws);
  return (
    <div className={`workspace ${layersOpen ? "layers-open" : ""} ${panel ? "panel-open" : ""}`}>
      <TopBar ws={ws} onExit={onExit} extra={topBarExtra} />
      {(saveState === "conflict" || saveState === "error") && (
        <div className="banner warning" role="alert">
          {saveMessage}
          {saveState === "conflict" && onExit && (
            <button data-tip="Load the latest saved version" type="button" className="btn" onClick={onExit}>
              Reload project
            </button>
          )}
        </div>
      )}
      <main className="stage" aria-label="Map workspace">
        {layersOpen && (
          <div className="side left">
            <CrashGuard name="Layers" onClose={() => ws.setState({ layersOpen: false })}>
              <LayersPanel ws={ws} />
            </CrashGuard>
          </div>
        )}
        <div className="map-area">
          <CrashGuard name="The map" variant="overlay">
            <MapSplit ws={ws}>
              <MapView ws={ws} />
            </MapSplit>
          </CrashGuard>
          <CrashGuard name="The chart filter" variant="quiet">
            <FilterChip ws={ws} />
          </CrashGuard>
          <CrashGuard name="The editing toolbar" variant="quiet">
            <EditToolbar ws={ws} />
          </CrashGuard>
          <MapTools ws={ws} />
          <ModeChip ws={ws} />
          <FirstUseTask ws={ws} />
          {!layersOpen && (
            <button data-tip="Show the layer list" type="button" className="btn layers-toggle" onClick={() => ws.setState({ layersOpen: true })}>
              Layers
            </button>
          )}
          <CrashGuard name="The time bar" variant="quiet">
            <TimeBar ws={ws} />
            <RasterPopup ws={ws} />
          </CrashGuard>
          <StatusBar ws={ws} />
          {table && (
            <CrashGuard name="The attribute table" resetKey={table} onClose={() => ws.setState({ tableDatasetId: null })}>
              <AttributeTable ws={ws} />
            </CrashGuard>
          )}
        </div>
        {panel && (
          <div className="side right">
            <CrashGuard name={PANEL_NAME[panel]} resetKey={panel} onClose={() => ws.getState().openPanel(null)}>
            {panel === "browse" && <BrowsePanel ws={ws} />}
            {panel === "inspect" && <InspectPanel ws={ws} />}
            {panel === "analyze" && <AnalyzePanel ws={ws} />}
            {panel === "share" && <SharePanel ws={ws} baseUrl={publicBaseUrl} />}
            {panel === "bookmarks" && <BookmarksPanel ws={ws} />}
            {panel === "layers" && <LayersPanel ws={ws} />}
            {panel === "add-data" && <AddDataPanel ws={ws} />}
            {panel === "offline" && <OfflinePanel ws={ws} onOpenProject={onOpenProject} />}
            {panel === "details" && <DetailsPanel ws={ws} />}
            {panel === "imagery" && <ImageryPanel ws={ws} />}
            {panel === "georef" && <GeorefPanel ws={ws} />}
            {panel === "terrain" && <TerrainPanel ws={ws} />}
            {panel === "directions" && <DirectionsPanel ws={ws} />}
            {panel === "population" && <PopulationPanel ws={ws} />}
            {panel === "compare" && <ComparePanel ws={ws} />}
            {panel === "dashboard" && <DashboardPanel ws={ws} />}
            {panel === "print" && <PrintPanel ws={ws} />}
            {panel === "help" && <HelpPanel ws={ws} />}
            </CrashGuard>
          </div>
        )}
      </main>
      <LiveRegion ws={ws} />
      <CrashGuard name="The product tour" variant="quiet">
        <ProductTour ws={ws} auto={tour} />
      </CrashGuard>
    </div>
  );
}

export function Workspace({ transport, catalog, project, onExit, registerFlush, topBarExtra, publicBaseUrl, onOpenProject, tour = true }: WorkspaceProps) {
  const ws = useMemo(
    () =>
      createWorkspace({
        transport,
        catalog,
        projectId: project.id,
        revision: project.revision,
        doc: project.document,
        // A project saved by a newer version opens read-only: nothing here may overwrite it.
        ...(project.newerSchema ? { readOnly: true } : {}),
      }),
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
    const stopHistory = attachHistory(ws);
    const stopBasemaps = attachBasemaps(ws);
    registerRef.current?.(autosave.flush);
    const onHide = () => {
      if (document.visibilityState === "hidden") void autosave.flush();
    };
    document.addEventListener("visibilitychange", onHide);
    if (project.recoveredFromRevision) ws.getState().announce(`Recovered from revision ${project.recoveredFromRevision}: the latest save was incomplete.`);
    if (project.migratedFrom?.length) ws.getState().announce("This project was upgraded to the current format. A backup copy was kept.");
    if (project.newerSchema) {
      notify(`This project was saved by a newer version of Solvor GIS (project format ${project.newerSchema}). It is open read-only; install the newer version to edit it.`, { ms: 15000 });
    }
    void loadDatasets(ws);
    // Scheduled service refresh (rate-limited by the host): check once a minute.
    const t = ws.getState().transport;
    const timer = setInterval(() => {
      const s = ws.getState();
      if (!t.data || t.offline || s.readOnly) return;
      if (!Object.values(s.datasets).some((d) => d.source && d.source.refresh?.mode !== "manual")) return;
      void t.data.refreshDue(s.projectId).then((outs) => {
        for (const o of outs) {
          upsertDataset(ws, o.dataset);
          if (o.status !== "not_modified") ws.getState().announce(`${o.dataset.name}: ${o.message}`);
        }
      }).catch(() => undefined);
    }, 60_000);
    // Analysis jobs: poll while any job is active or tracked (both hosts; cheap requests).
    let polling = false;
    const jobsTimer = setInterval(() => {
      const s = ws.getState();
      if (!t.data?.jobs || polling) return;
      const active = s.trackedJobs.length > 0 || s.jobs.some((j) => j.state === "queued" || j.state === "running" || j.state === "cancel_requested");
      if (!active && s.panel !== "analyze") return;
      polling = true;
      void refreshJobs(ws).catch(() => undefined).finally(() => {
        polling = false;
      });
    }, 1000);
    if (t.data?.jobs) void refreshJobs(ws).catch(() => undefined);
    const off = t.data?.packages?.onProgress((p) => {
      ws.setState({ packageProgress: { ...ws.getState().packageProgress, [p.id]: { ...ws.getState().packageProgress[p.id], ...p } } });
      if (p.state === "done") ws.getState().announce(`${p.name ?? "Package"} installed.`);
      if (p.state === "error") ws.getState().announce(`Package download failed: ${p.message}`);
    });
    return () => {
      clearInterval(timer);
      clearInterval(jobsTimer);
      off?.();
      document.removeEventListener("visibilitychange", onHide);
      stopHistory();
      stopBasemaps();
      void autosave.flush().finally(() => autosave.stop());
    };
  }, [ws]);
  return (
    <>
      <CrashGuard name="The workspace" variant="screen" onExit={onExit}>
        <WorkspaceView ws={ws} onExit={onExit} topBarExtra={topBarExtra} publicBaseUrl={publicBaseUrl} onOpenProject={onOpenProject} tour={tour} />
      </CrashGuard>
      <AppOverlays ws={ws} />
    </>
  );
}

/** Notices, right-click menus and dialogs: drawn once, above everything. */
export function AppOverlays({ ws }: { ws?: WorkspaceStore | null }) {
  return (
    <>
      <Notices />
      <ContextMenuHost />
      <DialogHost ws={ws} />
    </>
  );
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
