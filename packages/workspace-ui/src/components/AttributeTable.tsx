// eslint-disable-next-line @typescript-eslint/triple-slash-reference -- ambient GeoJSON types shared with the host apps
/// <reference path="../geojson.d.ts" />
import { useCallback, useEffect, useMemo, useState } from "react";
import { type Cursor, type DatasetRecord, type FieldType, type HistoryEntry, type TableRow, errorText } from "../data";
import { type Workspace, useWs } from "../store";
import { isReadOnlyDataset, layersOfDataset, runEdit, undoRedo } from "../userdata";
import { updateNode } from "../project";
import { copyText, isTextField, toTsv } from "../clipboard";
import { notify } from "../notify";
import { openMenu } from "./ContextMenu";

const OPS = [
  { op: "=", label: "equals" },
  { op: "!=", label: "is not" },
  { op: ">", label: ">" },
  { op: ">=", label: "≥" },
  { op: "<", label: "<" },
  { op: "<=", label: "≤" },
  { op: "LIKE", label: "matches (% wildcard)" },
  { op: "ILIKE", label: "matches, any case" },
  { op: "IS NULL", label: "is empty" },
  { op: "IS NOT NULL", label: "is not empty" },
] as const;

interface Condition {
  field: string;
  op: string;
  value: string;
}

function quoteValue(v: string, t: FieldType | undefined): string {
  if (t === "integer" || t === "real") {
    const n = Number(v);
    return Number.isFinite(n) ? String(n) : `'${v.replace(/'/g, "''")}'`;
  }
  if (t === "boolean") return /^(true|1|yes)$/i.test(v) ? "TRUE" : "FALSE";
  return `'${v.replace(/'/g, "''")}'`;
}

/** Build a filter expression from visual conditions (the same language the server checks). */
export function buildExpression(conds: Condition[], join: "AND" | "OR", fields: DatasetRecord["fields"]): string {
  return conds
    .filter((c) => c.field && c.op)
    .map((c) => {
      const f = `"${c.field.replace(/"/g, '""')}"`;
      if (c.op === "IS NULL" || c.op === "IS NOT NULL") return `${f} ${c.op}`;
      return `${f} ${c.op} ${quoteValue(c.value, fields.find((x) => x.name === c.field)?.type)}`;
    })
    .join(` ${join} `);
}

function QueryBuilder({ rec, onApply }: { rec: DatasetRecord; onApply: (expr: string, spatial: "none" | "view" | "selection-shape") => void }) {
  const [conds, setConds] = useState<Condition[]>([{ field: rec.fields[0]?.name ?? "", op: "=", value: "" }]);
  const [join, setJoin] = useState<"AND" | "OR">("AND");
  const [spatial, setSpatial] = useState<"none" | "view" | "selection-shape">("none");
  const expr = buildExpression(conds, join, rec.fields);
  return (
    <div className="query-builder" data-testid="query-builder" aria-label="Query builder">
      {conds.map((c, i) => (
        <div className="qb-row" key={i}>
          <select value={c.field} aria-label={`Condition ${i + 1} field`} onChange={(e) => setConds(conds.map((x, j) => (j === i ? { ...x, field: e.target.value } : x)))}>
            <option value="fid">fid</option>
            {rec.fields.map((f) => (
              <option key={f.name} value={f.name}>
                {f.name}
              </option>
            ))}
          </select>
          <select value={c.op} aria-label={`Condition ${i + 1} operator`} onChange={(e) => setConds(conds.map((x, j) => (j === i ? { ...x, op: e.target.value } : x)))}>
            {OPS.map((o) => (
              <option key={o.op} value={o.op}>
                {o.label}
              </option>
            ))}
          </select>
          {!c.op.includes("NULL") && (
            <input value={c.value} aria-label={`Condition ${i + 1} value`} onChange={(e) => setConds(conds.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)))} />
          )}
          <button type="button" className="icon-btn" aria-label={`Remove condition ${i + 1}`} onClick={() => setConds(conds.filter((_, j) => j !== i))}>
            ×
          </button>
        </div>
      ))}
      <div className="qb-row">
        <button data-tip="Add a condition" type="button" className="link-btn" onClick={() => setConds([...conds, { field: rec.fields[0]?.name ?? "fid", op: "=", value: "" }])}>
          + condition
        </button>
        <label className="field inline">
          Combine
          <select value={join} onChange={(e) => setJoin(e.target.value as "AND" | "OR")} aria-label="Combine conditions">
            <option value="AND">all (AND)</option>
            <option value="OR">any (OR)</option>
          </select>
        </label>
        <label className="field inline">
          Where
          <select value={spatial} onChange={(e) => setSpatial(e.target.value as typeof spatial)} aria-label="Spatial condition">
            <option value="none">anywhere</option>
            <option value="view">in the current view</option>
          </select>
        </label>
      </div>
      <code className="qb-expr" data-testid="qb-expression">{expr || "(no condition)"}</code>
      <button data-tip="Filter the table" type="button" className="btn primary" onClick={() => onApply(expr, spatial)} data-testid="qb-run">
        Run query
      </button>
    </div>
  );
}

