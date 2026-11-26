import { Ajv, type ValidateFunction } from "ajv";
import catalog from "../schemas/catalog.schema.json" with { type: "json" };
import common from "../schemas/common.schema.json" with { type: "json" };
import datasetRevision from "../schemas/dataset-revision.schema.json" with { type: "json" };
import error from "../schemas/error.schema.json" with { type: "json" };
import featureQuery from "../schemas/feature-query.schema.json" with { type: "json" };
import fixtureManifest from "../schemas/fixture-manifest.schema.json" with { type: "json" };
import projectV1 from "../schemas/project-v1.schema.json" with { type: "json" };
import projectV2 from "../schemas/project-v2.schema.json" with { type: "json" };
import projectV3 from "../schemas/project-v3.schema.json" with { type: "json" };
import projectV4 from "../schemas/project-v4.schema.json" with { type: "json" };
import project from "../schemas/project.schema.json" with { type: "json" };
import publication from "../schemas/publication.schema.json" with { type: "json" };

export type {
  ProjectDocument,
  LayerNode,
  MapLayer,
  LayerGroup,
  LayerStyle,
  Bookmark,
  MapView,
  DataSetRef,
} from "../generated/project";
export type { ProjectDocumentV1 } from "../generated/project-v1";
export type { ProjectDocumentV2 } from "../generated/project-v2";
export type { ProjectDocumentV3 } from "../generated/project-v3";
export type { ProjectDocumentV4 } from "../generated/project-v4";
export type { Renderer, LabelStyle, StyleRule, Condition, Category, Comparison, PrintLayout, LayoutElement, ChartSpec, Dashboard, DashboardWidget } from "../generated/project";
export type { LayerSource, ServiceSource, TimeSlider } from "../generated/project";
export type { DatasetRevision } from "../generated/dataset-revision";
export type { SolvorError } from "../generated/error";
export type { FixtureManifest } from "../generated/fixture-manifest";
export type { DataSetCatalog, CatalogDataset, TileSource, Basemap, Products, ProductCoverage } from "../generated/catalog";
export type { FeatureQuery } from "../generated/feature-query";
export type { PublicMap } from "../generated/publication";

export { PROJECT_SCHEMA_VERSION, VIEWER_VERSION } from "./constants";

export const schemas = {
  common,
  datasetRevision,
  error,
  fixtureManifest,
  projectV1,
  projectV2,
  projectV3,
  projectV4,
  project,
  catalog,
  featureQuery,
  publication,
} as const;
export type SchemaName = Exclude<keyof typeof schemas, "common">;

// strictRequired is off: `oneOf: [{required: [a]}, {required: [b]}]` selects exactly one of the
// properties declared on the parent object (layer sources).
const ajv = new Ajv({ allErrors: true, strict: true, strictRequired: false });
ajv.addFormat("date-time", /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/);
ajv.addFormat("uri", /^[a-z][a-z0-9+.-]*:/i);
for (const s of Object.values(schemas)) ajv.addSchema(s);
const validators = new Map<SchemaName, ValidateFunction>();

export function validator(name: SchemaName): ValidateFunction {
  let v = validators.get(name);
  if (!v) {
    v = ajv.getSchema(schemas[name].$id) as ValidateFunction;
    validators.set(name, v);
  }
  return v;
}

/** Validate a decoded document; returns readable error strings (empty when valid). */
export function validate(name: SchemaName, value: unknown): string[] {
  const v = validator(name);
  if (v(value)) return [];
  return (v.errors ?? []).map((e) => `${e.instancePath || "/"} ${e.message ?? "invalid"}`);
}
