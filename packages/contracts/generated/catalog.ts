/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */

/**
 * [west, south, east, north] in EPSG:4326 longitude/latitude. west > east crosses the antimeridian.
 *
 * @minItems 4
 * @maxItems 4
 */
export type Bbox = [number, number, number, number];

/**
 * Manifest of one immutable published public data set: tile sources, glyphs, sprites, queryable feature stores and browseable datasets. Paths are relative to the data set root.
 */
export interface DataSetCatalog {
  schemaVersion: number;
  id: string;
  version: string;
  createdAt: string;
  region: {
    name: string;
    bbox: Bbox;
    /**
     * @minItems 2
     * @maxItems 2
     */
    center: [number, number];
    zoom: number;
  };
  sources: {
    [k: string]: TileSource;
  };
  /**
   * Template, e.g. glyphs/{fontstack}/{range}.pbf
   */
  glyphs: string;
  /**
   * Sprite base path without extension, e.g. sprites/solvor
   */
  sprite: string;
  basemaps: Basemap[];
  datasets: CatalogDataset[];
  files: FileEntry[];
  signature?: Signature;
  products?: Products;
}
export interface TileSource {
  path: string;
  type: "vector" | "raster" | "raster-dem";
  minzoom: number;
  maxzoom: number;
  tileSize?: 256 | 512;
  attribution: string;
}
export interface Basemap {
  id: "street" | "satellite" | "terrain";
  title: string;
  description: string;
}
export interface CatalogDataset {
  logicalId: string;
  revisionId: string;
  title: string;
  provider: string;
  kind: "vector" | "raster" | "elevation" | "population";
  geometryType?: "point" | "line" | "polygon";
  description: string;
  licence: string;
  attribution: string;
  bounds: Bbox;
  timestamp: string;
  resolution?: string;
  crs: string;
  bytes: number;
  featureCount?: number;
  tiles?: {
    source: string;
    sourceLayer?: string;
    minzoom?: number;
    maxzoom?: number;
  };
  /**
   * Indexed feature store for exact queries; feature IDs equal the vector tile feature IDs.
   */
  features?: {
    path: string;
    layer: string;
  };
  raster?: {
    path: string;
    units?: string;
    verticalDatum?: string;
  };
  attributes?: AttributeInfo[];
  titleAttribute?: string;
  defaultStyle?: LayerStyle;
  /**
   * Population product: years and the fields present in the downloaded product (Phase 6).
   */
  population?: {
    product: string;
    units: string;
    defaultYear: number;
    /**
     * @minItems 1
     */
    years: [
      {
        year: number;
        /**
         * @minItems 1
         */
        fields: [
          {
            id: string;
            label: string;
            path: string;
            source?: string;
          },
          ...{
            id: string;
            label: string;
            path: string;
            source?: string;
          }[]
        ];
      },
      ...{
        year: number;
        /**
         * @minItems 1
         */
        fields: [
          {
            id: string;
            label: string;
            path: string;
            source?: string;
          },
          ...{
            id: string;
            label: string;
            path: string;
            source?: string;
          }[]
        ];
      }[]
    ];
  };
}
export interface AttributeInfo {
  name: string;
  type: "string" | "integer" | "real";
  label?: string;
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
export interface FileEntry {
  path: string;
  bytes: number;
  sha256: string;
}
export interface Signature {
  algorithm: "ed25519";
  publicKey: string;
  value: string;
}
/**
 * Independently downloadable outputs of the OSM preprocessing job (Phase 6): map tiles, the search index and the routing graph. Each records the OSM revision and snapshot time it was built from; hosts refuse a product whose manifest does not match the file.
 */
export interface Products {
  tiles?: {
    kind: "tiles" | "search" | "routing";
    version: string;
    osmRevision: string;
    osmTimestamp: string;
    bytes: number;
    licence?: string;
    attribution?: string;
    coverage: ProductCoverage;
    files: string[];
  };
  search?: {
    kind: "tiles" | "search" | "routing";
    version: string;
    osmRevision: string;
    osmTimestamp: string;
    bytes: number;
    licence?: string;
    attribution?: string;
    coverage: ProductCoverage;
    path: string;
    schemaVersion: number;
    sha256: string;
    entries?: number;
  };
  routing?: {
    kind: "tiles" | "search" | "routing";
    version: string;
    osmRevision: string;
    osmTimestamp: string;
    bytes: number;
    licence?: string;
    attribution?: string;
    coverage: ProductCoverage;
    path: string;
    config: string;
    sha256: string;
    builder: string;
    builderVersion?: string;
    tiles?: number;
    costings?: string[];
  };
}
export interface ProductCoverage {
  region: string;
  bbox: Bbox;
  bufferM: number;
}
