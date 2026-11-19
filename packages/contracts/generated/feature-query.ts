/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * Exact, index-assisted spatial selection against a dataset's feature store. Geometry is GeoJSON in EPSG:4326 longitude/latitude.
 */
export interface FeatureQuery {
  datasetLogicalId: string;
  geometry: {
    type: "Point" | "LineString" | "Polygon";
    coordinates: unknown[];
  };
  /**
   * intersects: feature touches the geometry; within: feature lies entirely inside the polygon (containment); dwithin: feature lies within distanceM metres
   */
  predicate: "intersects" | "within" | "dwithin";
  distanceM?: number;
  limit?: number;
}
