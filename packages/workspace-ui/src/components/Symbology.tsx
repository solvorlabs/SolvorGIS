/**
 * Style editor (Phase 7): single symbol, categorized, graduated, choropleth, heatmap and typed
 * rules, plus labels. Classes are computed from a bounded field summary on the host (all values,
 * or a disclosed sample) and stored in the renderer, so the map, the legend and every export use
 * the same breaks and categories.
 */
import type { Category, Condition, LabelStyle, Renderer, StyleRule } from "@solvor/contracts";
import { useState } from "react";
import { CATEGORICAL, NULL_COLOR, OTHER_COLOR, RAMPS, classify, legendEntries, parseTemplate, rampColors, type LegendEntry } from "../cartography";
import { errorText } from "../data";
import { type VectorLayerInfo, vectorLayerInfo } from "../layerinfo";
import { localId, updateNode } from "../project";
import { type Workspace, useWs } from "../store";

const TYPES: Array<{ id: Renderer["type"]; label: string }> = [
  { id: "single", label: "Single symbol" },
  { id: "categorized", label: "Categorized (unique values)" },
  { id: "graduated", label: "Graduated (classes)" },
  { id: "choropleth", label: "Choropleth (rate per area or total)" },
  { id: "heatmap", label: "Heatmap (point density)" },
  { id: "rules", label: "Rules (typed conditions)" },
];

const OPS: Array<{ id: Condition["op"]; label: string }> = [
  { id: "eq", label: "=" },
  { id: "ne", label: "≠" },
  { id: "lt", label: "<" },
  { id: "le", label: "≤" },
  { id: "gt", label: ">" },
  { id: "ge", label: "≥" },
  { id: "in", label: "is one of" },
  { id: "isNull", label: "is empty" },
  { id: "notNull", label: "has a value" },
];

export function LegendView({ entries, testId }: { entries: LegendEntry[]; testId?: string }) {
  return (
    <ul className="legend-list" aria-label="Legend" data-testid={testId}>
      {entries.map((e, i) => (
        <li key={i}>
          <span
            className={`legend-swatch ${e.swatch}`}
            aria-hidden="true"
            style={{ background: e.swatch === "ramp" && e.ramp ? `linear-gradient(90deg, ${e.ramp.join(",")})` : e.color, borderColor: e.outline }}
          />
          {e.label}
        </li>
      ))}
    </ul>
  );
}

/** Parse a typed value from the rule editor: numbers stay numbers, true/false stay booleans. */
function typedValue(raw: string, numeric: boolean): unknown {
  const t = raw.trim();
  if (numeric && t !== "" && Number.isFinite(Number(t))) return Number(t);
  if (t === "true" || t === "false") return t === "true";
  return raw;
}

export function SymbologyEditor({ ws, layerId }: { ws: Workspace; layerId: string }) {
  const doc = useWs(ws, (s) => s.doc);
  const catalog = useWs(ws, (s) => s.catalog);
  const datasets = useWs(ws, (s) => s.datasets);
  const info = vectorLayerInfo({ doc, catalog, datasets }, layerId);
  if (!info) return null;
  return <Editor ws={ws} info={info} />;
}

