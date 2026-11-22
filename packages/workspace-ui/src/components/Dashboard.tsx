/**
 * Charts and the saved dashboard (Phase 7). Charts read aggregates from the host (the same
 * store or public file the map draws). Clicking a bar applies an explicit filter to the map
 * (`crossFilter`, shown as a chip with reset); the chart that set it keeps showing every bar,
 * other charts of the same layer show the filtered numbers, and nothing the map does feeds back
 * into a filter. Every chart has a data table alternative.
 */
import type { ChartSpec, Dashboard, DashboardWidget, ProjectDocument } from "@solvor/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { type Aggregate, type AggregateRow, errorText } from "../data";
import { chartableLayers, vectorLayerInfo } from "../layerinfo";
import { localId } from "../project";
import { type Workspace, useWs } from "../store";

const fmtNum = (v: number) => (Math.abs(v) >= 1000 || Number.isInteger(v) ? Math.round(v).toLocaleString("en-US") : v.toLocaleString("en-US", { maximumFractionDigits: 2 }));

export function FilterChip({ ws }: { ws: Workspace }) {
  const cf = useWs(ws, (s) => s.crossFilter);
  const layerName = useWs(ws, (s) => (cf ? (vectorLayerInfo(s, cf.layerId)?.name ?? "layer") : ""));
  if (!cf) return null;
  return (
    <div className="filter-chip" role="status" data-testid="filter-chip">
      <span>
        Filter: <strong>{cf.label}</strong> on {layerName}
      </span>
      <button data-tip="Show all features again"
        type="button"
        data-testid="filter-reset"
        onClick={() => {
          ws.setState({ crossFilter: null });
          ws.getState().announce("Chart filter removed. The map shows every feature.");
        }}
      >
        Reset
      </button>
    </div>
  );
}

