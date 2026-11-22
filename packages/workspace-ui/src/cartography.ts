/**
 * Phase 7 cartography: classification, renderer → MapLibre expressions, label templates and
 * legends. The print renderer (rust/workspace-data/src/cartography) implements the same rules,
 * checked against the shared cases in tests/cartography/cases.json:
 *
 * - **Classes.** k classes have k-1 ascending interior `breaks`; a value equal to a break
 *   belongs to the upper class (MapLibre `step`).
 * - **Missing values.** A null or absent attribute gets `nullColor` (default #bdbdbd); a
 *   choropleth with a zero or missing denominator counts as missing.
 * - **Categories.** Values compare as strings (`String(v)`); unlisted values get `otherColor`
 *   when `showOther` is not false, otherwise they are hidden.
 * - **Rules.** First matching rule wins; unmatched features get `elseColor` or are hidden.
 * - **Labels.** `{field}` references are replaced by the value; a label is omitted when any
 *   referenced field is missing (no "Name ()" fragments). `{{` and `}}` escape braces.
 * - **Scale.** Zoom z ↔ scale 1:S at latitude φ: S = 40 075 016.686·cos φ / (512·2^z·0.000264583).
 */
import type { Condition, LabelStyle, Renderer, StyleRule } from "@solvor/contracts";
import type { ExpressionSpecification, FilterSpecification } from "maplibre-gl";

export const NULL_COLOR = "#bdbdbd";
export const OTHER_COLOR = "#9e9e9e";

export const RAMPS: Record<string, string[]> = {
  blues: ["#eff3ff", "#c6dbef", "#9ecae1", "#6baed6", "#4292c6", "#2171b5", "#084594"],
  greens: ["#edf8e9", "#c7e9c0", "#a1d99b", "#74c476", "#41ab5d", "#238b45", "#005a32"],
  oranges: ["#feedde", "#fdd0a2", "#fdae6b", "#fd8d3c", "#f16913", "#d94801", "#8c2d04"],
  purples: ["#f2f0f7", "#dadaeb", "#bcbddc", "#9e9ac8", "#807dba", "#6a51a3", "#4a1486"],
  reds: ["#fee5d9", "#fcbba1", "#fc9272", "#fb6a4a", "#ef3b2c", "#cb181d", "#99000d"],
  viridis: ["#440154", "#443983", "#31688e", "#21918c", "#35b779", "#90d743", "#fde725"],
  magma: ["#000004", "#2c115f", "#721f81", "#b73779", "#f1605d", "#feb078", "#fcfdbf"],
};
export const CATEGORICAL = ["#1f77b4", "#ff7f0e", "#2ca02c", "#d62728", "#9467bd", "#8c564b", "#e377c2", "#7f7f7f", "#bcbd22", "#17becf", "#393b79", "#ad494a"];

function hex2rgb(h: string): [number, number, number] {
  return [Number.parseInt(h.slice(1, 3), 16), Number.parseInt(h.slice(3, 5), 16), Number.parseInt(h.slice(5, 7), 16)];
}
function rgb2hex(c: number[]): string {
  return `#${c.map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join("")}`;
}

/** k colours sampled evenly along a ramp (linear interpolation between ramp stops). */
export function rampColors(name: string, k: number): string[] {
  const stops = RAMPS[name] ?? RAMPS.blues ?? [];
  if (k <= 1) return [stops[stops.length - 1] ?? "#3388cc"];
  return Array.from({ length: k }, (_, i) => {
    const t = (i / (k - 1)) * (stops.length - 1);
    const a = Math.floor(t);
    const b = Math.min(stops.length - 1, a + 1);
    const ca = hex2rgb(stops[a] ?? "#000000");
    const cb = hex2rgb(stops[b] ?? "#000000");
    return rgb2hex(ca.map((v, j) => v + ((cb[j] ?? v) - v) * (t - a)));
  });
}

// ------------------------------------------------------------------ classification