function Editor({ ws, info }: { ws: Workspace; info: VectorLayerInfo }) {
  const api = useWs(ws, (s) => s.transport.data?.cartography);
  const projectId = useWs(ws, (s) => s.projectId);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const layer = info.layer;
  const r: Renderer = layer.style?.renderer ?? { type: "single" };
  const label: LabelStyle | undefined = layer.style?.label;
  const numeric = info.fields.filter((f) => f.numeric);
  const isNumeric = (name?: string) => info.fields.some((f) => f.name === name && f.numeric);

  const save = (patch: { renderer?: Renderer | undefined; label?: LabelStyle | undefined }) => {
    ws.getState().setTree((t) => updateNode(t, layer.id, { style: { ...(layer.style ?? {}), ...patch } }));
  };
  const setR = (patch: Partial<Renderer>) => save({ renderer: { ...r, ...patch } });

  /** Ask the host for a bounded summary and derive classes or categories from it. */
  const compute = async (next: Renderer) => {
    if (!api || !next.field) return save({ renderer: next });
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.summary(projectId, info.source, next.field, { normalizeBy: next.type === "choropleth" ? next.normalizeBy : undefined });
      const summary = { sampled: s.sampled, sampleSize: s.sample.length, total: s.count, computedAt: new Date().toISOString() };
      if (next.type === "categorized") {
        const cats: Category[] = s.categories.slice(0, 12).map(([v], i) => ({ value: isNumeric(next.field) && Number.isFinite(Number(v)) ? Number(v) : v, label: v, color: CATEGORICAL[i % CATEGORICAL.length] as string }));
        save({ renderer: { ...next, categories: cats, showOther: next.showOther ?? true, summary: { sampled: s.distinct > cats.length, sampleSize: cats.length, total: s.count, computedAt: summary.computedAt } } });
        setMsg(s.distinct > cats.length ? `${s.distinct.toLocaleString()} distinct values: the ${cats.length} most common have their own colour, the rest are “Other”.` : `${cats.length} categories.`);
      } else {
        if (s.kind !== "numeric") throw new Error(`“${next.field}” is not numeric; use Categorized for text values.`);
        const k = next.classes ?? 5;
        const method = next.method === "manual" ? "manual" : (next.method ?? "quantile");
        const breaks = method === "manual" ? (next.breaks ?? []) : classify(s.sample, method, k);
        const colors = rampColors(next.ramp ?? (next.type === "choropleth" ? "oranges" : "blues"), breaks.length + 1);
        save({ renderer: { ...next, method, classes: k, breaks, colors, summary } });
        setMsg(`${breaks.length + 1} classes from ${s.sampled ? `a sample of ${s.sample.length.toLocaleString()} of ${s.count.toLocaleString()} values` : `all ${s.count.toLocaleString()} values`}${s.nulls ? `; ${s.nulls.toLocaleString()} features without a value are “No data”` : ""}.`);
      }
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const changeType = (type: Renderer["type"]) => {
    // Keep the field when it suits the new style; otherwise prefer a category-like field
    // (class, type, kind…) for unique values and the first numeric field for classes.
    const fits = (n?: string) => !!n && (type === "categorized" || isNumeric(n));
    const preferred = info.fields.find((f) => !f.numeric && /^(class|type|kind|category|subclass|landuse|amenity)$/i.test(f.name))?.name;
    const field = fits(r.field) ? r.field : type === "categorized" || type === "rules" ? (preferred ?? info.fields.find((f) => !f.numeric)?.name ?? info.fields[0]?.name) : numeric[0]?.name;
    if (type === "single") return save({ renderer: undefined });
    if (type === "heatmap") return save({ renderer: { type, ramp: r.ramp ?? "magma", radiusPx: 20, intensity: 1, ...(r.weightField ? { weightField: r.weightField } : {}) } });
    if (type === "rules") return save({ renderer: { type, rules: r.rules ?? [], elseColor: r.elseColor } });
    const next: Renderer = { type, field, ...(type === "categorized" ? {} : { method: "quantile", classes: 5, ramp: type === "choropleth" ? "oranges" : "blues" }), nullColor: NULL_COLOR };
    // Switch at once (the editor shows the new controls); classes follow from the summary.
    save({ renderer: next });
    void compute(next);
  };

  const legend = legendEntries(r.type === "single" ? undefined : r, info.name, info.geometry, info.fallback);
  const sampled = r.summary?.sampled;

  return (
    <div className="symbology" aria-label={`${info.name} symbology`} data-testid="symbology">
      <label className="field">
        Style
        <select value={r.type} onChange={(e) => changeType(e.target.value as Renderer["type"])} data-testid="renderer-type">
          {TYPES.filter((t) => t.id !== "heatmap" || info.geometry === "point" || info.geometry === "any").map((t) => (
            <option key={t.id} value={t.id}>
              {t.label}
            </option>
          ))}
        </select>
      </label>

      {(r.type === "categorized" || r.type === "graduated" || r.type === "choropleth") && (
        <div className="row2">
          <label className="field">
            Field
            <select value={r.field ?? ""} onChange={(e) => void compute({ ...r, field: e.target.value, ...(r.type === "categorized" ? { categories: [] } : {}) })} data-testid="renderer-field">
              {(r.type === "categorized" ? info.fields : numeric).map((f) => (
                <option key={f.name} value={f.name}>
                  {f.name}
                </option>
              ))}
            </select>
          </label>
          {r.type === "choropleth" && (
            <label className="field">
              Divide by
              <select value={r.normalizeBy ?? ""} onChange={(e) => void compute({ ...r, normalizeBy: e.target.value || undefined })}>
                <option value="">(nothing: totals)</option>
                {numeric.filter((f) => f.name !== r.field).map((f) => (
                  <option key={f.name} value={f.name}>
                    {f.name}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
      )}

      {(r.type === "graduated" || r.type === "choropleth") && (
        <>
          <div className="row3">
            <label className="field">
              Method
              <select value={r.method ?? "quantile"} onChange={(e) => void compute({ ...r, method: e.target.value as Renderer["method"] })} data-testid="renderer-method">
                <option value="quantile">Quantile</option>
                <option value="equalInterval">Equal interval</option>
                <option value="jenks">Natural breaks</option>
                <option value="manual">Manual</option>
              </select>
            </label>
            <label className="field">
              Classes
              <input type="number" min={2} max={12} value={r.classes ?? 5} onChange={(e) => void compute({ ...r, classes: Math.max(2, Math.min(12, Number(e.target.value) || 5)) })} data-testid="renderer-classes" />
            </label>
            <label className="field">
              Colours
              <select value={r.ramp ?? "blues"} onChange={(e) => setR({ ramp: e.target.value, colors: rampColors(e.target.value, (r.breaks?.length ?? 0) + 1) })}>
                {Object.keys(RAMPS).map((k) => (
                  <option key={k} value={k}>
                    {k}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {r.method === "manual" && (
            <label className="field">
              Breaks (ascending, comma-separated; a value equal to a break goes to the upper class)
              <input
                defaultValue={(r.breaks ?? []).join(", ")}
                onBlur={(e) => {
                  const b = e.target.value.split(",").map((x) => Number(x.trim())).filter(Number.isFinite).sort((a, c) => a - c);
                  setR({ breaks: [...new Set(b)], colors: rampColors(r.ramp ?? "blues", new Set(b).size + 1) });
                }}
              />
            </label>
          )}
        </>
      )}

      {r.type === "categorized" && (
        <>
          <ul className="class-list" aria-label="Categories">
            {(r.categories ?? []).map((c, i) => (
              <li key={i}>
                <input type="color" value={c.color} aria-label={`Colour for ${c.label ?? String(c.value)}`} onChange={(e) => setR({ categories: (r.categories ?? []).map((x, j) => (j === i ? { ...x, color: e.target.value } : x)) })} />
                <input value={c.label ?? String(c.value)} aria-label={`Legend label for ${String(c.value)}`} onChange={(e) => setR({ categories: (r.categories ?? []).map((x, j) => (j === i ? { ...x, label: e.target.value } : x)) })} />
                <button type="button" className="icon-btn" aria-label={`Remove ${String(c.value)}`} onClick={() => setR({ categories: (r.categories ?? []).filter((_, j) => j !== i) })}>
                  ×
                </button>
              </li>
            ))}
          </ul>
          <div className="row2">
            <label className="check">
              <input type="checkbox" checked={r.showOther !== false} onChange={(e) => setR({ showOther: e.target.checked })} />
              Show other values
            </label>
            <label className="field inline">
              Other
              <input type="color" value={r.otherColor ?? OTHER_COLOR} onChange={(e) => setR({ otherColor: e.target.value })} />
            </label>
          </div>
        </>
      )}

      {(r.type === "graduated" || r.type === "choropleth" || r.type === "categorized") && (
        <label className="field inline">
          No data
          <input type="color" value={r.nullColor ?? NULL_COLOR} onChange={(e) => setR({ nullColor: e.target.value })} aria-label="Colour for features without a value" />
        </label>
      )}

      {(r.type === "graduated" || r.type === "choropleth") && (r.colors?.length ?? 0) > 0 && (
        <ul className="class-list" aria-label="Class colours">
          {(r.colors ?? []).map((c, i) => (
            <li key={i}>
              <input type="color" value={c} aria-label={`Colour of class ${i + 1}`} onChange={(e) => setR({ colors: (r.colors ?? []).map((x, j) => (j === i ? e.target.value : x)) })} />
              <span>{legend[i]?.label}</span>
              <span />
            </li>
          ))}
        </ul>
      )}

      {r.type === "heatmap" && (
        <div className="row3">
          <label className="field">
            Weight
            <select value={r.weightField ?? ""} onChange={(e) => setR({ weightField: e.target.value || undefined })}>
              <option value="">(each point 1)</option>
              {numeric.map((f) => (
                <option key={f.name} value={f.name}>
                  {f.name}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            Radius px
            <input type="number" min={1} max={100} value={r.radiusPx ?? 20} onChange={(e) => setR({ radiusPx: Math.max(1, Math.min(100, Number(e.target.value) || 20)) })} />
          </label>
          <label className="field">
            Intensity
            <input type="number" min={0.1} max={10} step={0.1} value={r.intensity ?? 1} onChange={(e) => setR({ intensity: Math.max(0.1, Math.min(10, Number(e.target.value) || 1)) })} />
          </label>
        </div>
      )}

      {r.type === "rules" && <RulesEditor info={info} rules={r.rules ?? []} elseColor={r.elseColor} onChange={(rules, elseColor) => setR({ rules, elseColor })} />}

      {busy && <p className="muted" role="status">Computing classes…</p>}
      {msg && (
        <p className="disclosure" role="status" data-testid="symbology-message">
          {msg}
        </p>
      )}
      {!msg && r.summary && (
        <p className="disclosure" data-testid="symbology-disclosure">
          {sampled ? `Classes from a sample of ${r.summary.sampleSize?.toLocaleString()} of ${r.summary.total?.toLocaleString()} values.` : `Classes from all ${r.summary.total?.toLocaleString()} values.`}
        </p>
      )}
      {r.type !== "single" && <LegendView entries={legend} testId="layer-legend" />}

      <LabelEditor info={info} label={label} onChange={(l) => save({ label: l })} />
    </div>
  );
}

function RulesEditor({ info, rules, elseColor, onChange }: { info: VectorLayerInfo; rules: StyleRule[]; elseColor?: string; onChange: (r: StyleRule[], elseColor?: string) => void }) {
  const set = (i: number, patch: Partial<StyleRule>) => onChange(rules.map((x, j) => (j === i ? { ...x, ...patch } : x)), elseColor);
  const isNum = (f: string) => info.fields.some((x) => x.name === f && x.numeric);
  return (
    <fieldset>
      <legend>Rules (the first matching rule wins)</legend>
      {rules.map((rule, i) => (
        <div key={rule.id} className="rule-card" data-testid={`rule-${i}`}>
          <div className="row2">
            <input value={rule.label} aria-label="Rule label" onChange={(e) => set(i, { label: e.target.value })} />
            <input type="color" value={rule.color} aria-label={`Colour for ${rule.label}`} onChange={(e) => set(i, { color: e.target.value })} />
          </div>
          {rule.conditions.map((c, k) => (
            <div key={k} className="cond-row">
              <select value={c.field} aria-label="Field" onChange={(e) => set(i, { conditions: rule.conditions.map((x, j) => (j === k ? { ...x, field: e.target.value } : x)) })}>
                {info.fields.map((f) => (
                  <option key={f.name} value={f.name}>
                    {f.name}
                  </option>
                ))}
              </select>
              <select value={c.op} aria-label="Test" onChange={(e) => set(i, { conditions: rule.conditions.map((x, j) => (j === k ? { ...x, op: e.target.value as Condition["op"] } : x)) })}>
                {OPS.map((o) => (
                  <option key={o.id} value={o.id}>
                    {o.label}
                  </option>
                ))}
              </select>
              {c.op === "isNull" || c.op === "notNull" ? (
                <span />
              ) : (
                <input
                  defaultValue={Array.isArray(c.value) ? c.value.join(", ") : String(c.value ?? "")}
                  aria-label="Value"
                  onBlur={(e) => {
                    const v = c.op === "in" ? e.target.value.split(",").map((x) => typedValue(x, isNum(c.field))) : typedValue(e.target.value, isNum(c.field));
                    set(i, { conditions: rule.conditions.map((x, j) => (j === k ? { ...x, value: v } : x)) });
                  }}
                />
              )}
              <button type="button" className="icon-btn" aria-label="Remove condition" onClick={() => set(i, { conditions: rule.conditions.filter((_, j) => j !== k) })}>
                ×
              </button>
            </div>
          ))}
          <div className="row-actions">
            <button data-tip="Add a test to this rule" type="button" className="link-btn" onClick={() => set(i, { conditions: [...rule.conditions, { field: info.fields[0]?.name ?? "", op: "eq", value: "" }] })}>
              Add condition
            </button>
            <select value={rule.match ?? "all"} aria-label="Combine conditions" onChange={(e) => set(i, { match: e.target.value as StyleRule["match"] })}>
              <option value="all">all must match</option>
              <option value="any">any may match</option>
            </select>
            <button data-tip="Delete this rule" type="button" className="link-btn" onClick={() => onChange(rules.filter((_, j) => j !== i), elseColor)}>
              Remove rule
            </button>
          </div>
          <div className="row2">
            <label className="field">
              From zoom
              <input type="number" min={0} max={24} value={rule.minZoom ?? ""} onChange={(e) => set(i, { minZoom: e.target.value === "" ? undefined : Number(e.target.value) })} />
            </label>
            <label className="field">
              To zoom
              <input type="number" min={0} max={24} value={rule.maxZoom ?? ""} onChange={(e) => set(i, { maxZoom: e.target.value === "" ? undefined : Number(e.target.value) })} />
            </label>
          </div>
        </div>
      ))}
      <button data-tip="Add a colour rule"
        type="button"
        className="btn"
        data-testid="add-rule"
        onClick={() => onChange([...rules, { id: localId("rule"), label: `Rule ${rules.length + 1}`, conditions: [{ field: info.fields[0]?.name ?? "", op: "eq", value: "" }], color: CATEGORICAL[rules.length % CATEGORICAL.length] as string }], elseColor)}
      >
        Add rule
      </button>
      <label className="check">
        <input type="checkbox" checked={!!elseColor} onChange={(e) => onChange(rules, e.target.checked ? OTHER_COLOR : undefined)} />
        Show features no rule matches
      </label>
      {elseColor && <input type="color" value={elseColor} aria-label="Colour for unmatched features" onChange={(e) => onChange(rules, e.target.value)} />}
    </fieldset>
  );
}

function LabelEditor({ info, label, onChange }: { info: VectorLayerInfo; label?: LabelStyle; onChange: (l: LabelStyle | undefined) => void }) {
  const [draft, setDraft] = useState(label?.expression ?? "");
  const unknown = parseTemplate(draft).flatMap((p) => ("field" in p && !info.fields.some((f) => f.name === p.field) ? [p.field] : []));
  const set = (patch: Partial<LabelStyle>) => label && onChange({ ...label, ...patch });
  return (
    <fieldset>
      <legend>Labels</legend>
      <label className="field">
        Label text (fields in braces, for example {"{name} ({height} m)"})
        <input
          value={draft}
          data-testid="label-expression"
          onChange={(e) => setDraft(e.target.value)}
          onBlur={() => onChange(draft.trim() ? { ...(label ?? {}), expression: draft } : undefined)}
          onKeyDown={(e) => e.key === "Enter" && onChange(draft.trim() ? { ...(label ?? {}), expression: draft } : undefined)}
          list={`fields-${info.layer.id}`}
        />
        <datalist id={`fields-${info.layer.id}`}>
          {info.fields.map((f) => (
            <option key={f.name} value={`{${f.name}}`} />
          ))}
        </datalist>
      </label>
      {unknown.length > 0 && <p className="warning">Not a field of this layer: {unknown.join(", ")}. Features without the field get no label.</p>}
      {label && (
        <>
          <div className="row3">
            <label className="field">
              From zoom
              <input type="number" min={0} max={24} value={label.minZoom ?? ""} onChange={(e) => set({ minZoom: e.target.value === "" ? undefined : Number(e.target.value) })} />
            </label>
            <label className="field">
              To zoom
              <input type="number" min={0} max={24} value={label.maxZoom ?? ""} onChange={(e) => set({ maxZoom: e.target.value === "" ? undefined : Number(e.target.value) })} />
            </label>
            <label className="field">
              Size pt
              <input type="number" min={4} max={48} value={label.sizePt ?? 9} onChange={(e) => set({ sizePt: Math.max(4, Math.min(48, Number(e.target.value) || 9)) })} />
            </label>
          </div>
          <div className="row3">
            <label className="field">
              Placement
              <select value={label.placement ?? "auto"} onChange={(e) => set({ placement: e.target.value as LabelStyle["placement"] })}>
                <option value="auto">Automatic</option>
                <option value="point">At the feature</option>
                <option value="line">Along lines</option>
              </select>
            </label>
            <label className="field">
              Colour
              <input type="color" value={label.color ?? "#222222"} onChange={(e) => set({ color: e.target.value })} />
            </label>
            <label className="field">
              Halo
              <input type="color" value={label.haloColor ?? "#ffffff"} onChange={(e) => set({ haloColor: e.target.value })} />
            </label>
          </div>
          <label className="check">
            <input type="checkbox" checked={!!label.allowOverlap} onChange={(e) => set({ allowOverlap: e.target.checked })} />
            Allow overlapping labels (otherwise overlapping labels are left out)
          </label>
        </>
      )}
    </fieldset>
  );
}
