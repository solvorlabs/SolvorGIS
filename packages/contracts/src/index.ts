import { Ajv, type ValidateFunction } from "ajv";
import common from "../schemas/common.schema.json" with { type: "json" };
import datasetRevision from "../schemas/dataset-revision.schema.json" with { type: "json" };
import error from "../schemas/error.schema.json" with { type: "json" };
import fixtureManifest from "../schemas/fixture-manifest.schema.json" with { type: "json" };
import project from "../schemas/project.schema.json" with { type: "json" };

export type { ProjectDocument } from "../generated/project";
export type { DatasetRevision } from "../generated/dataset-revision";
export type { SolvorError } from "../generated/error";
export type { FixtureManifest } from "../generated/fixture-manifest";

export const schemas = { common, datasetRevision, error, fixtureManifest, project } as const;
export type SchemaName = Exclude<keyof typeof schemas, "common">;

const ajv = new Ajv({ allErrors: true, strict: true });
ajv.addFormat("date-time", /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/);
ajv.addFormat("uri", /^[a-z][a-z0-9+.-]*:/i);
ajv.addSchema(common);
const validators = new Map<SchemaName, ValidateFunction>();

export function validator(name: SchemaName): ValidateFunction {
  let v = validators.get(name);
  if (!v) {
    v = ajv.compile(schemas[name]);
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