function CalcDialog({ ws, rec, selected, onClose }: { ws: Workspace; rec: DatasetRecord; selected: number[]; onClose: () => void }) {
  const [field, setField] = useState(rec.fields[0]?.name ?? "");
  const [newName, setNewName] = useState("");
  const [type, setType] = useState<FieldType>("real");
  const [expr, setExpr] = useState("");
  const [onlySel, setOnlySel] = useState(selected.length > 0);
  const [msg, setMsg] = useState<string | null>(null);
  const create = field === "__new__";
  return (
    <div className="calc" role="dialog" aria-label="Field calculator" data-testid="calc">
      <label className="field inline">
        Field
        <select value={field} onChange={(e) => setField(e.target.value)} aria-label="Target field">
          {rec.fields.map((f) => (
            <option key={f.name} value={f.name}>
              {f.name} ({f.type})
            </option>
          ))}
          <option value="__new__">New field…</option>
        </select>
      </label>
      {create && (
        <>
          <input value={newName} onChange={(e) => setNewName(e.target.value)} placeholder="field name" aria-label="New field name" />
          <select value={type} onChange={(e) => setType(e.target.value as FieldType)} aria-label="New field type">
            {(["integer", "real", "text", "boolean", "date", "datetime"] as FieldType[]).map((t) => (
              <option key={t} value={t}>
                {t}
              </option>
            ))}
          </select>
        </>
      )}
      <label className="field">
        Expression (fields in "quotes", functions round, upper, lower, length, coalesce, concat; $area, $length, $x, $y)
        <input value={expr} onChange={(e) => setExpr(e.target.value)} placeholder={'round("height" * 3.28, 1)'} aria-label="Calculator expression" />
      </label>
      <label className="check">
        <input type="checkbox" checked={onlySel} disabled={!selected.length} onChange={(e) => setOnlySel(e.target.checked)} />
        Only the {selected.length} selected record(s)
      </label>
      <div className="catalog-actions">
        <button data-tip="Write the values to the field"
          type="button"
          className="btn primary"
          data-testid="calc-run"
          onClick={async () => {
            try {
              await runEdit(ws, rec.id, {
                op: "calculate",
                field: create ? newName.trim() : field,
                expression: expr,
                fids: onlySel ? selected : null,
                createType: create ? type : null,
              });
              onClose();
            } catch (e) {
              setMsg(errorText(e));
            }
          }}
        >
          Calculate
        </button>
        <button data-tip="Close without changes" type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
      </div>
      {msg && <p className="import-result error" role="alert">{msg}</p>}
    </div>
  );
}

