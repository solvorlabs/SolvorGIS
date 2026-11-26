/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * Where a layer's data comes from: exactly one of a pinned public dataset, a user dataset of this project, or a live tile/map service.
 */
export type LayerSource = {
  datasetLogicalId?: string;
  revisionId?: string;
  userDatasetId?: string;
  service?: ServiceSource;
} & {
  [k: string]: unknown;
};

/**
 * Read-only public map revision served without credentials. Contains no owner identity, project id, drafts or private source locations.
 */
export interface PublicMap {
  token: string;
  viewerVersion: number;
  title: string;
  publishedAt: string;
  revision: number;
  document: ProjectDocument;
  dataSet: DataSetRef;
  attribution: string[];
  excludedLayers?: string[];
}
/**
 * Versioned Solvor GIS project document (schema version 5). Holds durable user intent only: no selection, hover or transient UI state. layerTree order is top-most first.
 */
export interface ProjectDocument {
  /**
   * Typed identifier: <kind>_<ULID>
   */
  id: string;
  schemaVersion: number;
  name: string;
  createdAt: string;
  dataSet?: DataSetRef;
  /**
   * The background map: a built-in kind, "none", or "custom:<id>" for one of basemaps.custom.
   */
  basemap: string;
  basemaps?: Basemaps;
  coordinatePreferences?: CoordinatePreferences;
  /**
   * @minItems 1
   * @maxItems 8
   */
  views:
    | [MapView]
    | [MapView, MapView]
    | [MapView, MapView, MapView]
    | [MapView, MapView, MapView, MapView]
    | [MapView, MapView, MapView, MapView, MapView]
    | [MapView, MapView, MapView, MapView, MapView, MapView]
    | [MapView, MapView, MapView, MapView, MapView, MapView, MapView]
    | [MapView, MapView, MapView, MapView, MapView, MapView, MapView, MapView];
  /**
   * @maxItems 500
   */
  layerTree: (MapLayer | LayerGroup)[];
  /**
   * @maxItems 500
   */
  bookmarks: Bookmark[];
  firstUseTask?: "inspect-building" | "done";
  time?: TimeSlider;
  comparison?: Comparison;
  /**
   * @maxItems 50
   */
  layouts?: PrintLayout[];
  /**
   * @maxItems 100
   */
  charts?: ChartSpec[];
  /**
   * @maxItems 20
   */
  dashboards?:
    | []
    | [Dashboard]
    | [Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard, Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard]
    | [Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard, Dashboard]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ]
    | [
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard,
        Dashboard
      ];
}
/**
 * The immutable public data set revision this project's layers resolve against.
 */
export interface DataSetRef {
  id: string;
  version: string;
}
/**
 * Basemap settings of the project (v5).
 */
export interface Basemaps {
  street?: BasemapChoice;
  satellite?: BasemapChoice;
  terrain?: BasemapChoice;
  /**
   * @maxItems 32
   */
  custom?: CustomBasemap[];
  /**
   * @maxItems 64
   */
  offline?: OfflineArea[];
}
/**
 * Which free provider draws a built-in basemap kind, and where its map comes from.
 */
export interface BasemapChoice {
  provider: string;
  /**
   * auto: online, and the offline copy or the installed data when there is no connection; device: only data stored on this device.
   */
  source?: "auto" | "device";
}
/**
 * A basemap the user brought: a MapLibre style URL, an XYZ tile URL, a remote PMTiles archive, a tile file stored with the project, or an imported image (a project dataset).
 */
export interface CustomBasemap {
  id: string;
  name: string;
  type: "style" | "xyz" | "pmtiles" | "file" | "dataset";
  url?: string;
  fileId?: string;
  datasetId?: string;
  attribution: string;
  tileType?: "vector" | "raster";
  /**
   * Layer layout of vector tiles, which picks the style.
   */
  schema?: "openmaptiles" | "protomaps" | "other";
  minzoom?: number;
  maxzoom?: number;
  /**
   * [west, south, east, north] in degrees
   *
   * @minItems 4
   * @maxItems 4
   */
  bounds?: [number, number, number, number];
}
/**
 * Part of an online basemap downloaded for use without a network (desktop).
 */