/** Interior breaks for `k` classes from ascending `values` (nulls removed). */
export function classify(values: number[], method: "equalInterval" | "quantile" | "jenks", k: number): number[] {
  const v = values.filter((x) => Number.isFinite(x)).sort((a, b) => a - b);
  if (v.length === 0 || k < 2) return [];
  const lo = v[0] as number;
  const hi = v[v.length - 1] as number;
  let out: number[];
  if (method === "equalInterval") {
    out = Array.from({ length: k - 1 }, (_, i) => lo + ((hi - lo) * (i + 1)) / k);
  } else if (method === "quantile") {
    // Type-7 quantiles (linear interpolation), the common definition.
    out = Array.from({ length: k - 1 }, (_, i) => {
      const p = ((i + 1) / k) * (v.length - 1);
      const a = Math.floor(p);
      const b = Math.min(v.length - 1, a + 1);
      return (v[a] as number) + ((v[b] as number) - (v[a] as number)) * (p - a);
    });
  } else {
    out = jenks(v.length > 2000 ? sampleSorted(v, 2000) : v, k);
  }
  // Distinct, ascending, strictly inside the data range.
  return [...new Set(out.map((x) => round6(x)))].filter((x) => x > lo && x <= hi).sort((a, b) => a - b);
}

function round6(x: number): number {
  return Math.round(x * 1e6) / 1e6;
}

/** Evenly spaced sample of an ascending array (keeps the ends). */
export function sampleSorted(v: number[], n: number): number[] {
  if (v.length <= n) return v;
  return Array.from({ length: n }, (_, i) => v[Math.round((i * (v.length - 1)) / (n - 1))] as number);
}

/** Fisher–Jenks natural breaks (dynamic programming), ascending input. */
export function jenks(v: number[], k: number): number[] {
  const n = v.length;
  if (n <= k) return v.slice(1);
  // Flat (n+1)×(k+1) tables, indexed [l][j] → l * K + j.
  const K = k + 1;
  const lower = new Float64Array((n + 1) * K);
  const variance = new Float64Array((n + 1) * K).fill(Number.POSITIVE_INFINITY);
  for (let j = 1; j <= k; j++) {
    lower[K + j] = 1;
    variance[K + j] = 0;
  }
  for (let l = 2; l <= n; l++) {
    let s1 = 0;
    let s2 = 0;
    let w = 0;
    for (let m = 1; m <= l; m++) {
      const i3 = l - m + 1;
      const val = v[i3 - 1] as number;
      s2 += val * val;
      s1 += val;
      w++;
      const vr = s2 - (s1 * s1) / w;
      const i4 = i3 - 1;
      if (i4 !== 0) {
        for (let j = 2; j <= k; j++) {
          const cand = vr + (variance[i4 * K + j - 1] as number);
          if ((variance[l * K + j] as number) >= cand) {
            lower[l * K + j] = i3;
            variance[l * K + j] = cand;
          }
        }
      }
    }
    lower[l * K + 1] = 1;
    variance[l * K + 1] = s2 - (s1 * s1) / w;
  }
  const breaks: number[] = [];
  let kk = n;
  for (let j = k; j >= 2; j--) {
    const id = (lower[kk * K + j] as number) - 1;
    breaks.unshift(v[id] as number);
    kk = id;
  }
  return breaks;
}

/** Index of the class a value falls in (0..breaks.length). */
export function classIndex(x: number, breaks: number[]): number {
  let i = 0;
  while (i < breaks.length && x >= (breaks[i] as number)) i++;
  return i;
}

// ------------------------------------------------------------------ evaluation (legend, tests)

type Props = Record<string, unknown>;
const missing = (v: unknown) => v === null || v === undefined || (typeof v === "number" && !Number.isFinite(v));

function num(v: unknown): number | null {
  if (missing(v)) return null;
  const n = typeof v === "number" ? v : typeof v === "boolean" ? Number(v) : Number(String(v));
  return Number.isFinite(n) ? n : null;
}

export function testCondition(c: Condition, p: Props): boolean {
  const v = p[c.field];
  switch (c.op) {
    case "isNull":
      return missing(v);
    case "notNull":
      return !missing(v);
    case "in":
      return !missing(v) && Array.isArray(c.value) && (c.value as unknown[]).map(String).includes(String(v));
    default: {
      if (missing(v)) return false;
      const want = c.value;
      if (typeof want === "number") {
        const n = num(v);
        if (n === null) return false;
        return c.op === "eq" ? n === want : c.op === "ne" ? n !== want : c.op === "lt" ? n < want : c.op === "le" ? n <= want : c.op === "gt" ? n > want : n >= want;
      }
      const a = String(v);
      const b = String(want);
      return c.op === "eq" ? a === b : c.op === "ne" ? a !== b : c.op === "lt" ? a < b : c.op === "le" ? a <= b : c.op === "gt" ? a > b : a >= b;
    }
  }
}

