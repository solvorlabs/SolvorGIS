/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * [west, south, east, north] in EPSG:4326 longitude/latitude. west > east crosses the antimeridian.
 *
 * @minItems 4
 * @maxItems 4
 */
export type Bbox = [number, number, number, number];

/**
 * Immutable revision of a public or user dataset.
 */
export interface DatasetRevision {
  /**
   * Typed identifier: <kind>_<ULID>
   */
  id: string;
  logicalId: string;
  providerId: string;
  upstreamVersion?: string;
  kind: "vector" | "raster" | "tiles" | "graph" | "index" | "table";
  format: string;
  asset: AssetRef;
  bbox?: Bbox;
  crs?: CrsRecord;
  units?: string;
  validFrom?: string;
  validTo?: string;
  bytes: number;
  attribution: Attribution;
  /**
   * Typed identifier: <kind>_<ULID>
   */
  workingCopyOf?: string;
}
/**
 * Remote URI and/or local content digest. At least one is required.
 */
export interface AssetRef {
  uri?: string;
  sha256?: string;
}
/**
 * Distinguishes declared, inferred and user-assigned CRS.
 */
export interface CrsRecord {
  source: "declared" | "inferred" | "user_assigned";
  /**
   * Authority code, for example EPSG:4326
   */
  authority: string;
  wkt2?: string;
  axisOrder?: "lon_lat" | "lat_lon" | "east_north" | "north_east";
  verticalAuthority?: string;
}
export interface Attribution {
  text: string;
  /**
   * SPDX identifier or licence name
   */
  licence: string;
  url?: string;
}
