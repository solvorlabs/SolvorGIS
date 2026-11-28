// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="./geojson.d.ts" />
/**
 * Phase 2 user data: types mirrored from `solvor-workspace-data` (serde camelCase) and the
 * transport sub-interface both hosts implement (desktop: Tauri commands; hosted: web API).
 */
import type { Condition, ServiceSource } from "@solvor/contracts";
import type { PrintBasemap } from "./printBasemap";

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
  /** Band descriptions (B04, SCL, ST_B10…); empty strings when the file has none. */
  bandNames?: string[];
  /** Per band [scale, offset] from stored to physical values. */
  scaleOffset?: [number, number][];
  /** Per band [2 %, 98 %] percentiles of stored values (default display stretch). */
  percentiles?: [number, number][];
  unit?: string;
}

/** Validity time of a dataset, in UTC (decision 0019). */
export interface TimeInfo {
  start?: string;
  end?: string;
  /** Row start-time field; `endField` the exclusive row end. */
  field?: string;
  endField?: string;
  product: "observation" | "forecast" | "reanalysis" | "imagery" | "derived";
  issued?: string;
  label?: string;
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
  kind: "wfs" | "ogcapi" | "rest" | "stac" | "ncei" | "openmeteo";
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
  time?: TimeInfo | null;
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
  /** Where the data came from (provider, URL…), kept in the dataset's lineage. */
  provenance?: Record<string, unknown>;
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
  /** Phase 6 whole-region products (default: included). */
  includeSearch?: boolean;
  includeRouting?: boolean;
  includePopulation?: boolean;
  /** The online basemap, downloaded for the area when the package is built (an offline area). */
  basemap?: {
    kind: "street" | "satellite" | "terrain";
    provider: string;
    name: string;
    maxzoom: number;
    styleUrl?: string;
    tiles?: string[];
    dem?: { tiles: string[]; maxzoom: number };
    limits: { maxTiles: number; maxBytes: number; parallel: number };
  };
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
  tileUrl(projectId: string, id: string, revision: number, style?: RasterStyleQuery): string;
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
  stacSearch(url: string, query: Record<string, unknown>): Promise<{ items: Array<Record<string, unknown>>; footprints?: StacFootprint[]; pages?: number }>;
  estimate(projectId: string, req: PackageRequest): Promise<Estimate>;
  /** Hosted: build a package on the server for download by link or file. */
  buildPackage?(projectId: string, req: PackageRequest): Promise<HostedPackage>;
  listPackages?(projectId: string): Promise<Array<{ token: string; name: string; totalBytes: number; createdAt: string; manifestUrl: string; containerUrl: string }>>;
  /** Desktop: package download/install and storage. */
  packages?: PackageApi;
  /** Desktop: signed tool packs (the routing worker), installed from local media. */
  tools?: {
    list(): Promise<{ tools: Array<{ id: string; version: string; verified: boolean; versions: string[] }>; platform: string }>;
    importFile(file: File): Promise<{ tool: { id: string; version: string; previous?: string | null } }>;
  };
  /** Desktop: probe files dropped from the operating system (paths). */
  probePaths?(paths: string[]): Promise<ProbeResult>;
  /** Phase 3: analysis jobs, chains and recipes. */
  jobs?: JobsApi;
  /** Phase 4: imagery, pixel values, time, weather, georeferencing. */
  eo?: EoApi;
  /** Phase 6: place search, coordinates and routing. */
  location?: LocationApi;
  /** Phase 7: field summaries, chart aggregates, and print-layout preview and export. */
  cartography?: CartographyApi;
  /** Basemap files stored with the project: tile files the user brought and offline areas. */
  basemaps?: BasemapFilesApi;
}

/** A tile file stored with a project (an imported PMTiles/MBTiles file or a downloaded area). */
export interface BasemapFile {
  fileId: string;
  tileType: "vector" | "raster";
  /** mvt, png, jpg or webp. */
  format: string;
  schema: "openmaptiles" | "protomaps" | "other";
  minzoom: number;
  maxzoom: number;
  bounds: [number, number, number, number];
  bytes: number;
  tiles: number;
  /** A saved MapLibre style (style.json with fonts and sprite) is part of the file set. */
  hasStyle: boolean;
  name?: string;
  attribution?: string;
}