export function ruleMatches(r: StyleRule, p: Props): boolean {
  if (r.conditions.length === 0) return true;
  return r.match === "any" ? r.conditions.some((c) => testCondition(c, p)) : r.conditions.every((c) => testCondition(c, p));
}

/** Colour of a feature under a renderer (null = hidden); `fallback` is the single colour. */
export function featureColor(r: Renderer | undefined, p: Props, fallback: string, zoom?: number): string | null {
  if (!r || r.type === "single" || r.type === "heatmap") return fallback;
  const nullColor = r.nullColor ?? NULL_COLOR;
  if (r.type === "categorized") {
    const v = p[r.field ?? ""];
    if (missing(v)) return nullColor;
    const c = (r.categories ?? []).find((x) => String(x.value) === String(v));
    if (c) return c.color;
    return r.showOther === false ? null : (r.otherColor ?? OTHER_COLOR);
  }
  if (r.type === "graduated" || r.type === "choropleth") {
    let x = num(p[r.field ?? ""]);
    if (x !== null && r.type === "choropleth" && r.normalizeBy) {
      const d = num(p[r.normalizeBy]);
      x = d === null || d === 0 ? null : x / d;
    }
    if (x === null) return nullColor;
    const colors = r.colors ?? [];
    return colors[Math.min(colors.length - 1, classIndex(x, r.breaks ?? []))] ?? fallback;
  }
  for (const rule of r.rules ?? []) {
    if (zoom !== undefined && ((rule.minZoom !== undefined && zoom < rule.minZoom) || (rule.maxZoom !== undefined && zoom >= rule.maxZoom))) continue;
    if (ruleMatches(rule, p)) return rule.color;
  }
  return r.elseColor ?? null;
}

/** Template parts: literal text and field references. */
export function parseTemplate(t: string): Array<{ text: string } | { field: string }> {
  const out: Array<{ text: string } | { field: string }> = [];
  let buf = "";
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (c === "{" && t[i + 1] === "{") {
      buf += "{";
      i++;
    } else if (c === "}" && t[i + 1] === "}") {
      buf += "}";
      i++;
    } else if (c === "{") {
      const j = t.indexOf("}", i + 1);
      if (j < 0) {
        buf += t.slice(i);
        break;
      }
      if (buf) out.push({ text: buf });
      buf = "";
      out.push({ field: t.slice(i + 1, j).trim() });
      i = j;
    } else buf += c;
  }
  if (buf) out.push({ text: buf });
  return out;
}

function valueText(v: unknown): string {
  if (typeof v === "number") return Number.isInteger(v) ? String(v) : String(Math.round(v * 1000) / 1000);
  return String(v);
}

/** Label text of a feature, or null when a referenced field is missing or the text is empty. */
export function labelText(template: string, p: Props): string | null {
  let s = "";
  for (const part of parseTemplate(template)) {
    if ("text" in part) s += part.text;
    else {
      const v = p[part.field];
      if (missing(v) || v === "") return null;
      s += valueText(v);
    }
  }
  s = s.trim();
  return s ? s : null;
}

// ------------------------------------------------------------------ MapLibre compilation

const get = (f: string): ExpressionSpecification => ["get", f];
const isNull = (f: string): ExpressionSpecification => ["==", ["typeof", get(f)], "null"];
const toNum = (f: string): ExpressionSpecification => ["to-number", get(f), 0];

function conditionExpr(c: Condition): ExpressionSpecification {
  const notNull: ExpressionSpecification = ["!=", ["typeof", get(c.field)], "null"];
  switch (c.op) {
    case "isNull":
      return isNull(c.field);
    case "notNull":
      return notNull;
    case "in":
      return ["all", notNull, ["in", ["to-string", get(c.field)], ["literal", (Array.isArray(c.value) ? c.value : []).map(String)]]];
    default: {
      const op = { eq: "==", ne: "!=", lt: "<", le: "<=", gt: ">", ge: ">=" }[c.op] as "==" | "!=" | "<" | "<=" | ">" | ">=";
      if (typeof c.value === "number") return ["all", notNull, [op, ["to-number", get(c.field), Number.NaN], c.value]] as ExpressionSpecification;
      return ["all", notNull, [op, ["to-string", get(c.field)], String(c.value)]] as ExpressionSpecification;
    }
  }
}

