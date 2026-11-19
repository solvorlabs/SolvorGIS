// Generate TypeScript types from the checked-in JSON Schemas.
// `--check` fails when generated/ is stale (used in CI and `pixi run test`).
import { readFileSync, writeFileSync, readdirSync, mkdirSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { compile } from "json-schema-to-typescript";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const schemaDir = join(root, "schemas");
const outDir = join(root, "generated");
const check = process.argv.includes("--check");

const banner = "/* Generated from packages/contracts/schemas by scripts/generate.mjs. Do not edit. */";
let stale = [];
mkdirSync(outDir, { recursive: true });
for (const file of readdirSync(schemaDir).filter((f) => f.endsWith(".schema.json")).sort()) {
  const schema = JSON.parse(readFileSync(join(schemaDir, file), "utf8"));
  if (file === "common.schema.json") continue;
  const ts = await compile(schema, schema.title, {
    bannerComment: banner,
    cwd: schemaDir,
    additionalProperties: false,
    style: { printWidth: 100 },
    declareExternallyReferenced: true,
  });
  const out = join(outDir, file.replace(".schema.json", ".ts"));
  const current = existsSync(out) ? readFileSync(out, "utf8") : "";
  if (current.replace(/\r\n/g, "\n") !== ts) {
    if (check) stale.push(out);
    else writeFileSync(out, ts);
  }
}
if (stale.length) {
  console.error("Generated contract types are stale. Run `pnpm contracts:generate`:\n" + stale.join("\n"));
  process.exit(1);
}
console.log(check ? "generated contract types are up to date" : "generated contract types written");
