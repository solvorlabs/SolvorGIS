/**
 * Transport boundary between the shared workspace UI and its host.
 * Desktop: typed Tauri commands + the `solvor://` protocol. Hosted: the web API.
 * Forced offline is enforced here: an offline transport never constructs network URLs.
 */
import type { DataSetCatalog, FeatureQuery, ProjectDocument } from "@solvor/contracts";
import type { UserDataApi } from "./data";

export interface StoredProject {
  id: string;
  revision: number;
  document: ProjectDocument;
  recoveredFromRevision?: number | null;
  migratedFrom?: number[];
  /** Saved by a newer app (its project format): opens read-only, saves are refused. */
  newerSchema?: number | null;
  /** Desktop: the catalog this project resolves against (an installed offline package). */
  catalog?: DataSetCatalog;
  dataSetTrust?: "signed" | "package";
}

export interface ProjectSummary {
  id: string;
  name: string;
  revision: number;
  updatedAt: string;
}

export interface QueryResult {
  datasetLogicalId: string;
  ids: number[];
  truncated: boolean;
  candidates: number;
  millis: number;
}

export interface FeatureRecord {
  id: number;
  properties: Record<string, string | number | boolean | null>;
  bbox: [number, number, number, number] | null;
}

export interface Publication {
  token: string;
  path: string;
  url: string;
  revision: number;
  title?: string;
  createdAt?: string;
  revokedAt?: string | null;
  excludedLayers?: string[];
}

/** A typed error from either host (`code` follows the shared SolvorError contract). */
export class HostError extends Error {
  constructor(
    public code: string,
    message: string,
    public action?: string,
  ) {
    super(message);
    this.name = "HostError";
  }
}

/** Raised by `saveProject` when the base revision is stale. */
export class ConflictError extends Error {
  constructor(message = "This project was changed elsewhere.") {
    super(message);
    this.name = "ConflictError";
  }
}

export interface Transport {
  readonly kind: "local" | "hosted";
  readonly offline: boolean;
  readonly capabilities: { publish: boolean; snapshot: boolean; accounts: boolean };
  /** URL of a data set file (`osm-delft.pmtiles`, `glyphs/{fontstack}/{range}.pbf`, …) or host resource. */
  resourceUrl(path: string): string;
  catalog(): Promise<DataSetCatalog>;
  listProjects(): Promise<ProjectSummary[]>;
  createProject(document: ProjectDocument): Promise<StoredProject>;
  openProject(id: string): Promise<StoredProject>;
  /** Transactional save; resolves to the new revision or rejects with ConflictError. */
  saveProject(id: string, document: ProjectDocument, baseRevision: number): Promise<number>;
  deleteProject(id: string): Promise<void>;
  queryFeatures(q: FeatureQuery): Promise<QueryResult>;
  getFeatures(datasetLogicalId: string, ids: number[]): Promise<FeatureRecord[]>;
  sampleElevation(points: [number, number][]): Promise<Array<number | null>>;
  publish?(projectId: string, revision: number, title: string): Promise<Publication>;
  listPublications?(projectId: string): Promise<Publication[]>;
  unpublish?(token: string): Promise<void>;
  /** Desktop: save a ready-to-publish snapshot for publishing when back online. */
  saveSnapshot?(projectId: string): Promise<string>;
  /** Phase 2: user datasets, services, packages. */
  data?: UserDataApi;
  // Phase 0 proof hooks (desktop only)
  sampleMemory(): Promise<unknown>;
  hostStats(): Promise<unknown>;
  report(report: unknown): Promise<void>;
}

export interface ProofScenario {
  mode: "online" | "offline";
  view: { center: [number, number]; zoom: number };
  /** `https://...` for direct webview range reads, or `pack:<id>` for verified local bytes. */
  pmtiles: string;
  rasters: Record<string, { source: string; kind: "rgb" | "dem" }>;
  /** Terrain probe location with a known elevation range (metres). */
  terrainProbe: { lngLat: [number, number]; minM: number; maxM: number };
  benchPackId?: string;
  traceSeconds?: number;
}
