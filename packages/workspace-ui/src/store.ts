// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="./geojson.d.ts" />
/**
 * Workspace state. Durable intent (the project document) is separated from transient UI state
 * (panels, modes, selection, popup, cursor): only `doc` is ever saved.
 */
import type { DataSetCatalog, FeatureQuery, LayerNode, ProjectDocument } from "@solvor/contracts";
import { createStore, type StoreApi } from "zustand/vanilla";
import { useStore } from "zustand";
import type { LngLat } from "./geo";
import type { DatasetRecord, PackageProgress, JobRecord, PixelValues } from "./data";
import type { CrossFilter, UserLayerInfo } from "./style";
import { ConflictError, type Transport } from "./transport";
import type { BaseStyle, BasemapPlan } from "./basemaps";

/** What the basemap loader drew and why (shown under the basemap gallery). */
export interface BasemapStatus {
  key: string;
  plan: BasemapPlan;
  label: string;
  loading: boolean;
  error: string | null;
}

export type Panel = "browse" | "layers" | "inspect" | "analyze" | "share" | "bookmarks" | "add-data" | "offline" | "details" | "imagery" | "georef" | "terrain" | "directions" | "population" | "compare" | "dashboard" | "print" | "help";
export type Mode =
  | "inspect"
  | "select-box"
  | "select-polygon"
  | "select-freehand"
  | "select-proximity"
  | "measure-distance"
  | "measure-area"
  | "measure-bearing"
  | "elevation"
  | "edit-point"
  | "edit-line"
  | "edit-polygon"
  | "edit-vertex"
  | "edit-move"
  | "edit-split";
export type SaveState = "saved" | "dirty" | "saving" | "error" | "conflict";

export const MODE_LABEL: Record<Mode, string> = {
  inspect: "Inspect",
  "select-box": "Select by box",
  "select-polygon": "Select by polygon",
  "select-freehand": "Select freehand",
  "select-proximity": "Select by distance",
  "measure-distance": "Measure distance",
  "measure-area": "Measure area",
  "measure-bearing": "Measure bearing",
  elevation: "Elevation sample",
  "edit-point": "Add point",
  "edit-line": "Add line",
  "edit-polygon": "Add polygon",
  "edit-vertex": "Edit vertices",
  "edit-move": "Move feature",
  "edit-split": "Split feature",
};

/** An editing session on one user dataset. */
export interface EditingState {
  datasetId: string;
  layerId: string;
  /** Feature being reshaped/moved (selected in the map or the table). */
  fid: number | null;
  /** Its exact geometry (EPSG:4326 GeoJSON), fetched from the store. */
  geometry: GeoJSON.Geometry | null;
  snapping: boolean;
  /** Store invalid geometries and flag them instead of rejecting. */
  allowInvalid: boolean;
  message: string | null;
}

export interface Selection {
  byDataset: Record<string, number[]>;
  method: "click" | "box" | "polygon" | "freehand" | "proximity" | "list";
  predicate?: FeatureQuery["predicate"];
  truncated: boolean;
  /** Preselection from rendered features while the exact query runs. */
  pending: boolean;
}

export interface PopupState {
  lngLat: LngLat;
  datasetLogicalId: string;
  layerName: string;
  id: number;
  properties: Record<string, unknown>;
}

export interface MeasureState {
  points: LngLat[];
  done: boolean;
  elevations?: Array<number | null>;
  /** Where a sampled elevation came from: the elevation model on this device or the online tiles. */
  elevationSource?: "dem" | "online" | null;
}

export interface MapApi {
  flyTo(center: LngLat, zoom?: number, bearing?: number): void;
  fitBounds(b: [number, number, number, number]): void;
  renderedFeatures(): Array<{ datasetLogicalId: string; layerName: string; id: number; properties: Record<string, unknown> }>;
  resetNorth(): void;
  /** Current view as [west, south, east, north]. */
  bounds(): [number, number, number, number];
}