export function ruleExpr(r: StyleRule): ExpressionSpecification {
  if (r.conditions.length === 0) return ["literal", true] as unknown as ExpressionSpecification;
  const parts = r.conditions.map(conditionExpr);
  return (r.match === "any" ? ["any", ...parts] : ["all", ...parts]) as ExpressionSpecification;
}

/** Fill/line/circle colour expression for non-rule renderers. */
export function colorExpr(r: Renderer | undefined, fallback: string): ExpressionSpecification | string {
  if (!r || r.type === "single" || r.type === "heatmap" || r.type === "rules") return fallback;
  const nullColor = r.nullColor ?? NULL_COLOR;
  const f = r.field ?? "";
  if (r.type === "categorized") {
    const cats = r.categories ?? [];
    const other = r.showOther === false ? "rgba(0,0,0,0)" : (r.otherColor ?? OTHER_COLOR);
    if (cats.length === 0) return ["case", isNull(f), nullColor, other];
    const m: unknown[] = ["match", ["to-string", get(f)]];
    const seen = new Set<string>();
    for (const c of cats) {
      const k = String(c.value);
      if (seen.has(k)) continue;
      seen.add(k);
      m.push(k, c.color);
    }
    m.push(other);
    return ["case", isNull(f), nullColor, m as ExpressionSpecification];
  }
  const colors = r.colors ?? [fallback];
  const breaks = r.breaks ?? [];
  let value: ExpressionSpecification = toNum(f);
  let nullTest: ExpressionSpecification = isNull(f);
  if (r.type === "choropleth" && r.normalizeBy) {
    value = ["/", toNum(f), toNum(r.normalizeBy)];
    nullTest = ["any", isNull(f), isNull(r.normalizeBy), ["==", toNum(r.normalizeBy), 0]];
  }
  if (breaks.length === 0) return ["case", nullTest, nullColor, colors[0] ?? fallback];
  const step: unknown[] = ["step", value, colors[0] ?? fallback];
  breaks.forEach((b, i) => step.push(b, colors[Math.min(colors.length - 1, i + 1)] ?? fallback));
  return ["case", nullTest, nullColor, step as ExpressionSpecification];
}

/** Hide features the renderer leaves out (categories without "other"). */
export function rendererFilter(r: Renderer | undefined): FilterSpecification | null {
  if (r?.type === "categorized" && r.showOther === false) {
    const f = r.field ?? "";
    return ["any", isNull(f), ["in", ["to-string", get(f)], ["literal", (r.categories ?? []).map((c) => String(c.value))]]] as FilterSpecification;
  }
  return null;
}

/** Label text expression: the template, or "" when a referenced field is missing. */
export function labelExpr(template: string): ExpressionSpecification {
  const parts = parseTemplate(template);
  const fields = parts.filter((p): p is { field: string } => "field" in p).map((p) => p.field);
  const concat: unknown[] = ["concat"];
  for (const p of parts) {
    if ("text" in p) concat.push(p.text);
    else concat.push(["case", ["==", ["typeof", get(p.field)], "number"], ["to-string", ["/", ["round", ["*", ["to-number", get(p.field)], 1000]], 1000]], ["to-string", get(p.field)]]);
  }
  const text: ExpressionSpecification = parts.length === 1 && "text" in (parts[0] as object) ? (parts[0] as { text: string }).text as unknown as ExpressionSpecification : (concat as ExpressionSpecification);
  if (fields.length === 0) return text;
  const present = fields.map((f) => ["all", ["!=", ["typeof", get(f)], "null"], ["!=", ["to-string", get(f)], ""]]);
  return ["case", ["all", ...present], text, ""] as unknown as ExpressionSpecification;
}

export interface LabelLayout {
  textField: ExpressionSpecification;
  sizePx: number;
  minzoom?: number;
  maxzoom?: number;
  placement: "point" | "line";
  allowOverlap: boolean;
  color: string;
  halo: string;
}

