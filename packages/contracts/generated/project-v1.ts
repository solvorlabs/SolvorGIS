/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * Versioned Solvor GIS project document. Holds durable user intent only.
 */
export interface ProjectDocumentV1 {
  /**
   * Typed identifier: <kind>_<ULID>
   */
  id: string;
  schemaVersion: number;
  name: string;
  createdAt: string;
  coordinatePreferences?: CoordinatePreferences;
  /**
   * @minItems 1
   */
  views: [MapView, ...MapView[]];
  layers: Layer[];
}
export interface CoordinatePreferences {
  display?: "decimal_degrees" | "dms" | "utm" | "projected";
  projectedCrs?: string;
  distanceUnits?: "metric" | "imperial" | "nautical";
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
  terrain?: boolean;
  linkedTo?: string;
}
export interface Layer {
  id: string;
  name: string;
  group?: string;
  source: LayerSource;
  visible: boolean;
  opacity: number;
}
export interface LayerSource {
  datasetLogicalId: string;
  /**
   * Typed identifier: <kind>_<ULID>
   */
  revisionId?: string;
}