/** Download part of an online basemap for use without a network. */
export interface OfflineDownloadRequest {
  /** Progress events carry this id. */
  jobId: string;
  kind: "street" | "satellite" | "terrain";
  provider: string;
  bbox: [number, number, number, number];
  minzoom: number;
  maxzoom: number;
  /** Street and terrain: the MapLibre style whose vector source is downloaded (with fonts and sprite). */
  styleUrl?: string;
  /** Satellite: raster tile URL template. */
  tiles?: string[];
  /** Terrain: elevation tiles (Terrarium PNG). */
  dem?: { tiles: string[]; maxzoom: number };
  limits: { maxTiles: number; maxBytes: number; parallel: number };
}

export interface BasemapProgress {
  jobId: string;
  state: "downloading" | "writing" | "done" | "error" | "cancelled";
  doneTiles: number;
  totalTiles: number;
  bytes: number;
  message?: string;
}

export interface BasemapFilesApi {
  /** URL of a file in a stored basemap (`""` gives the folder URL ending in "/"). */
  fileUrl(projectId: string, fileId: string, file: string): string;
  /** Store a PMTiles or MBTiles file (MBTiles are converted to PMTiles). */
  importFile(projectId: string, file: File): Promise<BasemapFile>;
  remove(projectId: string, fileId: string): Promise<void>;
  /** Desktop: download an area of an online basemap. */
  download?(projectId: string, req: OfflineDownloadRequest): Promise<BasemapFile>;
  cancel?(jobId: string): Promise<void>;
  onProgress?(cb: (p: BasemapProgress) => void): () => void;
}

// ------------------------------------------------------------------ Phase 7: cartography, charts, print


/** The layer a summary or chart reads. */
export type CartoSource = { kind: "public"; logicalId: string } | { kind: "dataset"; id: string };

export interface FieldSummary {
  field: string;
  kind: "numeric" | "text" | "empty" | string;
  rows: number;
  count: number;
  nulls: number;
  min?: number;
  max?: number;
  mean?: number;
  distinct: number;
  /** Most common values (string form) with counts, largest first. */
  categories: Array<[string, number]>;
  /** Sorted numeric values used for classification (all of them, or a sample). */
  sample: number[];
  /** True when `sample` is a sample of the values rather than all of them. */
  sampled: boolean;
  /** True when the scan stopped at the row limit. */
  truncated: boolean;
}

export interface AggregateRequest {
  type: "bar" | "line" | "histogram";
  field: string;
  valueOp?: "count" | "sum" | "mean" | "min" | "max";
  valueField?: string;
  bins?: number;
  limit?: number;
  filter?: Condition[];
  fids?: number[];
  bbox?: [number, number, number, number];
}

export interface AggregateRow {
  key: string;
  label: string;
  count: number;
  value?: number;
  /** The filter that selects this bar's features (what a click applies to the map). */
  conditions: Condition[];
}

export interface Aggregate {
  rows: AggregateRow[];
  total: number;
  nulls: number;
  other: number;
  valueOp: string;
  valueField?: string;
  truncated: boolean;
}

export interface RenderReport {
  labelsPlaced: number;
  labelsSkipped: number;
  legendTruncated: boolean;
  shapes: number;
  images: number;
  scaleBar: string | null;
}

export interface SceneInfo {
  layout: string;
  scale: number;
  zoom: number;
  boundsWgs84: [number, number, number, number];
  attribution: string[];
  layers: string[];
  skipped: string[];
  warnings: string[];
  features: number;
  projectRevision: number;
  dataSet: string;
}

export interface LayoutPreview {
  dataUrl: string;
  digest: string;
  report: RenderReport;
  info: SceneInfo;
  pageMm: [number, number];
  dpi: number;
}

export type MapExportFormat = "pdf" | "svg" | "png" | "jpeg" | "geotiff";

