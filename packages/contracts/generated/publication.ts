/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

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
}
export interface LayerSource {
  datasetLogicalId: string;
  revisionId?: string;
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