export function AttributeTable({ ws }: { ws: Workspace }) {
  const id = useWs(ws, (s) => s.tableDatasetId);
  const rec = useWs(ws, (s) => (id ? s.datasets[id] : undefined));
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const mapApi = useWs(ws, (s) => s.mapApi);
  const [rows, setRows] = useState<TableRow[]>([]);
  const [total, setTotal] = useState<number | null>(null);
  const [cursors, setCursors] = useState<Array<Cursor | null>>([null]);
  const [next, setNext] = useState<Cursor | null>(null);
  const [sort, setSort] = useState<{ field: string; desc: boolean } | null>(null);
  const [filter, setFilter] = useState("");
  const [applied, setApplied] = useState("");
  const [onlyIds, setOnlyIds] = useState<number[] | null>(null);
  const [selected, setSelected] = useState<number[]>([]);
  const [editing, setEditing] = useState<{ fid: number; field: string; value: string } | null>(null);
  const [panel, setPanel] = useState<"none" | "query" | "calc" | "field" | "history">("none");
  const [error, setError] = useState<string | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [newField, setNewField] = useState({ name: "", type: "text" as FieldType });
  const [bulk, setBulk] = useState({ field: "", value: "" });
  const page = cursors.length;
  const readOnly = isReadOnlyDataset(rec) || ws.getState().readOnly;

  const load = useCallback(
    async (after: Cursor | null) => {
      if (!rec || !transport.data) return;
      try {
        const p = await transport.data.table(projectId, rec.id, {
          filter: applied || undefined,
          sort: sort?.field,
          desc: sort?.desc,
          after,
          limit: 50,
          ...(onlyIds ? { fids: onlyIds.slice(0, 1000) } : {}),
        });
        setRows(p.rows);
        setTotal(p.total);
        setNext(p.next);
        setError(null);
      } catch (e) {
        setError(errorText(e));
      }
    },
    [rec, transport, projectId, applied, sort, onlyIds],
  );

  // Reload the current page on any change, including a new revision after an edit.
  useEffect(() => {
    void load(cursors[cursors.length - 1] ?? null);
  }, [load, cursors, rec?.revision]);

  useEffect(() => {
    setCursors([null]);
    setSelected([]);
  }, [id, applied, sort, onlyIds]);

  const fields = useMemo(() => rec?.fields ?? [], [rec]);
  if (!id || !rec) return null;

  const saveCell = async () => {
    if (!editing) return;
    const { fid, field, value } = editing;
    setEditing(null);
    try {
      await runEdit(ws, rec.id, { op: "setValues", changes: [{ fid, values: { [field]: value === "" ? null : value } }] });
    } catch (e) {
      setError(errorText(e));
    }
  };

  const runQuery = async (expr: string, spatial: "none" | "view" | "selection-shape") => {
    if (!transport.data) return;
    try {
      let geometry: GeoJSON.Geometry | undefined;
      if (spatial === "view") {
        const b = mapApi?.bounds();
        if (b) geometry = { type: "Polygon", coordinates: [[[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]], [b[0], b[1]]]] };
      }
      const r = await transport.data.select(projectId, rec.id, { filter: expr || undefined, ...(geometry ? { spatial: { geometry, predicate: "intersects" } } : {}), limit: 100_000 });
      setOnlyIds(r.ids);
      setApplied("");
      setFilter(expr);
      ws.setState({ selection: { byDataset: { [`user:${rec.id}`]: r.ids }, method: "list", truncated: r.truncated, pending: false } });
      ws.getState().announce(`${r.ids.length} feature(s) match.`);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const toggleSel = (fid: number) => setSelected((s) => (s.includes(fid) ? s.filter((x) => x !== fid) : [...s, fid]));

  /** Copy rows as tab-separated text (pastes into a spreadsheet as cells). */
  const copyRows = async (fids: number[]) => {
    let list = rows.filter((r) => fids.includes(r.fid));
    if (list.length < fids.length && transport.data) {
      try {
        list = (await transport.data.table(projectId, rec.id, { fids: fids.slice(0, 5000), limit: 5000 })).rows;
      } catch (e) {
        setError(errorText(e));
        return;
      }
    }
    const names = fields.map((f) => f.name);
    void copyText(toTsv(["fid", ...names], list.map((r) => [r.fid, ...names.map((n) => r.properties[n])])), list.length === 1 ? "Row" : `${list.length} rows`);
  };

  const deleteRows = async (fids: number[]) => {
    try {
      await runEdit(ws, rec.id, { op: "delete", fids });
      setSelected((s) => s.filter((x) => !fids.includes(x)));
      notify(`Deleted ${fids.length} row${fids.length === 1 ? "" : "s"}`, { action: { label: "Undo", run: () => void undoRedo(ws, rec.id, "undo") } });
    } catch (e) {
      setError(errorText(e));
    }
  };

  const rowMenu = (e: React.MouseEvent, r: TableRow) => {
    const field = (e.target as Element).closest?.("td[data-field]")?.getAttribute("data-field") ?? null;
    const many = selected.includes(r.fid) && selected.length > 1 ? selected : [r.fid];
    openMenu(
      e,
      [
        ...(field ? [{ label: `Copy ${field}`, run: () => void copyText(String(r.properties[field] ?? ""), "Value") }] : []),
        { label: many.length > 1 ? `Copy ${many.length} selected rows` : "Copy row", run: () => void copyRows(many) },
        { label: "Zoom to feature", divider: true, disabled: !r.bbox, run: () => r.bbox && mapApi?.fitBounds(r.bbox) },
        { label: many.length > 1 ? "Show selected on map" : "Show on map", run: () => ws.setState({ selection: { byDataset: { [`user:${rec.id}`]: many }, method: "list", truncated: false, pending: false } }) },
        ...(!readOnly && field ? [{ label: `Edit ${field}`, run: () => setEditing({ fid: r.fid, field, value: r.properties[field] === null || r.properties[field] === undefined ? "" : String(r.properties[field]) }) }] : []),
        ...(!readOnly ? [{ label: many.length > 1 ? `Delete ${many.length} rows` : "Delete row", danger: true, divider: true, run: () => void deleteRows(many) }] : []),
      ],
      { label: `Row ${r.fid} actions` },
    );
  };

  return (
    <section
      className="table-drawer"
      aria-label={`${rec.name} attribute table`}
      data-testid="attribute-table"
      onKeyDown={(e) => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c" && selected.length && !isTextField(e.target) && !window.getSelection()?.toString()) {
          e.preventDefault();
          void copyRows(selected);
        }
      }}
    >
      <header className="table-head">
        <h2>
          {rec.name} <span className="muted">· {total?.toLocaleString() ?? "…"} rows · revision {rec.revision}</span>
        </h2>
        <div className="table-tools">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              setOnlyIds(null);
              setApplied(filter.trim());
            }}
          >
            <input className="filter-input" value={filter} onChange={(e) => setFilter(e.target.value)} placeholder={'Filter, e.g. "height" > 10'} aria-label="Attribute filter" data-testid="table-filter" />
          </form>
          <button data-tip="Build a filter from conditions" type="button" className="btn" onClick={() => setPanel(panel === "query" ? "none" : "query")} aria-pressed={panel === "query"}>
            Query builder
          </button>
          {(applied || onlyIds) && (
            <button data-tip="Show all rows" type="button" className="btn" onClick={() => { setApplied(""); setOnlyIds(null); setFilter(""); }}>
              Clear filter
            </button>
          )}
          {(applied || onlyIds) && !readOnly && (
            <button
              type="button"
              className="btn"
              title="Draw only matching features on the map (saved with the project)"
              onClick={() => {
                const expr = applied || filter;
                for (const l of layersOfDataset(ws, rec.id)) ws.getState().setTree((t) => updateNode(t, l.id, { filter: expr || undefined }));
                ws.getState().announce("Layer filter saved.");
              }}
            >
              Use as layer filter
            </button>
          )}
          {!readOnly && (
            <>
              <button data-tip="Compute values for a field" type="button" className="btn" onClick={() => setPanel(panel === "calc" ? "none" : "calc")} data-testid="calc-open">
                Calculate
              </button>
              <button data-tip="Add or remove fields" type="button" className="btn" onClick={() => setPanel(panel === "field" ? "none" : "field")}>
                Fields
              </button>
              <button data-tip="Undo the last edit" type="button" className="btn" aria-label="Undo" onClick={() => void undoRedo(ws, rec.id, "undo")} data-testid="table-undo">
                ↶ Undo
              </button>
              <button data-tip="Redo the last undone edit" type="button" className="btn" aria-label="Redo" onClick={() => void undoRedo(ws, rec.id, "redo")} data-testid="table-redo">
                ↷ Redo
              </button>
            </>
          )}
          <button data-tip="Show the edit history"
            type="button"
            className="btn"
            onClick={async () => {
              setPanel(panel === "history" ? "none" : "history");
              if (transport.data) setHistory(await transport.data.history(projectId, rec.id));
            }}
          >
            History
          </button>
          <button data-tip="Close the table" type="button" className="icon-btn" aria-label="Close table" onClick={() => ws.setState({ tableDatasetId: null })}>
            ×
          </button>
        </div>
      </header>
      {readOnly && <p className="muted">This layer is a read-only service snapshot. Make a working copy to edit it.</p>}
      {panel === "query" && <QueryBuilder rec={rec} onApply={runQuery} />}
      {panel === "calc" && <CalcDialog ws={ws} rec={rec} selected={selected} onClose={() => setPanel("none")} />}
      {panel === "field" && (
        <div className="calc" aria-label="Fields">
          <input value={newField.name} onChange={(e) => setNewField({ ...newField, name: e.target.value })} placeholder="new field name" aria-label="Field name" />
          <select value={newField.type} onChange={(e) => setNewField({ ...newField, type: e.target.value as FieldType })} aria-label="Field type">
            {(["integer", "real", "text", "boolean", "date", "datetime"] as FieldType[]).map((t) => (
              <option key={t}>{t}</option>
            ))}
          </select>
          <button data-tip="Create the field"
            type="button"
            className="btn primary"
            data-testid="add-field"
            onClick={async () => {
              try {
                await runEdit(ws, rec.id, { op: "addField", name: newField.name.trim(), type: newField.type });
                setNewField({ name: "", type: "text" });
              } catch (e) {
                setError(errorText(e));
              }
            }}
          >
            Add field
          </button>
          {selected.length > 0 && (
            <span className="bulk">
              Set
              <select value={bulk.field} onChange={(e) => setBulk({ ...bulk, field: e.target.value })} aria-label="Bulk edit field">
                <option value="">field…</option>
                {fields.map((f) => (
                  <option key={f.name}>{f.name}</option>
                ))}
              </select>
              to
              <input value={bulk.value} onChange={(e) => setBulk({ ...bulk, value: e.target.value })} aria-label="Bulk edit value" />
              <button data-tip="Apply to the selected rows"
                type="button"
                className="btn"
                data-testid="bulk-apply"
                onClick={async () => {
                  if (!bulk.field) return;
                  try {
                    await runEdit(ws, rec.id, { op: "setValues", changes: selected.map((fid) => ({ fid, values: { [bulk.field]: bulk.value === "" ? null : bulk.value } })) });
                  } catch (e) {
                    setError(errorText(e));
                  }
                }}
              >
                for {selected.length} selected
              </button>
            </span>
          )}
        </div>
      )}
      {panel === "history" && (
        <ol className="history" aria-label="Edit history">
          {history.map((h) => (
            <li key={h.seq} className={h.state}>
              {h.label} <span className="muted">→ r{h.revision} · {h.state}</span>
            </li>
          ))}
          {history.length === 0 && <li className="muted">No edits yet.</li>}
        </ol>
      )}
      {error && (
        <p className="import-result error" role="alert" data-testid="table-error">
          {error}
        </p>
      )}
      <div className="table-scroll">
        <table className="attr-table">
          <thead>
            <tr>
              <th>
                <input type="checkbox" aria-label="Select all rows on this page" checked={rows.length > 0 && rows.every((r) => selected.includes(r.fid))} onChange={(e) => setSelected(e.target.checked ? rows.map((r) => r.fid) : [])} />
              </th>
              {["fid", ...fields.map((f) => f.name)].map((name) => (
                <th key={name}>
                  <button
                    type="button"
                    className="sort-btn"
                    aria-label={`Sort by ${name}`}
                    onClick={() => setSort(sort?.field === name ? { field: name, desc: !sort.desc } : { field: name, desc: false })}
                  >
                    {name}
                    {sort?.field === name ? (sort.desc ? " ▼" : " ▲") : ""}
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.fid} className={selected.includes(r.fid) ? "selected" : ""} data-fid={r.fid} onContextMenu={(e) => rowMenu(e, r)}>
                <td>
                  <input type="checkbox" aria-label={`Select row ${r.fid}`} checked={selected.includes(r.fid)} onChange={() => toggleSel(r.fid)} />
                </td>
                <td>
                  <button type="button" className="link-btn" title="Zoom to feature" onClick={() => r.bbox && mapApi?.fitBounds(r.bbox)}>
                    {r.fid}
                  </button>
                </td>
                {fields.map((f) => (
                  <td
                    key={f.name}
                    onDoubleClick={() => !readOnly && setEditing({ fid: r.fid, field: f.name, value: r.properties[f.name] === null || r.properties[f.name] === undefined ? "" : String(r.properties[f.name]) })}
                    data-field={f.name}
                  >
                    {editing && editing.fid === r.fid && editing.field === f.name ? (
                      <input
                        autoFocus
                        value={editing.value}
                        aria-label={`Edit ${f.name} of ${r.fid}`}
                        onChange={(e) => setEditing({ ...editing, value: e.target.value })}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") void saveCell();
                          if (e.key === "Escape") setEditing(null);
                        }}
                        onBlur={() => void saveCell()}
                      />
                    ) : (
                      String(r.properties[f.name] ?? "")
                    )}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <footer className="table-foot">
        <button data-tip="Previous page" type="button" className="btn" disabled={page <= 1} onClick={() => setCursors(cursors.slice(0, -1))}>
          ‹ Previous
        </button>
        <span className="muted">Page {page}</span>
        <button data-tip="Next page" type="button" className="btn" disabled={!next} onClick={() => next && setCursors([...cursors, next])} data-testid="table-next">
          Next ›
        </button>
        {selected.length > 0 && readOnly && (
          <button data-tip="Copy the selected rows (Ctrl+C)" type="button" className="btn" onClick={() => void copyRows(selected)}>
            Copy {selected.length}
          </button>
        )}
        {selected.length > 0 && !readOnly && (
          <>
            <span className="muted">{selected.length} selected</span>
            <button data-tip="Copy the selected rows (Ctrl+C)" type="button" className="btn" data-testid="copy-rows" onClick={() => void copyRows(selected)}>
              Copy
            </button>
            <button data-tip="Select these rows on the map" type="button" className="btn" onClick={() => ws.setState({ selection: { byDataset: { [`user:${rec.id}`]: selected }, method: "list", truncated: false, pending: false } })}>
              Show on map
            </button>
            <button data-tip="Delete the selected rows"
              type="button"
              className="btn danger"
              data-testid="delete-rows"
              onClick={() => void deleteRows(selected)}
            >
              Delete
            </button>
          </>
        )}
      </footer>
    </section>
  );
}
