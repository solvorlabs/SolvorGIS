// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="./geojson.d.ts" />
/**
 * Phase 2 user data: types mirrored from `solvor-workspace-data` (serde camelCase) and the
 * transport sub-interface both hosts implement (desktop: Tauri commands; hosted: web API).
 */
import type { ServiceSource } from "@solvor/contracts";

export type FieldType = "integer" | "real" | "text" | "boolean" | "date" | "datetime";

export interface FieldDef {
  name: string;
  type: FieldType;
}

export interface LineageStep {
  op: string;
  at: string;
  detail?: Record<string, unknown>;
}

export interface RasterInfo {
  sha256: string;
  bytes: number;
  width: number;
  height: number;
  bands: number;
  dataType: string;
  nodata: number | null;
  resolution: [number, number];
  stats: [number, number][];
}

export interface RefreshState {
  mode: "manual" | "interval" | "daily";
  intervalMinutes?: number | null;
  dailyAt?: string | null;
  utcOffsetMinutes?: number;
  lastAttempt?: string | null;
  lastSuccess?: string | null;
  lastStatus?: string | null;
  lastError?: string | null;
  verifiedRevision?: number | null;
}

export interface SourceDef {
  kind: "wfs" | "ogcapi" | "rest" | "stac";
  url: string;
  params: Record<string, unknown>;
  refresh: RefreshState;
  readOnly: boolean;
}

export interface DatasetRecord {
  id: string;
  name: string;
  kind: "vector" | "raster";
  geometryType: string;
  epsg: number | null;
  crsWkt: string;
  crsName: string;
  fields: FieldDef[];
  revision: number;
  featureCount: number;
  bbox: [number, number, number, number] | null;
  lineage: LineageStep[];
  source: SourceDef | null;
  raster: RasterInfo | null;
  createdAt: string;
  updatedAt: string;
}

export interface Issue {
  row: number | null;
  field: string | null;
  severity: "error" | "warning";
  message: string;
}

export interface CrsInfo {
  epsg: number | null;
  name: string;
  wkt: string;
  method: string;
  confidence: number | null;
}

export interface LayerProbe {
  key: string;
  path: string;
  layer: string;
  driver: string;
  geometryType: string;
  featureCount: number | null;
  crs: CrsInfo | null;
  bbox: [number, number, number, number] | null;
  fields: FieldDef[];
  sourceFields: string[];
  sample: Record<string, unknown>[];
  checked: number;
  emptyGeometries: number;
  invalidGeometries: number;
  tabular: { columns: string[]; xColumn: string | null; yColumn: string | null; wktColumn: string | null } | null;
  destination: string;
  encoding: string | null;
}

export interface RasterProbe {
  key: string;
  path: string;
  driver: string;
  width: number;
  height: number;
  bands: number;
  dataType: string;
  nodata: number | null;
  crs: CrsInfo | null;
  bbox: [number, number, number, number] | null;
  resolution: [number, number];
  isCog: boolean;
  overviews: number;
  compression: string | null;
  dates: string[];
  destination: string;
}

export interface ProbeReport {
  source: string;
  bytes: number;
  layers: LayerProbe[];
  rasters: RasterProbe[];
  issues: Issue[];
}

export interface ProbeResult {
  uploadId: string;
  report: ProbeReport;
}

export interface ImportOptions {
  key: string;
  name?: string;
  crs?: string;
  xColumn?: string;
  yColumn?: string;
  wktColumn?: string;
  aoi?: [number, number, number, number];
}

export interface ImportResult {
  dataset: DatasetRecord;
  read: number;
  imported: number;
  skipped: number;
  issues: Issue[];
  moreIssues: number;
  seconds: number;
}

export interface Cursor {
  value: unknown;
  fid: number;
}

export interface TableRow {
  fid: number;
  properties: Record<string, unknown>;
  geometryType: string | null;
  bbox: [number, number, number, number] | null;
  geometry?: GeoJSON.Geometry;
}

export interface TablePage {
  rows: TableRow[];
  next: Cursor | null;
  total: number | null;
  revision: number;
}

export interface TableRequest {
  filter?: string;
  sort?: string;
  desc?: boolean;
  after?: Cursor | null;
  limit?: number;
  fids?: number[];
  /** Include exact geometries (EPSG:4326) in rows. */
  geometry?: boolean;
}

