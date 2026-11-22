import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expression } from "@maplibre/maplibre-gl-style-spec";
import type { Renderer } from "@solvor/contracts";
import { describe, expect, it } from "vitest";
import { classIndex, classify, colorExpr, featureColor, jenks, labelExpr, labelText, legendEntries, rampColors, scaleForZoom, zoomForScale } from "../src/cartography";

type Case = { name: string; geometry: string; fallback: string; renderer: Renderer; features: Array<{ props: Record<string, unknown>; color: string | null }>; legend: Array<[string, string]> };
const cases = JSON.parse(readFileSync(join(import.meta.dirname, "..", "..", "..", "tests", "cartography", "cases.json"), "utf8")) as {
  renderers: Case[];
  labels: Array<{ template: string; props: Record<string, unknown>; text: string | null }>;
  scale: Array<{ zoom: number; lat: number; scale: number }>;
};

/** Evaluate a compiled MapLibre expression on a feature with the real style-spec evaluator. */
function evaluate(expr: unknown, props: Record<string, unknown>, type: "color" | "string"): unknown {
  const spec = type === "color" ? { type: "color", "property-type": "data-driven", expression: { interpolated: false, parameters: ["zoom", "feature"] } } : { type: "string", "property-type": "data-driven", expression: { interpolated: false, parameters: ["zoom", "feature"] } };
  const compiled = expression.createExpression(expr, spec as never);
  if (compiled.result !== "success") throw new Error(JSON.stringify(compiled.value));
  const feature = { type: 1, properties: props, geometry: [] } as never;
  return compiled.value.evaluate({ zoom: 14 } as never, feature);
}

function hexOf(c: unknown): string {
  if (typeof c === "string" && c.startsWith("#")) return c.toLowerCase();
  const m = /rgba?\(([^)]+)\)/.exec(String(c));
  if (!m) throw new Error(`not a colour: ${String(c)}`);
  const [r, g, b, a] = (m[1] ?? "").split(",").map((x) => Number(x.trim()));
  if (a === 0) return "transparent";
  const h = (v: number | undefined) => Math.round(v ?? 0).toString(16).padStart(2, "0");
  return `#${h(r)}${h(g)}${h(b)}`;
}

describe("shared renderer cases (TS evaluation and compiled MapLibre expressions)", () => {
  for (const c of cases.renderers) {
    it(c.name, () => {
      for (const f of c.features) {
        expect(featureColor(c.renderer, f.props, c.fallback), JSON.stringify(f.props)).toBe(f.color);
        if (c.renderer.type !== "rules") {
          const got = hexOf(evaluate(colorExpr(c.renderer, c.fallback), f.props, "color"));
          expect(got, `MapLibre ${JSON.stringify(f.props)}`).toBe(f.color ?? "transparent");
        }
      }
      expect(legendEntries(c.renderer, "Layer", c.geometry, c.fallback).map((e) => [e.label, e.color])).toEqual(c.legend);
    });
  }
});

describe("label templates", () => {
  for (const l of cases.labels) {
    it(`${l.template} → ${l.text}`, () => {
      expect(labelText(l.template, l.props)).toBe(l.text);
      expect(evaluate(labelExpr(l.template), l.props, "string") || null).toBe(l.text);
    });
  }
});

describe("classification and scale", () => {
  it("equal interval and quantile breaks", () => {
    const v = Array.from({ length: 101 }, (_, i) => i);
    expect(classify(v, "equalInterval", 4)).toEqual([25, 50, 75]);
    expect(classify(v, "quantile", 4)).toEqual([25, 50, 75]);
    expect(classIndex(25, [25, 50, 75])).toBe(1);
    expect(classIndex(24.9, [25, 50, 75])).toBe(0);
  });
  it("natural breaks separate clear clusters", () => {
    const v = [1, 2, 3, 4, 50, 51, 52, 100, 101, 102].sort((a, b) => a - b);
    expect(jenks(v, 3)).toEqual([50, 100]);
  });
  it("ramps give k distinct colours with fixed ends", () => {
    const c = rampColors("blues", 5);
    expect(c).toHaveLength(5);
    expect(c[0]).toBe("#eff3ff");
    expect(c[4]).toBe("#084594");
    expect(new Set(c).size).toBe(5);
  });
  for (const s of cases.scale) {
    it(`zoom ${s.zoom} at ${s.lat}° ↔ 1:${s.scale}`, () => {
      expect(scaleForZoom(s.zoom, s.lat)).toBeCloseTo(s.scale, 0);
      expect(zoomForScale(s.scale, s.lat)).toBeCloseTo(s.zoom, 4);
    });
  }
});