function useNarrow(): boolean {
  const q = "(max-width: 767px)";
  const [narrow, setNarrow] = useState(() => typeof window !== "undefined" && window.matchMedia?.(q).matches);
  useEffect(() => {
    const m = window.matchMedia?.(q);
    if (!m) return;
    const on = () => setNarrow(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  return Boolean(narrow);
}

function dashboardsOf(doc: ProjectDocument): Dashboard[] {
  return (doc.dashboards ?? []) as Dashboard[];
}

function chartsOf(doc: ProjectDocument): ChartSpec[] {
  return (doc.charts ?? []) as ChartSpec[];
}

function saveDash(ws: Workspace, fn: (d: Dashboard, charts: ChartSpec[]) => { dash: Dashboard; charts: ChartSpec[] }) {
  ws.getState().update((doc) => {
    const all = dashboardsOf(doc);
    const cur = all[0] ?? { id: localId("dash"), name: "Dashboard", widgets: [] };
    const { dash, charts } = fn(cur, chartsOf(doc));
    return { ...doc, dashboards: [dash, ...all.slice(1)] as ProjectDocument["dashboards"], charts: charts as ProjectDocument["charts"] };
  });
}

export function DashboardPanel({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const narrow = useNarrow();
  const dash = dashboardsOf(doc)[0];
  const charts = chartsOf(doc);
  const key = (w: DashboardWidget) => (narrow ? (w.narrowOrder ?? w.order) : w.order);
  const widgets = [...(dash?.widgets ?? [])].sort((a, b) => key(a) - key(b));
  const [adding, setAdding] = useState(false);

  const move = (w: DashboardWidget, delta: -1 | 1, which: "order" | "narrowOrder") => {
    saveDash(ws, (d, cs) => {
      const field = (x: DashboardWidget) => (which === "order" ? x.order : (x.narrowOrder ?? x.order));
      const sorted = [...d.widgets].sort((a, b) => field(a) - field(b));
      const i = sorted.findIndex((x) => x.id === w.id);
      const j = i + delta;
      if (i < 0 || j < 0 || j >= sorted.length) return { dash: d, charts: cs };
      const a = sorted[i] as DashboardWidget;
      sorted[i] = sorted[j] as DashboardWidget;
      sorted[j] = a;
      const widgetsNext = sorted.map((x, k) => (which === "order" ? { ...x, order: k } : { ...x, narrowOrder: k }));
      return { dash: { ...d, widgets: widgetsNext }, charts: cs };
    });
    ws.getState().announce(`Moved ${delta < 0 ? "up" : "down"}${which === "narrowOrder" ? " on narrow screens" : ""}.`);
  };
  const remove = (w: DashboardWidget) => {
    saveDash(ws, (d, cs) => ({ dash: { ...d, widgets: d.widgets.filter((x) => x.id !== w.id) }, charts: w.chartId ? cs.filter((c) => c.id !== w.chartId) : cs }));
    const cf = ws.getState().crossFilter;
    if (cf?.sourceId && cf.sourceId === w.chartId) ws.setState({ crossFilter: null });
  };

  return (
    <section className="panel dashboard-panel" aria-label="Dashboard">
      <header className="panel-head">
        <h2>{dash?.name ?? "Dashboard"}</h2>
        <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close dashboard" onClick={() => ws.getState().openPanel(null)}>
          ×
        </button>
      </header>
      <p className="muted">Click a bar to filter the map to those features. The filter chip on the map resets it.</p>
      {!readOnly && !adding && (
        <button data-tip="Chart a layer's attributes" type="button" className="btn" data-testid="add-chart" onClick={() => setAdding(true)}>
          Add chart
        </button>
      )}
      {adding && <ChartForm ws={ws} onDone={() => setAdding(false)} />}
      {widgets.length === 0 && !adding && <p className="muted">No charts yet.</p>}
      <div className="dashboard" data-testid="dashboard">
        {widgets.map((w, i) => {
          const chart = charts.find((c) => c.id === w.chartId);
          return (
            <article key={w.id} className="widget" aria-label={chart?.title ?? "Summary"} data-testid={`widget-${w.id}`}>
              {chart ? (
                <ChartWidget ws={ws} chart={chart} />
              ) : w.kind === "map" ? (
                <div className="widget-head">
                  <h3>Map</h3>
                  <span className="muted">The workspace map, filtered by the charts</span>
                </div>
              ) : w.kind === "chart" ? (
                <p className="warning">This chart is missing from the project.</p>
              ) : (
                <SummaryWidget ws={ws} layerId={w.layerId ?? ""} />
              )}
              {!readOnly && (
                <div className="row-actions widget-actions" aria-label="Arrange">
                  <button type="button" className="icon-btn" aria-label="Move up" disabled={i === 0} onClick={() => move(w, -1, narrow ? "narrowOrder" : "order")}>
                    ↑
                  </button>
                  <button type="button" className="icon-btn" aria-label="Move down" disabled={i === widgets.length - 1} onClick={() => move(w, 1, narrow ? "narrowOrder" : "order")}>
                    ↓
                  </button>
                  <span className="muted">{narrow ? "Order on narrow screens" : "Order"}</span>
                  <button data-tip="Remove from the dashboard" type="button" className="link-btn" onClick={() => remove(w)}>
                    Remove
                  </button>
                </div>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}

function ChartForm({ ws, onDone }: { ws: Workspace; onDone: () => void }) {
  const doc = useWs(ws, (s) => s.doc);
  const catalog = useWs(ws, (s) => s.catalog);
  const datasets = useWs(ws, (s) => s.datasets);
  const layers = useMemo(() => chartableLayers({ doc, catalog, datasets }), [doc, catalog, datasets]);
  const [layerId, setLayerId] = useState(layers[0]?.layer.id ?? "");
  const info = layers.find((l) => l.layer.id === layerId);
  const [type, setType] = useState<ChartSpec["type"]>("bar");
  const [field, setField] = useState("");
  const [valueOp, setValueOp] = useState<NonNullable<ChartSpec["valueOp"]>>("count");
  const [valueField, setValueField] = useState("");
  const [title, setTitle] = useState("");
  const fields = info?.fields ?? [];
  const numeric = fields.filter((f) => f.numeric);
  const usable = type === "histogram" ? numeric : fields;
  const f = field && usable.some((x) => x.name === field) ? field : (usable[0]?.name ?? "");
  if (layers.length === 0) {
    return (
      <p className="muted">
        Charts read vector layers with attributes. Add one from Browse Data or Add Data first.{" "}
        <button data-tip="Close" type="button" className="link-btn" onClick={onDone}>
          Close
        </button>
      </p>
    );
  }
  return (
    <form
      className="symbology"
      aria-label="New chart"
      onSubmit={(e) => {
        e.preventDefault();
        if (!info || !f) return;
        const chart: ChartSpec = {
          id: localId("chart"),
          title: title.trim() || `${info.name}: ${f}`,
          layerId,
          type,
          field: f,
          ...(type !== "histogram" && valueOp !== "count" && valueField ? { valueOp, valueField } : { valueOp: "count" }),
          ...(type === "histogram" ? { bins: 10 } : { limit: 12 }),
        };
        saveDash(ws, (d, cs) => {
          const order = d.widgets.length;
          return { dash: { ...d, widgets: [...d.widgets, { id: localId("w"), kind: "chart", chartId: chart.id, order, narrowOrder: order }] }, charts: [...cs, chart] };
        });
        ws.getState().announce(`Chart “${chart.title}” added.`);
        onDone();
      }}
    >
      <label className="field">
        Layer
        <select value={layerId} onChange={(e) => setLayerId(e.target.value)} data-testid="chart-layer">
          {layers.map((l) => (
            <option key={l.layer.id} value={l.layer.id}>
              {l.name}
            </option>
          ))}
        </select>
      </label>
      <div className="row2">
        <label className="field">
          Chart
          <select value={type} onChange={(e) => setType(e.target.value as ChartSpec["type"])} data-testid="chart-type">
            <option value="bar">Bar (categories)</option>
            <option value="line">Line (ordered values)</option>
            <option value="histogram">Histogram (numeric)</option>
          </select>
        </label>
        <label className="field">
          Field
          <select value={f} onChange={(e) => setField(e.target.value)} data-testid="chart-field">
            {usable.map((x) => (
              <option key={x.name} value={x.name}>
                {x.name}
              </option>
            ))}
          </select>
        </label>
      </div>
      {type !== "histogram" && (
        <div className="row2">
          <label className="field">
            Value
            <select value={valueOp} onChange={(e) => setValueOp(e.target.value as NonNullable<ChartSpec["valueOp"]>)}>
              <option value="count">Count of features</option>
              <option value="sum">Sum of</option>
              <option value="mean">Mean of</option>
              <option value="min">Minimum of</option>
              <option value="max">Maximum of</option>
            </select>
          </label>
          {valueOp !== "count" && (
            <label className="field">
              Of field
              <select value={valueField} onChange={(e) => setValueField(e.target.value)}>
                <option value="">Choose…</option>
                {numeric.map((x) => (
                  <option key={x.name} value={x.name}>
                    {x.name}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
      )}
      <label className="field">
        Title
        <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder={info && f ? `${info.name}: ${f}` : ""} />
      </label>
      <div className="export-row">
        <button data-tip="Add the chart" type="submit" className="btn primary" disabled={!f} data-testid="chart-save">
          Add
        </button>
        <button data-tip="Discard this chart" type="button" className="btn" onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/** Aggregates of a chart, refetched when its spec or the filter from another chart changes. */
function useAggregate(ws: Workspace, chart: ChartSpec): { data: Aggregate | null; error: string | null; filtered: boolean } {
  const api = useWs(ws, (s) => s.transport.data?.cartography);
  const projectId = useWs(ws, (s) => s.projectId);
  const doc = useWs(ws, (s) => s.doc);
  const catalog = useWs(ws, (s) => s.catalog);
  const datasets = useWs(ws, (s) => s.datasets);
  const source = useMemo(() => vectorLayerInfo({ doc, catalog, datasets }, chart.layerId)?.source ?? null, [doc, catalog, datasets, chart.layerId]);
  const revision = source?.kind === "dataset" ? (datasets[source.id]?.revision ?? 0) : 0;
  const cf = useWs(ws, (s) => s.crossFilter);
  // The chart that set the filter is not filtered by it (no feedback loop).
  const filter = cf && cf.layerId === chart.layerId && cf.sourceId !== chart.id ? cf.conditions : [];
  const key = JSON.stringify([chart.type, chart.field, chart.valueOp, chart.valueField, chart.bins, chart.limit, source, filter, revision]);
  const [state, setState] = useState<{ data: Aggregate | null; error: string | null }>({ data: null, error: null });
  const seq = useRef(0);
  useEffect(() => {
    if (!api || !source) {
      setState({ data: null, error: api ? "This chart's layer is not in the project." : "Charts are not available here." });
      return;
    }
    const n = ++seq.current;
    api
      .aggregate(projectId === "public" ? "" : projectId, source, {
        type: chart.type,
        field: chart.field,
        valueOp: chart.valueOp ?? "count",
        valueField: chart.valueField,
        bins: chart.bins,
        limit: chart.limit,
        filter,
      })
      .then((data) => n === seq.current && setState({ data, error: null }))
      .catch((e: unknown) => n === seq.current && setState({ data: null, error: errorText(e) }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, api, projectId]);
  return { ...state, filtered: filter.length > 0 };
}

const W = 340;
const H = 170;
const PAD = { l: 44, r: 8, t: 8, b: 40 };

export function ChartWidget({ ws, chart }: { ws: Workspace; chart: ChartSpec }) {
  const { data, error, filtered } = useAggregate(ws, chart);
  const cf = useWs(ws, (s) => s.crossFilter);
  const [table, setTable] = useState(false);
  const mine = cf?.sourceId === chart.id;
  const isActive = (r: AggregateRow) => mine && cf?.label === `${chart.title}: ${r.label}`;
  const value = (r: AggregateRow) => (chart.valueOp && chart.valueOp !== "count" ? (r.value ?? 0) : r.count);
  const choose = (r: AggregateRow) => {
    const label = `${chart.title}: ${r.label}`;
    if (cf?.sourceId === chart.id && cf.label === label) {
      ws.setState({ crossFilter: null });
      ws.getState().announce("Chart filter removed.");
      return;
    }
    ws.setState({ crossFilter: { layerId: chart.layerId, conditions: r.conditions, label, sourceId: chart.id } });
    ws.getState().announce(`Map filtered to ${r.label} (${fmtNum(r.count)} features).`);
  };
  const measured = !!chart.valueOp && chart.valueOp !== "count";
  const opText = measured ? `${chart.valueOp} of ${chart.valueField}` : "count";
  const rows = data?.rows ?? [];
  const max = Math.max(1e-9, ...rows.map(value));
  const iw = W - PAD.l - PAD.r;
  const ih = H - PAD.t - PAD.b;
  const bw = rows.length ? iw / rows.length : iw;
  const y = (v: number) => PAD.t + ih - (Math.max(0, v) / max) * ih;
  const summary = rows.map((r) => `${r.label}: ${fmtNum(value(r))}`).join("; ");
  return (
    <>
      <div className="widget-head">
        <h3>{chart.title}</h3>
        <button data-tip={table ? "Show the chart" : "Show the numbers as a table"} type="button" className="link-btn" aria-pressed={table} onClick={() => setTable(!table)} data-testid={`chart-table-${chart.id}`}>
          {table ? "Chart" : "Data table"}
        </button>
      </div>
      <p className="muted" style={{ margin: 0, fontSize: 11 }}>
        {chart.type === "histogram" ? `Histogram of ${chart.field}` : `${opText} by ${chart.field}`}
        {filtered ? " · filtered by another chart" : ""}
      </p>
      {error && <p className="warning">{error}</p>}
      {data && !table && (
        <svg className="chart-svg" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${chart.title}. ${summary}`} data-testid={`chart-${chart.id}`}>
          <line x1={PAD.l} x2={W - PAD.r} y1={PAD.t + ih} y2={PAD.t + ih} stroke="currentColor" opacity={0.3} />
          <text x={PAD.l - 4} y={PAD.t + 8} textAnchor="end">
            {fmtNum(max)}
          </text>
          <text x={PAD.l - 4} y={PAD.t + ih} textAnchor="end">
            0
          </text>
          {chart.type === "line" && rows.length > 1 && (
            <polyline
              fill="none"
              stroke="var(--accent)"
              strokeWidth={2}
              points={rows.map((r, i) => `${PAD.l + bw * i + bw / 2},${y(value(r))}`).join(" ")}
            />
          )}
          {rows.map((r, i) => {
            const x = PAD.l + bw * i;
            const active = isActive(r);
            const dim = mine && !active;
            const label = `${r.label}: ${fmtNum(value(r))}${measured ? ` (${fmtNum(r.count)} features)` : ""}. Press Enter to filter the map.`;
            const onKey = (e: React.KeyboardEvent) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                choose(r);
              }
            };
            return (
              <g key={r.key}>
                {chart.type === "line" ? (
                  <circle className="bar" cx={x + bw / 2} cy={y(value(r))} r={active ? 6 : 4} fill={dim ? "var(--line)" : "var(--accent)"} role="button" tabIndex={0} aria-label={label} aria-pressed={active} onClick={() => choose(r)} onKeyDown={onKey} data-key={r.key} />
                ) : (
                  <rect
                    className="bar"
                    x={x + (chart.type === "histogram" ? 0.5 : bw * 0.12)}
                    width={Math.max(1, chart.type === "histogram" ? bw - 1 : bw * 0.76)}
                    y={y(value(r))}
                    height={Math.max(0, PAD.t + ih - y(value(r)))}
                    fill={active ? "var(--accent)" : dim ? "var(--line)" : "var(--accent)"}
                    opacity={active || !mine ? 0.9 : 0.45}
                    role="button"
                    tabIndex={0}
                    aria-label={label}
                    aria-pressed={active}
                    onClick={() => choose(r)}
                    onKeyDown={onKey}
                    data-key={r.key}
                  >
                    <title>{label}</title>
                  </rect>
                )}
                {(rows.length <= 12 || i % Math.ceil(rows.length / 12) === 0) && (
                  <text x={x + bw / 2} y={H - PAD.b + 12} textAnchor="end" transform={`rotate(-35 ${x + bw / 2} ${H - PAD.b + 12})`}>
                    {r.label.length > 14 ? `${r.label.slice(0, 13)}…` : r.label}
                  </text>
                )}
              </g>
            );
          })}
        </svg>
      )}
      {data && table && (
        <table className="data-table" data-testid={`chart-data-${chart.id}`}>
          <caption className="muted" style={{ textAlign: "left" }}>
            {chart.title}
          </caption>
          <thead>
            <tr>
              <th scope="col">{chart.type === "histogram" ? "Range" : chart.field}</th>
              <th scope="col" className="num">
                Features
              </th>
              {measured && (
                <th scope="col" className="num">
                  {opText}
                </th>
              )}
              <th scope="col">
                <span className="sr-only">Filter</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.key}>
                <td>{r.label}</td>
                <td className="num">{fmtNum(r.count)}</td>
                {measured && <td className="num">{r.value === undefined ? "–" : fmtNum(r.value)}</td>}
                <td>
                  <button data-tip={isActive(r) ? "Show all features" : "Show only these features"} type="button" className="link-btn" onClick={() => choose(r)} aria-pressed={isActive(r)}>
                    {isActive(r) ? "Clear filter" : "Filter map"}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {data && (
        <p className="muted" style={{ margin: 0, fontSize: 11 }}>
          {fmtNum(data.total)} features
          {data.nulls ? ` · ${fmtNum(data.nulls)} without a value` : ""}
          {data.other ? ` · ${fmtNum(data.other)} in other categories` : ""}
          {data.truncated ? " · stopped at the row limit; numbers cover the rows read" : ""}
        </p>
      )}
    </>
  );
}

function SummaryWidget({ ws, layerId }: { ws: Workspace; layerId: string }) {
  const name = useWs(ws, (s) => vectorLayerInfo(s, layerId)?.name ?? "Layer");
  const count = useWs(ws, (s) => vectorLayerInfo(s, layerId)?.featureCount ?? null);
  return (
    <div className="widget-head">
      <h3>{name}</h3>
      <span>{count === null ? "" : `${fmtNum(count)} features`}</span>
    </div>
  );
}