export interface WorkspaceState {
  transport: Transport;
  catalog: DataSetCatalog;
  projectId: string;
  revision: number;
  doc: ProjectDocument;
  readOnly: boolean;
  saveState: SaveState;
  saveMessage: string | null;
  panel: Panel | null;
  layersOpen: boolean;
  mode: Mode;
  predicate: "intersects" | "within";
  proximityM: number;
  selection: Selection | null;
  popup: PopupState | null;
  inspectorLayerId: string | null;
  cursor: LngLat | null;
  zoom: number;
  bearing: number;
  measure: MeasureState;
  announcement: string;
  commandOpen: boolean;
  mapApi: MapApi | null;
  /** Compiled user layers (style layer ids per project layer); transient. */
  styleLayers: UserLayerInfo[];
  missingDatasets: string[];
  mapReady: boolean;
  /** Phase 2: user datasets of this project by id (revision drives tile/data reloads). */
  datasets: Record<string, DatasetRecord>;
  tableDatasetId: string | null;
  detailsDatasetId: string | null;
  editing: EditingState | null;
  packageProgress: Record<string, PackageProgress>;
  /** Phase 3: recent analysis jobs of the project (newest first) and the ids whose outputs are
   * added to the map when they finish (submitted in this session). */
  jobs: JobRecord[];
  trackedJobs: string[];
  /** Phase 4: time-enabled layers without data in the current frame. */
  timeGaps: string[];
  /** Pixel values at a clicked point of a raster layer (identify reads the file, not the tiles). */
  rasterValues: { lngLat: LngLat; layerName: string; datasetId: string; values: PixelValues } | null;
  /** When set, the next map click goes here instead of identify (e.g. a control point). */
  pick: ((p: LngLat) => void) | null;
  /** Phase 5: the 3D scene (transient; GPU resources are dropped when it is switched off). */
  view3d: View3d;
  /** Phase 6: route, stops and the last chosen place drawn on the map (transient). */
  overlay: RouteOverlay;
  /** Phase 6: stops of the Directions panel (search results and map clicks add to it). */
  routeStops: Array<PlaceRef | null>;
  /** Phase 7: the chart filter applied to the map (transient; never saved). */
  crossFilter: CrossFilter | null;
  /** The loaded online, offline-area or custom basemap merged into the map style (transient). */
  baseStyle: BaseStyle | null;
  basemapStatus: BasemapStatus | null;
  /** The browser or webview reports a network connection. */
  network: boolean;
}

export interface PlaceRef {
  lon: number;
  lat: number;
  label: string;
}

export interface RouteOverlay {
  stops: PlaceRef[];
  legs: Array<{ shape: Array<[number, number]>; reachable: boolean }>;
  place: PlaceRef | null;
}

export interface View3d {
  enabled: boolean;
  /** Elevation source id for the terrain. */
  source: string | null;
  exaggeration: number;
  buildings: boolean;
}

export interface WorkspaceActions {
  update(fn: (doc: ProjectDocument) => ProjectDocument): void;
  setTree(fn: (nodes: LayerNode[]) => LayerNode[]): void;
  openPanel(p: Panel | null): void;
  togglePanel(p: Panel): void;
  setMode(m: Mode): void;
  announce(msg: string): void;
  escape(): boolean;
  set(partial: Partial<WorkspaceState>): void;
}

export type Workspace = StoreApi<WorkspaceState & WorkspaceActions>;