export interface OfflineArea {
  id: string;
  kind: "street" | "satellite" | "terrain";
  provider: string;
  name: string;
  /**
   * [west, south, east, north] in degrees
   *
   * @minItems 4
   * @maxItems 4
   */
  bbox: [number, number, number, number];
  minzoom: number;
  maxzoom: number;
  fileId: string;
  tiles?: number;
  bytes?: number;
  createdAt?: string;
}
export interface CoordinatePreferences {
  display?: "decimal_degrees" | "dms";
  distanceUnits?: "metric" | "imperial";
}
export interface MapView {
  id: string;
  /**
   * @minItems 2
   * @maxItems 2
   */
  center: [number, number];
  zoom: number;
  bearing?: number;
  pitch?: number;
}
export interface MapLayer {
  kind: "layer";
  id: string;
  name: string;
  source: LayerSource;
  visible: boolean;
  opacity: number;
  style?: LayerStyle;
  /**
   * Saved attribute filter (expression language) applied when the layer is drawn.
   */
  filter?: string;
}
/**
 * A live tile or map service shown directly by the map (not a snapshot).
 */
export interface ServiceSource {
  kind: "xyz" | "vectortiles" | "wms";
  url?: string;
  /**
   * @maxItems 4
   */
  tiles?:
    [] | [string] | [string, string] | [string, string, string] | [string, string, string, string];
  pmtiles?: string;
  layer?: string;
  style?: string;
  format?: string;
  version?: string;
  crs?: string;
  title?: string;
  tileSize?: 256 | 512;
  minzoom?: number;
  maxzoom?: number;
  /**
   * @minItems 4
   * @maxItems 4
   */
  bounds?: [number, number, number, number];
  attribution?: string;
  sourceLayer?: string;
}
/**
 * Per-layer display settings. Independent of source metadata; omitted keys use the dataset's default style.
 */
export interface LayerStyle {
  color?: string;
  outlineColor?: string;
  width?: number;
  radius?: number;
  labels?: boolean;
  /**
   * Raster display: one band (grey or ramp) or three (RGB), 1-based.
   *
   * @minItems 1
   * @maxItems 3
   */
  bands?: [number] | [number, number] | [number, number, number];
  /**
   * Raster display: [min, max] of stored values per shown band.
   *
   * @maxItems 3
   */
  stretch?:
    | []
    | [[number, number]]
    | [[number, number], [number, number]]
    | [[number, number], [number, number], [number, number]];
  /**
   * Raster display ramp for one band.
   */
  colormap?: "gray" | "viridis" | "ndvi" | "rdbu" | "thermal";
  renderer?: Renderer;
  label?: LabelStyle;
}
/**
 * How features are coloured (Phase 7). Breaks and categories are stored, so the map, the legend and every export use the same classes.
 */
export interface Renderer {
  type: "single" | "categorized" | "graduated" | "choropleth" | "heatmap" | "rules";
  field?: string;
  /**
   * Choropleth: divide `field` by this field.
   */
  normalizeBy?: string;
  method?: "equalInterval" | "quantile" | "jenks" | "manual";
  classes?: number;
  /**
   * Interior class boundaries, ascending (k classes have k-1 breaks); a value equal to a break belongs to the upper class.
   */
  breaks?: number[];
  colors?: string[];
  ramp?: string;
  categories?: Category[];
  otherColor?: string;
  nullColor?: string;
  showOther?: boolean;
  rules?: StyleRule[];
  elseColor?: string;
  weightField?: string;
  radiusPx?: number;
  intensity?: number;
  /**
   * How the classes were computed: on all rows or a disclosed sample.
   */
  summary?: {
    sampled?: boolean;
    sampleSize?: number;
    total?: number;
    computedAt?: string;
  };
}
export interface Category {
  value: unknown;
  label?: string;
  color: string;
}
export interface StyleRule {
  id: string;
  label: string;
  match?: "all" | "any";
  conditions: Condition[];
  color: string;
  outlineColor?: string;
  width?: number;
  radius?: number;
  minZoom?: number;
  maxZoom?: number;
}
/**
 * One typed test on an attribute. `value` is a JSON scalar; `in` takes an array.
 */
