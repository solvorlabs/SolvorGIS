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
 * Versioned Solvor project document (schema version 2). Holds durable user intent only: no selection, hover or transient UI state. layerTree order is top-most first.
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
  basemap: "street" | "satellite" | "terrain" | "none";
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
}
/**
 * The immutable public data set revision this project's layers resolve against.
 */
export interface DataSetRef {
  id: string;
  version: string;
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