export interface SpatialFilter {
  geometry: GeoJSON.Geometry;
  predicate: "intersects" | "within" | "dwithin";
  distanceM?: number;
}

export interface SelectRequest {
  filter?: string;
  spatial?: SpatialFilter;
  limit?: number;
}

export interface SelectResult {
  ids: number[];
  truncated: boolean;
  candidates: number;
  revision: number;
}

export type EditOp =
  | { op: "setValues"; changes: { fid: number; values: Record<string, unknown> }[] }
  | { op: "addField"; name: string; type: FieldType }
  | { op: "deleteField"; name: string }
  | { op: "calculate"; field: string; expression: string; fids?: number[] | null; createType?: FieldType | null }
  | { op: "create"; features: { geometry: GeoJSON.Geometry; properties?: Record<string, unknown> }[]; allowInvalid?: boolean }
  | { op: "delete"; fids: number[] }
  | { op: "setGeometry"; changes: { fid: number; geometry: GeoJSON.Geometry }[]; allowInvalid?: boolean }
  | { op: "translate"; fids: number[]; dxM: number; dyM: number }
  | { op: "split"; fid: number; line: GeoJSON.Geometry }
  | { op: "merge"; fids: number[]; keep?: number }
  | { op: "explode"; fid: number }
  | { op: "repair"; fids?: number[] | null }
  | { op: "simplify"; fids?: number[] | null; toleranceM: number };

export type EditRequest = EditOp & { baseRevision: number };

export interface EditOutcome {
  dataset: DatasetRecord;
  label: string;
  changed: number[];
  created: number[];
  deleted: number[];
  invalid: { fid: number; reason: string }[];
}

export interface HistoryEntry {
  seq: number;
  dataset: string;
  revision: number;
  label: string;
  state: "done" | "undone";
  createdAt: string;
  features: number;
}

export interface RefreshOutcome {
  status: "updated" | "not_modified" | "failed" | "rate_limited";
  message: string;
  dataset: DatasetRecord;
  retryAfterSeconds: number | null;
}

export type ExportFormat = "gpkg" | "geojson" | "shapefile" | "csv" | "kml" | "parquet" | "fgb" | "xlsx" | "geotiff";

export interface PackageRequest {
  name: string;
  bbox: [number, number, number, number];
  minZoom: number;
  maxZoom: number;
  project: unknown;
  userLayers: string[];
  includeImagery: boolean;
}

export interface EstimateEntry {
  path: string;
  role: string;
  bytes: number;
  exact: boolean;
  tiles: number | null;
}

export interface Estimate {
  entries: EstimateEntry[];
  totalBytes: number;
  tiles: number;
  coverage: { bbox: [number, number, number, number]; minZoom: number; maxZoom: number };
  warnings: string[];
}

export interface ManifestEntry {
  path: string;
  sha256: string;
  bytes: number;
  role: string;
}

export interface Manifest {
  schemaVersion: number;
  id: string;
  name: string;
  createdAt: string;
  coverage: { bbox: [number, number, number, number]; minZoom: number; maxZoom: number };
  dataSet: { id: string; version: string };
  entries: ManifestEntry[];
  attribution: string[];
  totalBytes: number;
}

export interface PackageProgress {
  id: string;
  name?: string;
  doneBytes: number;
  totalBytes: number;
  filesDone: number;
  filesTotal: number;
  state: "downloading" | "paused" | "done" | "error";
  message?: string;
  projectId?: string;
  /** On completion: bytes kept from an interrupted earlier attempt, and bytes already on the device. */
  resumedFromBytes?: number;
  reusedBytes?: number;
}

export interface InstalledPackage {
  id: string;
  name: string;
  bytes: number;
  sharedBytes: number;
  installedAt: string;
  projectId: string | null;
  coverage: Manifest["coverage"];
}

export interface StorageInfo {
  workspace: string;
  blobBytes: number;
  blobFiles: number;
  packages: { packages: InstalledPackage[]; logicalBytes: number; storeBytes: number; storeFiles: number };
  offline: boolean;
}