export interface LayoutExportRequest {
  format: MapExportFormat;
  dpi?: number;
  quality?: number;
  transparent?: boolean;
}

export interface LayoutExportResult {
  message: string;
  path?: string;
  fileName: string;
  digest?: string;
  width?: number;
  height?: number;
}

export interface CartographyApi {
  summary(projectId: string, source: CartoSource, field: string, opts?: { filter?: Condition[]; normalizeBy?: string }): Promise<FieldSummary>;
  aggregate(projectId: string, source: CartoSource, req: AggregateRequest): Promise<Aggregate>;
  /** `document`: render unsaved edits; omitted, the saved project is used. */
  /** `basemap`: the on-screen basemap rendered for the frame (online, offline area or custom). */
  preview(projectId: string, layoutId: string, dpi: number, document?: unknown, basemap?: PrintBasemap | null): Promise<LayoutPreview>;
  exportLayout(projectId: string, layoutId: string, req: LayoutExportRequest, document?: unknown, basemap?: PrintBasemap | null): Promise<LayoutExportResult>;
  /** Hand a generated text file (style, legend) to the user: a download, or the export folder. */
  saveFile(name: string, mime: string, text: string): Promise<{ message: string; path?: string }>;
}

// ------------------------------------------------------------------ Phase 6: search, routing, population

export type TravelMode = "car" | "walk" | "bike";
export type Objective = "fastest" | "shortest";

export interface LocationInfo {
  datasetId: string;
  datasetVersion: string;
  region: string;
  search: { region: string; bbox: [number, number, number, number]; osmRevision: string; osmTimestamp: string } | null;
  routing: {
    region: string;
    bbox: [number, number, number, number];
    bufferM: number;
    osmRevision: string;
    osmTimestamp: string;
    valhalla: string;
    modes: TravelMode[];
    objectives: Objective[];
    timeModel: string;
    limits: { stops: number; optimizeStops: number; exactOptimizeFree: number; matrixSide: number; matrixChunk: number };
  } | null;
  population: {
    logicalId: string;
    product: string;
    units: string;
    licence: string;
    attribution: string;
    resolution: string;
    defaultYear: number;
    years: Array<{ year: number; fields: Array<{ id: string; label: string }> }>;
  } | null;
  missing: Array<{ product: string; reason: string }>;
}

export interface SearchHit {
  id: number;
  kind: "place" | "poi" | "address" | "street" | "admin";
  class: string;
  category: string;
  name: string;
  label: string;
  context: string;
  matched: string;
  matchQuality: number;
  score: number;
  partial?: string;
  aliases: Array<{ key: string; value: string }>;
  street?: string;
  housenumber?: string;
  postcode?: string;
  city?: string;
  lon: number;
  lat: number;
  bbox: [number, number, number, number];
  distanceM?: number;
  feature?: { layer: string; id: number };
  provenance: { source: string; licence: string; osmType: string; osmId: number; url: string; revision: string; timestamp: string; datasetVersion: string };
}

export interface SearchResult {
  query: string;
  parsed: { words: string[]; housenumber?: string; postcode?: string; category?: string };
  hits: SearchHit[];
  coverage: { region: string; bbox: [number, number, number, number]; inside?: boolean };
  message?: string;
}

export interface ReverseResult {
  lon: number;
  lat: number;
  coverage: { region: string; bbox: [number, number, number, number]; inside?: boolean };
  admin: Array<{ id: number; name: string; level: number; category: string; bbox: [number, number, number, number]; feature?: { layer: string; id: number } }>;
  nearest: Array<SearchHit & { distance: number; units: string }>;
  rankedBy: string;
  radiusM: number;
  category?: string;
  message?: string;
}

export interface CoordCandidate {
  lon: number;
  lat: number;
  format: string;
  interpretation: string;
  conversion?: string;
  shiftM?: number;
  display: { decimal: string; dms: string; utm: string };
}

export interface CoordParse {
  input: string;
  candidates: CoordCandidate[];
  ambiguous: boolean;
  note?: string;
}

export interface RouteStop {
  lon: number;
  lat: number;
  name?: string;
}

