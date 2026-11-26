import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { type SchemaName, validate } from "../src/index";

const examplesDir = join(import.meta.dirname, "..", "examples");
const schemaFor: Record<string, SchemaName> = {
  "project-v1": "projectV1",
  "project-v2": "projectV2",
  "project-v3": "projectV3",
  "project-v4": "projectV4",
  project: "project",
  catalog: "catalog",
  "feature-query": "featureQuery",
  publication: "publication",
  "dataset-revision": "datasetRevision",
  error: "error",
  "fixture-manifest": "fixtureManifest",
};

function load(file: string): unknown {
  return JSON.parse(readFileSync(join(examplesDir, file), "utf8"));
}

describe("shared contract examples", () => {
  const files = readdirSync(examplesDir).filter((f) => f.endsWith(".json"));
  it("has examples for every contract", () => {
    for (const prefix of Object.keys(schemaFor)) {
      expect(files.some((f) => f.startsWith(prefix + "."))).toBe(true);
    }
  });

  for (const file of files) {
    const prefix = file.split(".")[0] ?? "";
    const name = schemaFor[prefix];
    if (!name) continue;
    if (file.includes(".invalid.")) {
      it(`${file} is rejected`, () => {
        expect(validate(name, load(file)).length).toBeGreaterThan(0);
      });
    } else {
      it(`${file} validates against ${name}`, () => {
        expect(validate(name, load(file))).toEqual([]);
      });
    }
  }

  it("checked-in fixture manifest validates", () => {
    const manifest = JSON.parse(
      readFileSync(join(import.meta.dirname, "..", "..", "..", "fixtures", "manifest.json"), "utf8"),
    );
    expect(validate("fixtureManifest", manifest)).toEqual([]);
  });
});