export interface Condition {
  field: string;
  op: "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "in" | "isNull" | "notNull";
  value?: unknown;
}
/**
 * Label text template (`{field}` references, literal text around them), scale range and placement.
 */
export interface LabelStyle {
  expression: string;
  minZoom?: number;
  maxZoom?: number;
  sizePt?: number;
  color?: string;
  haloColor?: string;
  placement?: "auto" | "point" | "line";
  allowOverlap?: boolean;
}
export interface LayerGroup {
  kind: "group";
  id: string;
  name: string;
  visible: boolean;
  expanded?: boolean;
  children: (MapLayer | LayerGroup)[];
}
export interface Bookmark {
  id: string;
  name: string;
  /**
   * @minItems 2
   * @maxItems 2
   */
  center: [number, number];
  zoom: number;
  bearing?: number;
  pitch?: number;
}
/**
 * Time slider state: the range shown and the current frame, in UTC. A frame is the half-open interval [start, end).
 */
export interface TimeSlider {
  start: string;
  end: string;
  step: "hour" | "day" | "week" | "month" | "year";
  frame?: number;
  enabled?: boolean;
}
/**
 * Split view (Phase 7): a second pane with its own basemap, layers and view; linked panes share centre, scale and bearing.
 */
export interface Comparison {
  enabled: boolean;
  linked: boolean;
  orientation?: "auto" | "side" | "stacked";
  active?: "left" | "right";
  right?: {
    basemap?: "street" | "satellite" | "terrain" | "none";
    /**
     * Layer ids shown in the right pane (their own visibility applies to the left pane).
     */
    layers?: string[];
    view?: MapView;
  };
}
/**
 * Print layout (Phase 7). Dimensions are physical (mm); the map frame is the page minus its margins.
 */
export interface PrintLayout {
  id: string;
  name: string;
  page: {
    preset: "A4" | "A3" | "custom";
    orientation: "portrait" | "landscape";
    widthMm: number;
    heightMm: number;
    background?: string;
  };
  map: {
    /**
     * @minItems 2
     * @maxItems 2
     */
    center: [number, number];
    /**
     * Scale denominator at the frame centre (1:scale).
     */
    scale: number;
    bearing?: number;
    /**
     * [top, right, bottom, left] in mm.
     *
     * @minItems 4
     * @maxItems 4
     */
    margins: [number, number, number, number];
  };
  elements: LayoutElement[];
}
/**
 * A page element placed by an offset from a page corner, so it keeps its place when the page size changes.
 */
export interface LayoutElement {
  id: string;
  type: "title" | "text" | "legend" | "northArrow" | "scaleBar" | "attribution" | "annotation";
  anchor: "topLeft" | "topRight" | "bottomLeft" | "bottomRight";
  xMm: number;
  yMm: number;
  wMm: number;
  hMm: number;
  text?: string;
  sizePt?: number;
  lon?: number;
  lat?: number;
  layers?: string[];
  units?: "metric" | "imperial";
}
export interface ChartSpec {
  id: string;
  title: string;
  layerId: string;
  type: "bar" | "line" | "histogram";
  /**
   * Category (bar), ordered x (line) or numeric field (histogram).
   */
  field: string;
  valueOp?: "count" | "sum" | "mean" | "min" | "max";
  valueField?: string;
  bins?: number;
  limit?: number;
}
export interface Dashboard {
  id: string;
  name: string;
  widgets: DashboardWidget[];
}
export interface DashboardWidget {
  id: string;
  kind: "map" | "chart" | "summary" | "table";
  chartId?: string;
  layerId?: string;
  span?: number;
  order: number;
  /**
   * Position on narrow screens (single column).
   */
  narrowOrder?: number;
}