export function createWorkspace(init: {
  transport: Transport;
  catalog: DataSetCatalog;
  projectId: string;
  revision: number;
  doc: ProjectDocument;
  readOnly?: boolean;
}): Workspace {
  return createStore<WorkspaceState & WorkspaceActions>()((set, get) => ({
    ...init,
    readOnly: init.readOnly ?? false,
    saveState: "saved",
    saveMessage: null,
    panel: null,
    layersOpen: true,
    mode: "inspect",
    predicate: "intersects",
    proximityM: 100,
    selection: null,
    popup: null,
    inspectorLayerId: null,
    cursor: null,
    zoom: init.doc.views[0]?.zoom ?? 12,
    bearing: init.doc.views[0]?.bearing ?? 0,
    measure: { points: [], done: false },
    announcement: "",
    commandOpen: false,
    mapApi: null,
    styleLayers: [],
    missingDatasets: [],
    mapReady: false,
    datasets: {},
    tableDatasetId: null,
    detailsDatasetId: null,
    editing: null,
    packageProgress: {},
    jobs: [],
    trackedJobs: [],
    timeGaps: [],
    rasterValues: null,
    pick: null,
    view3d: { enabled: false, source: null, exaggeration: 1.5, buildings: true },
    overlay: { stops: [], legs: [], place: null },
    routeStops: [null, null],
    crossFilter: null,
    baseStyle: null,
    basemapStatus: null,
    network: true,
    update(fn) {
      const next = fn(get().doc);
      if (next === get().doc) return;
      set({ doc: next, saveState: get().readOnly ? "saved" : "dirty" });
    },
    setTree(fn) {
      get().update((d) => ({ ...d, layerTree: fn(d.layerTree) }));
    },
    openPanel(p) {
      set({ panel: p });
    },
    togglePanel(p) {
      set({ panel: get().panel === p ? null : p });
    },
    setMode(m) {
      set({ mode: m, measure: { points: [], done: false }, popup: m === "inspect" ? get().popup : null });
      if (m !== "inspect") get().announce(`${MODE_LABEL[m]} mode. Press Escape to exit.`);
    },
    announce(msg) {
      set({ announcement: msg });
    },
    /** Escape closes the innermost thing: command search, drawing mode, popup, then panel. */
    escape() {
      const s = get();
      if (s.commandOpen) return set({ commandOpen: false }), true;
      if (s.pick) return set({ pick: null }), true;
      if (s.rasterValues) return set({ rasterValues: null }), true;
      if (s.mode !== "inspect") {
        set({ mode: "inspect", measure: { points: [], done: false } });
        if (s.mode.startsWith("edit-")) {
          s.announce("Editing tool closed.");
          return true;
        }
        s.announce("Back to inspect mode.");
        return true;
      }
      if (s.popup) return set({ popup: null }), true;
      if (s.panel) return set({ panel: null }), true;
      return false;
    },
    set(partial) {
      set(partial);
    },
  }));
}

export function useWs<T>(ws: Workspace, sel: (s: WorkspaceState & WorkspaceActions) => T): T {
  return useStore(ws, sel);
}

/**
 * Debounced transactional autosave. Saves are serialized; a change made while a save is in
 * flight triggers another save with the new base revision. Returns `flush` for close/unload.
 */
export function startAutosave(ws: Workspace, delayMs = 700): { flush: () => Promise<void>; stop: () => void } {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let inFlight: Promise<void> | null = null;
  let again = false;

  const save = async (): Promise<void> => {
    const s = ws.getState();
    if (s.readOnly || s.saveState === "saved" || s.saveState === "conflict") return;
    if (inFlight) {
      again = true;
      return inFlight;
    }
    const doc = s.doc;
    ws.setState({ saveState: "saving" });
    inFlight = (async () => {
      try {
        const rev = await s.transport.saveProject(s.projectId, doc, s.revision);
        const changedMeanwhile = ws.getState().doc !== doc;
        ws.setState({ revision: rev, saveState: changedMeanwhile ? "dirty" : "saved", saveMessage: null });
        if (changedMeanwhile) again = true;
      } catch (e) {
        if (e instanceof ConflictError) {
          ws.setState({ saveState: "conflict", saveMessage: "This project changed elsewhere. Reload to continue." });
          ws.getState().announce("Save conflict: this project changed elsewhere.");
        } else {
          ws.setState({ saveState: "error", saveMessage: String(e instanceof Error ? e.message : e) });
        }
      } finally {
        inFlight = null;
      }
      if (again) {
        again = false;
        await save();
      }
    })();
    return inFlight;
  };

  const unsub = ws.subscribe((state, prev) => {
    if (state.doc !== prev.doc && !state.readOnly) {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => void save(), delayMs);
    }
  });
  return {
    flush: async () => {
      if (timer) clearTimeout(timer);
      timer = null;
      await save();
      if (inFlight) await inFlight;
    },
    stop: () => {
      unsub();
      if (timer) clearTimeout(timer);
    },
  };
}