export interface RouteLeg {
  from: number;
  to: number;
  reachable: boolean;
  distanceM?: number;
  timeS?: number;
  minutes?: number;
  shape: Array<[number, number]>;
  reason?: string;
}

export interface RouteResult {
  mode: TravelMode;
  objective: Objective;
  costing: string;
  timeModel: string;
  legs: RouteLeg[];
  reachable: boolean;
  distanceM: number;
  timeS: number;
  minutes: number;
  unreachableLegs: number;
  data: { source: string; osmRevision: string; osmTimestamp: string; graphVersion: string; valhalla: string; region: string };
  warnings: string[];
}

export interface OptimizeResult {
  order: number[];
  method: "exact" | "heuristic";
  methodNote: string;
  metric: "seconds" | "metres";
  costBefore: number;
  costAfter: number;
  improved: boolean;
  route: RouteResult;
}

export interface LocationApi {
  info(projectId: string): Promise<LocationInfo>;
  search(projectId: string, q: { q: string; near?: [number, number]; limit?: number; kinds?: string[]; radiusM?: number }): Promise<SearchResult>;
  reverse(
    projectId: string,
    q: { lon: number; lat: number; kinds?: string[]; category?: string; radiusM?: number; limit?: number; units?: "m" | "km" | "mi"; by?: "route"; mode?: TravelMode; objective?: Objective },
  ): Promise<ReverseResult>;
  coordinates(text: string, datum?: "wgs84" | "etrs89" | "ed50"): Promise<CoordParse | null>;
  route(projectId: string, req: { stops: RouteStop[]; mode: TravelMode; objective: Objective }): Promise<RouteResult>;
  optimize(projectId: string, req: { stops: RouteStop[]; mode: TravelMode; objective: Objective; keepFirst: boolean; keepLast: boolean }): Promise<OptimizeResult>;
}

/** "12 min" / "1 h 05 min". */
export function formatMinutes(min: number): string {
  if (!Number.isFinite(min)) return "—";
  if (min < 60) return `${min < 10 ? min.toFixed(1) : Math.round(min)} min`;
  const h = Math.floor(min / 60);
  return `${h} h ${String(Math.round(min - h * 60)).padStart(2, "0")} min`;
}

/** "850 m" / "12.4 km". */
export function formatDistance(m: number): string {
  if (!Number.isFinite(m)) return "—";
  return m < 1000 ? `${Math.round(m)} m` : `${(m / 1000).toFixed(m < 10_000 ? 2 : 1)} km`;
}

// ------------------------------------------------------------------ Phase 4: imagery, time, weather

/** Display style of a raster layer as tile query values (never changes stored values). */
export interface RasterStyleQuery {
  bands?: number[];
  stretch?: Array<[number, number]>;
  colormap?: string;
}

export function rasterStyleQuery(s?: RasterStyleQuery): string {
  if (!s) return "";
  const q: string[] = [];
  if (s.bands && (s.bands.length === 1 || s.bands.length === 3)) q.push(`b=${s.bands.join(",")}`);
  if (s.stretch?.length) q.push(`s=${encodeURIComponent(s.stretch.map((p) => p.join(",")).join(";"))}`);
  if (s.colormap) q.push(`cm=${encodeURIComponent(s.colormap)}`);
  return q.length ? `&${q.join("&")}` : "";
}

/** A STAC item as a footprint (saved searches keep the same properties). */
export interface StacFootprint {
  type: "Feature";
  id: string;
  geometry: GeoJSON.Geometry | null;
  properties: {
    item_id: string;
    collection?: string;
    datetime?: string;
    cloud_cover?: number | null;
    platform?: string;
    constellation?: string;
    instruments?: string;
    processing_level?: string;
    tile?: string;
    gsd?: number;
    sun_elevation?: number;
    orbit_state?: string;
    /** JSON text: { key: { href, type, title, roles, gsd, account } }. */
    assets: string;
    self?: string;
  };
}

export interface StacAsset {
  key: string;
  href: string;
  type?: string;
  title?: string;
  roles?: string[];
  account?: boolean;
}