/** Device-side package management (desktop). */
export interface PackageApi {
  fetch(url: string): Promise<{ manifest: Manifest; filesBase: string; alreadyOnDevice: number }>;
  download(url: string): Promise<{ id: string }>;
  pause(id: string): Promise<boolean>;
  list(): Promise<StorageInfo["packages"]>;
  remove(id: string): Promise<{ freedBytes: number }>;
  verify(id: string): Promise<ManifestEntry[]>;
  repair(id: string): Promise<unknown>;
  exportFile(id: string): Promise<{ path: string; bytes: number }>;
  importFile(file: File): Promise<{ projectId: string; manifest: Manifest }>;
  buildFile(projectId: string, req: PackageRequest): Promise<{ path: string; bytes: number }>;
  storage(): Promise<StorageInfo>;
  cleanup(): Promise<{ freedBytes: number }>;
  onProgress(cb: (p: PackageProgress) => void): () => void;
}

export interface HostedPackage {
  token: string;
  manifest: Manifest;
  manifestUrl: string;
  containerUrl: string;
}

export type ServiceKind = "wms" | "wfs" | "ogcapi" | "rest" | "stac" | "xyz" | "vectortiles" | "pmtiles" | "tilejson";

/** Capabilities summary returned by `capabilities` (fields present depend on the service type). */
export interface ServiceCapabilities {
  title?: string;
  layers?: Array<{ name: string; title: string; crs?: string[] }>;
  types?: Array<{ name: string; title: string }>;
  collections?: Array<{ id: string; title: string }>;
  mapping?: { itemsPath: string; lonField: string | null; latField: string | null; idField: string | null; geometryField: string | null };
  items?: number;
  kind?: string;
  vectorLayers?: string[];
  stac?: boolean;
}

export interface UserDataApi {
  list(projectId: string): Promise<DatasetRecord[]>;
  get(projectId: string, id: string): Promise<DatasetRecord>;
  upload(files: File[]): Promise<ProbeResult>;
  import(projectId: string, uploadId: string, options: ImportOptions): Promise<ImportResult>;
  probeUrl(projectId: string, url: string): Promise<{ report: ProbeReport }>;
  importUrl(projectId: string, url: string, options: ImportOptions): Promise<ImportResult>;
  copyPublic(projectId: string, logicalId: string, name?: string): Promise<{ dataset: DatasetRecord }>;
  rename(projectId: string, id: string, name: string): Promise<DatasetRecord>;
  remove(projectId: string, id: string): Promise<void>;
  geojsonUrl(projectId: string, id: string, revision: number, filter?: string): string;
  tileUrl(projectId: string, id: string, revision: number): string;
  table(projectId: string, id: string, req: TableRequest): Promise<TablePage>;
  select(projectId: string, id: string, req: SelectRequest): Promise<SelectResult>;
  edit(projectId: string, id: string, req: EditRequest): Promise<EditOutcome>;
  undo(projectId: string, id: string, baseRevision: number): Promise<EditOutcome>;
  redo(projectId: string, id: string, baseRevision: number): Promise<EditOutcome>;
  history(projectId: string, id: string): Promise<HistoryEntry[]>;
  validate(projectId: string, id: string): Promise<{ fid: number; reason: string }[]>;
  reproject(projectId: string, id: string, target: string, name?: string): Promise<DatasetRecord>;
  exportLayer(projectId: string, id: string, format: ExportFormat, crs?: string): Promise<{ message: string; path?: string }>;
  refresh(projectId: string, id: string): Promise<RefreshOutcome>;
  refreshDue(projectId: string): Promise<RefreshOutcome[]>;
  schedule(projectId: string, id: string, s: RefreshState): Promise<DatasetRecord>;
  capabilities(kind: ServiceKind, url: string): Promise<ServiceCapabilities>;
  addService(projectId: string, body: Record<string, unknown>): Promise<{ source?: ServiceSource; dataset?: DatasetRecord }>;
  stacSearch(url: string, query: Record<string, unknown>): Promise<{ items: Array<Record<string, unknown>> }>;
  estimate(projectId: string, req: PackageRequest): Promise<Estimate>;
  /** Hosted: build a package on the server for download by link or file. */
  buildPackage?(projectId: string, req: PackageRequest): Promise<HostedPackage>;
  listPackages?(projectId: string): Promise<Array<{ token: string; name: string; totalBytes: number; createdAt: string; manifestUrl: string; containerUrl: string }>>;
  /** Desktop: package download/install and storage. */
  packages?: PackageApi;
  /** Desktop: probe files dropped from the operating system (paths). */
  probePaths?(paths: string[]): Promise<ProbeResult>;
  /** Phase 3: analysis jobs, chains and recipes. */
  jobs?: JobsApi;
}