export function compileLabel(l: LabelStyle, geometry: string): LabelLayout {
  const g = geometry.toLowerCase();
  const placement = l.placement === "line" || (l.placement !== "point" && g.includes("line")) ? "line" : "point";
  return {
    textField: labelExpr(l.expression),
    sizePx: Math.round(((l.sizePt ?? 9) * 96) / 72),
    minzoom: l.minZoom,
    maxzoom: l.maxZoom,
    placement,
    allowOverlap: l.allowOverlap === true,
    color: l.color ?? "#222222",
    halo: l.haloColor ?? "#ffffff",
  };
}

// ------------------------------------------------------------------ legends

export interface LegendEntry {
  label: string;
  color: string;
  /** fill | line | point | ramp */
  swatch: "fill" | "line" | "point" | "ramp";
  outline?: string;
  ramp?: string[];
}

/** Compact number for legends (≤ 3 decimals, thousands separators). */
export function fmt(x: number): string {
  const a = Math.abs(x);
  const d = a >= 100 ? 0 : a >= 1 ? 2 : 3;
  let s = (Math.round(x * 10 ** d) / 10 ** d).toFixed(d);
  if (s.includes(".")) s = s.replace(/\.?0+$/, "");
  const [i, f] = s.split(".");
  return `${(i ?? "").replace(/\B(?=(\d{3})+(?!\d))/g, ",")}${f ? `.${f}` : ""}`;
}

export function classLabels(breaks: number[]): string[] {
  if (breaks.length === 0) return ["All values"];
  const out = [`< ${fmt(breaks[0] as number)}`];
  for (let i = 1; i < breaks.length; i++) out.push(`${fmt(breaks[i - 1] as number)} – < ${fmt(breaks[i] as number)}`);
  out.push(`≥ ${fmt(breaks[breaks.length - 1] as number)}`);
  return out;
}

export function swatchFor(geometry: string): "fill" | "line" | "point" {
  const g = geometry.toLowerCase();
  return g.includes("polygon") ? "fill" : g.includes("line") ? "line" : "point";
}

/** Legend entries derived from the same renderer the map and exports use. */
export function legendEntries(r: Renderer | undefined, layerName: string, geometry: string, fallback: string): LegendEntry[] {
  const sw = swatchFor(geometry);
  if (!r || r.type === "single") return [{ label: layerName, color: fallback, swatch: sw }];
  if (r.type === "heatmap") {
    const ramp = rampColors(r.ramp ?? "magma", 5);
    return [{ label: `Fewer → more ${r.weightField ? `(${r.weightField})` : "points"}`, color: ramp[ramp.length - 1] ?? fallback, swatch: "ramp", ramp }];
  }
  const out: LegendEntry[] = [];
  if (r.type === "categorized") {
    for (const c of r.categories ?? []) out.push({ label: c.label ?? String(c.value), color: c.color, swatch: sw });
    if (r.showOther !== false) out.push({ label: "Other", color: r.otherColor ?? OTHER_COLOR, swatch: sw });
  } else if (r.type === "graduated" || r.type === "choropleth") {
    const labels = classLabels(r.breaks ?? []);
    labels.forEach((label, i) => out.push({ label, color: (r.colors ?? [])[Math.min((r.colors ?? []).length - 1, i)] ?? fallback, swatch: sw }));
  } else if (r.type === "rules") {
    for (const rule of r.rules ?? []) out.push({ label: rule.label, color: rule.color, swatch: sw, outline: rule.outlineColor });
    if (r.elseColor) out.push({ label: "Other", color: r.elseColor, swatch: sw });
    return out;
  }
  out.push({ label: "No data", color: r.nullColor ?? NULL_COLOR, swatch: sw });
  return out;
}

// ------------------------------------------------------------------ scale

const EARTH = 40_075_016.686;
const M_PER_CSS_PX = 0.0254 / 96;

export function scaleForZoom(zoom: number, lat: number): number {
  return (EARTH * Math.cos((lat * Math.PI) / 180)) / (512 * 2 ** zoom * M_PER_CSS_PX);
}

export function zoomForScale(scale: number, lat: number): number {
  return Math.log2((EARTH * Math.cos((lat * Math.PI) / 180)) / (512 * scale * M_PER_CSS_PX));
}