export function stacAssets(f: StacFootprint): StacAsset[] {
  try {
    const m = JSON.parse(f.properties.assets || "{}") as Record<string, Omit<StacAsset, "key">>;
    return Object.entries(m).map(([key, a]) => ({ key, ...a }));
  } catch {
    return [];
  }
}

export interface PixelValues {
  inside: boolean;
  pixel?: [number, number];
  bands?: Array<{ band: number; name: string; stored: number | null; value: number | null; nodata: boolean; unit: string }>;
  time?: TimeInfo | null;
}

export interface Gcp {
  id?: string;
  pixel: number;
  line: number;
  x: number;
  y: number;
}

export interface GeorefFit {
  order: number;
  points: number;
  redundancy: number;
  allowedOrders: number[];
  condition: number;
  residuals: Array<{ id: string; dx: number; dy: number; errorM: number; errorPx: number; looM: number | null }>;
  rmseM: number;
  rmsePx: number;
  looRmseM: number | null;
  pixelSizeM: number;
  warnings: string[];
}

export interface WeatherStation {
  id: string;
  name?: string;
  lon?: number;
  lat?: number;
}

export interface EoApi {
  value(projectId: string, id: string, lon: number, lat: number): Promise<PixelValues>;
  setTime(projectId: string, id: string, time: TimeInfo | null): Promise<DatasetRecord>;
  /** URL of a pixel-space PNG of a raster (georeferencing). */
  pixelsUrl(projectId: string, id: string, max: number): string;
  materialize(projectId: string, body: { href: string; item: Record<string, unknown>; asset?: string; aoi?: [number, number, number, number]; name?: string }): Promise<{ dataset: DatasetRecord }>;
  /** Copernicus DEM GLO-30 for an area (at most 1° per side), stored as a project raster. */
  elevationForArea?(projectId: string, body: { aoi: [number, number, number, number]; name?: string }): Promise<{ dataset: DatasetRecord }>;
  offline(projectId: string, body: { datasetId: string; bbox?: [number, number, number, number]; datetime?: string; maxCloud?: number }): Promise<{ features: StacFootprint[]; matched: number }>;
  importGhcn(projectId: string, file: File, station: WeatherStation, name?: string): Promise<{ dataset: DatasetRecord; summary: Record<string, unknown> }>;
  georefFit(gcps: Gcp[], gcpCrs: string, order?: number): Promise<GeorefFit>;
  /** Phase 5: elevation sources, profiles and Terrain-RGB tiles. */
  terrainSources?(projectId: string): Promise<ElevationSource[]>;
  profile?(projectId: string, req: ProfileRequest): Promise<Profile>;
  terrainTileUrl?(projectId: string, source: string): string;
}

// ------------------------------------------------------------------ Phase 5: terrain

export interface ElevationSource {
  id: string;
  title: string;
  crs: string;
  spacingM: [number, number];
  spacingLabel: string;
  verticalUnits: "m" | "ft" | "usFt" | null;
  verticalDatum: string | null;
  bounds: [number, number, number, number];
  width: number;
  height: number;
  documentation: string;
}

export interface ProfileRequest {
  line: Array<[number, number]>;
  intervalM: number;
  interpolation: "bilinear" | "nearest";
  source: string;
}

export interface Profile {
  source: string;
  verticalUnits: string | null;
  verticalDatum: string | null;
  intervalM: number;
  interpolation: string;
  lengthM: number;
  minM: number | null;
  maxM: number | null;
  gainM: number;
  lossM: number;
  gaps: number;
  samples: Array<{ distanceM: number; lon: number; lat: number; elevationM: number | null }>;
}

// ------------------------------------------------------------------ Phase 3: analysis jobs

export interface ToolParam {
  name: string;
  label: string;
  type: "number" | "integer" | "boolean" | "select" | "text" | "field" | "fields" | "aggregates" | "bands" | "classes" | "numbers" | "point";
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
  geometry: "point" | "line" | "polygon" | "any" | "table" | "raster";
  optional?: boolean;
  /** A list of rasters (named a, b, c… in expressions). */
  list?: boolean;
  min?: number;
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