// ------------------------------------------------------------------ Phase 3: analysis jobs

export interface ToolParam {
  name: string;
  label: string;
  type: "number" | "integer" | "boolean" | "select" | "text" | "field" | "fields" | "aggregates";
  unit?: string;
  default?: unknown;
  options?: Array<{ value: string; label: string }>;
  /** For field pickers: the input whose fields are offered. */
  of?: string;
  optional?: boolean;
}

export interface ToolInput {
  name: string;
  label: string;
  geometry: "point" | "line" | "polygon" | "any" | "table";
  optional?: boolean;
}

export interface ToolDef {
  tool: string;
  group: string;
  title: string;
  description: string;
  inputs: ToolInput[];
  params: ToolParam[];
  /** Policy options the tool may ask for (invalid, boundary, collapse, duplicates, prefix). */
  options: string[];
}

export type InputRef =
  | { kind: "dataset"; id: string; revision?: number; name?: string }
  | { kind: "public"; logicalId: string; version?: string }
  | { kind: "step"; step: number };

export interface AnalysisSpec {
  tool: string;
  options?: Record<string, unknown>;
  [param: string]: unknown;
}

export interface JobErrorInfo {
  code: string;
  message: string;
  action?: string;
  retryable?: boolean;
  param?: string;
  choices?: Array<{ value: string; label: string }>;
}

export type JobState = "queued" | "running" | "cancel_requested" | "cancelled" | "failed" | "succeeded";

export interface JobRecord {
  id: string;
  project: string;
  chain: string | null;
  step: number | null;
  dependsOn: string[];
  class: "interactive" | "slow";
  state: JobState;
  spec: AnalysisSpec;
  progress: { done: number; total: number | null; stage: string };
  error: JobErrorInfo | null;
  result: {
    outputs: string[];
    outputName: string;
    kind: string;
    featureCount: number;
    digest: string;
    engine: string;
    workingCrs: string;
    stats: Record<string, unknown>;
    warnings: string[];
    seconds: number;
  } | null;
  generation: number;
  attempts: number;
  createdAt: string;
  startedAt: string | null;
  finishedAt: string | null;
}

export interface RecipeRecord {
  id: string;
  name: string;
  definition: { steps: Array<{ spec: AnalysisSpec; class: string; dependsOn: number[] }>; maxParallel: number; engine: string; digests: Array<string | null> };
  createdAt: string;
}

export interface Unresolved {
  step: number;
  input: string;
  message: string;
  key: string;
  choices: Array<{ value: string; label: string }>;
}

export interface SubmitBody {
  name?: string;
  maxParallel?: number;
  steps: Array<{ spec: AnalysisSpec; dependsOn?: number[] }>;
}

export interface ReplayResult {
  unresolved?: Unresolved[];
  chain?: { id: string };
  jobs?: JobRecord[];
  expectedDigests?: Array<string | null>;
  sameEngine?: boolean;
}

export interface JobsApi {
  tools(): Promise<ToolDef[]>;
  submit(projectId: string, body: SubmitBody): Promise<{ chain: { id: string }; jobs: JobRecord[] }>;
  list(projectId: string, limit?: number): Promise<JobRecord[]>;
  get(id: string): Promise<JobRecord>;
  cancel(id: string): Promise<JobRecord>;
  retry(id: string): Promise<JobRecord>;
  recipes(projectId: string): Promise<RecipeRecord[]>;
  saveRecipe(projectId: string, name: string, chainId: string): Promise<RecipeRecord>;
  replay(id: string, resolutions?: Record<string, string>): Promise<ReplayResult>;
  deleteRecipe(id: string): Promise<void>;
}

export const JOB_ACTIVE: JobState[] = ["queued", "running", "cancel_requested"];

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** Map an error from either transport to a message. */
/** Readable error text: the message plus the host's suggested next step, when it gives one. */
export function errorText(e: unknown): string {
  if (!(e instanceof Error)) return String(e);
  const action = (e as Error & { action?: string }).action;
  return action && !e.message.includes(action) ? `${e.message}. ${action}` : e.message;
}
