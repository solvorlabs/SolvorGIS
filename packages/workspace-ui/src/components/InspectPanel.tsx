import { useEffect, useMemo, useRef, useState } from "react";
import { selectionCount } from "../selection";
import { type Workspace, useWs } from "../store";
import { datasetOf } from "../style";
import type { FeatureRecord } from "../transport";
import { copyText, toTsv } from "../clipboard";
import { openMenu } from "./ContextMenu";

/** Copy features of a public layer as tab-separated text (first 5,000). */
async function copyFeatures(ws: Workspace, datasetLogicalId: string, ids: number[], columns: string[]) {
  const recs = await ws.getState().transport.getFeatures(datasetLogicalId, ids.slice(0, 5000));
  const attrs = columns.filter((c) => c !== "id");
  void copyText(toTsv(columns, recs.map((r) => [r.id, ...attrs.map((a) => r.properties[a])])), recs.length === 1 ? "Feature" : `${recs.length} features`);
}

const ROW_H = 30;
const PAGE = 200;

/** Windowed table: only rows in view are rendered, so large selections stay responsive. */
function VirtualTable({ ws, datasetLogicalId, ids }: { ws: Workspace; datasetLogicalId: string; ids: number[] }) {
  const catalog = useWs(ws, (s) => s.catalog);
  const transport = useWs(ws, (s) => s.transport);
  const mapApi = useWs(ws, (s) => s.mapApi);
  const d = datasetOf(catalog, datasetLogicalId);
  const [records, setRecords] = useState<Map<number, FeatureRecord>>(new Map());
  const [scroll, setScroll] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const loading = useRef(new Set<number>());
  const height = Math.min(ids.length, 10) * ROW_H + ROW_H;
  const first = Math.max(0, Math.floor(scroll / ROW_H) - 5);
  const last = Math.min(ids.length, first + Math.ceil(height / ROW_H) + 10);
  const columns = useMemo(() => ["id", ...(d?.attributes ?? []).map((a) => a.name)], [d]);

  useEffect(() => {
    setRecords(new Map());
    loading.current.clear();
  }, [datasetLogicalId, ids]);

  useEffect(() => {
    const page = Math.floor(first / PAGE);
    if (loading.current.has(page) || !d?.features) return;
    loading.current.add(page);
    const slice = ids.slice(page * PAGE, page * PAGE + PAGE);
    transport
      .getFeatures(datasetLogicalId, slice)
      .then((recs) =>
        setRecords((m) => {
          const next = new Map(m);
          for (const r of recs) next.set(r.id, r);
          return next;
        }),
      )
      .catch((e: unknown) => setError(String(e)));
  }, [first, ids, datasetLogicalId, transport, d]);

  const rows = [];
  for (let i = first; i < last; i++) {
    const id = ids[i] as number;
    const r = records.get(id);
    rows.push(
      <tr
        key={id}
        style={{ position: "absolute", top: (i + 1) * ROW_H, height: ROW_H, display: "flex", width: "100%" }}
        aria-rowindex={i + 2}
        onContextMenu={(e) =>
          openMenu(
            e,
            [
              { label: "Copy row", disabled: !r, run: () => r && void copyText(toTsv(columns, [[r.id, ...columns.slice(1).map((c) => r.properties[c])]]), "Row") },
              { label: `Copy all ${ids.length} rows`, run: () => void copyFeatures(ws, datasetLogicalId, ids, columns) },
              { label: "Zoom to feature", divider: true, disabled: !r?.bbox, run: () => r?.bbox && mapApi?.fitBounds(r.bbox) },
            ],
            { label: `Feature ${id} actions` },
          )
        }
      >
        {columns.map((c) => (
          <td key={c} className={c === "id" ? "num" : undefined}>
            {c === "id" ? (
              <button type="button" className="link-btn" onClick={() => r?.bbox && mapApi?.fitBounds(r.bbox)} aria-label={`Zoom to feature ${id}`}>
                {id}
              </button>
            ) : (
              String(r?.properties[c] ?? (r ? "" : "…"))
            )}
          </td>
        ))}
      </tr>,
    );
  }
  return (
    <div className="vtable" style={{ height }} onScroll={(e) => setScroll(e.currentTarget.scrollTop)} tabIndex={0} aria-label={`${d?.title ?? datasetLogicalId} attributes`}>
      {error && <p className="warning">{error}</p>}
      <table role="grid" aria-rowcount={ids.length + 1} style={{ height: (ids.length + 1) * ROW_H, position: "relative", display: "block" }}>
        <thead>
          <tr style={{ position: "sticky", top: 0, height: ROW_H, display: "flex", width: "100%", zIndex: 1 }} aria-rowindex={1}>
            {columns.map((c) => (
              <th key={c} scope="col">
                {c}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>{rows}</tbody>
      </table>
    </div>
  );
}

export function InspectPanel({ ws }: { ws: Workspace }) {
  const selection = useWs(ws, (s) => s.selection);
  const catalog = useWs(ws, (s) => s.catalog);
  const mapApi = useWs(ws, (s) => s.mapApi);
  const predicate = useWs(ws, (s) => s.predicate);
  const proximityM = useWs(ws, (s) => s.proximityM);
  const [inView, setInView] = useState<ReturnType<NonNullable<typeof mapApi>["renderedFeatures"]> | null>(null);
  const count = selectionCount(selection);
  return (
    <section className="panel" aria-label="Inspect">
      <header className="panel-head">
        <h2>Inspect</h2>
        <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close panel" onClick={() => ws.setState({ panel: null })}>
          ×
        </button>
      </header>
      <div className="selection-options">
        <label className="field inline">
          Selection rule
          <select value={predicate} onChange={(e) => ws.setState({ predicate: e.target.value as "intersects" | "within" })}>
            <option value="intersects">Intersects the shape</option>
            <option value="within">Completely inside the shape</option>
          </select>
        </label>
        <label className="field inline">
          Distance (m)
          <input type="number" min={1} max={50000} value={proximityM} onChange={(e) => ws.setState({ proximityM: Math.max(1, Number(e.target.value)) })} />
        </label>
      </div>
      <p className="muted" data-testid="selection-summary" aria-live="polite">
        {selection?.pending
          ? `Preselected ${count} rendered features; running exact query…`
          : count
            ? `${count} feature${count === 1 ? "" : "s"} selected by ${selection?.method}${selection?.predicate ? ` (${selection.predicate})` : ""}${selection?.truncated ? " — limit reached" : ""}.`
            : "Click a feature, or use a selection tool."}
      </p>
      {selection && !selection.pending &&
        Object.entries(selection.byDataset).map(([ds, ids]) => (
          <div key={ds} className="selection-group">
            <h3 className="selection-head">
              <span>
                {datasetOf(catalog, ds)?.title ?? ds} <span className="muted">({ids.length})</span>
              </span>
              {datasetOf(catalog, ds)?.features && (
                <button
                  type="button"
                  className="link-btn"
                  data-tip="Copy the attributes as a table"
                  onClick={() => void copyFeatures(ws, ds, ids, ["id", ...(datasetOf(catalog, ds)?.attributes ?? []).map((a) => a.name)])}
                >
                  Copy
                </button>
              )}
            </h3>
            <VirtualTable ws={ws} datasetLogicalId={ds} ids={ids} />
          </div>
        ))}
      {count > 0 && (
        <button data-tip="Deselect all features" type="button" className="btn" onClick={() => ws.setState({ selection: null, popup: null })}>
          Clear selection
        </button>
      )}
      <hr />
      <div>
        <button data-tip="List features in the current view" type="button" className="btn" onClick={() => setInView(mapApi?.renderedFeatures() ?? [])} data-testid="list-in-view">
          List features in view
        </button>
        {inView && (
          <ul className="in-view" aria-label="Features in view">
            {inView.slice(0, 300).map((f) => (
              <li key={`${f.datasetLogicalId}:${f.id}`}>
                <button data-tip="Zoom to this feature"
                  type="button"
                  className="link-btn"
                  onClick={() => ws.setState({ selection: { byDataset: { [f.datasetLogicalId]: [f.id] }, method: "list", truncated: false, pending: false } })}
                >
                  {String(f.properties.name ?? f.properties.class ?? f.id)}
                </button>{" "}
                <span className="muted">{f.layerName}</span>
              </li>
            ))}
            {inView.length > 300 && <li className="muted">…and {inView.length - 300} more. Zoom in to narrow the list.</li>}
            {inView.length === 0 && <li className="muted">No selectable features in view.</li>}
          </ul>
        )}
      </div>
    </section>
  );
}
