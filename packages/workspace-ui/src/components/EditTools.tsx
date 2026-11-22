import { useState } from "react";
import { notify } from "../notify";
import { errorText } from "../data";
import { MODE_LABEL, type Mode, type Workspace, useWs } from "../store";
import { runEdit, undoRedo } from "../userdata";

const TOOLS: Mode[] = ["edit-point", "edit-line", "edit-polygon", "edit-vertex", "edit-move", "edit-split"];

/** Floating editing toolbar for the layer being edited. */
export function EditToolbar({ ws }: { ws: Workspace }) {
  const editing = useWs(ws, (s) => s.editing);
  const mode = useWs(ws, (s) => s.mode);
  const rec = useWs(ws, (s) => (s.editing ? s.datasets[s.editing.datasetId] : undefined));
  const selection = useWs(ws, (s) => s.selection);
  const [tolerance, setTolerance] = useState(5);
  const [busy, setBusy] = useState(false);
  if (!editing || !rec) return null;
  const selected = selection?.byDataset[`user:${rec.id}`] ?? [];
  const g = rec.geometryType.replace("Multi", "");
  const allowed = (m: Mode) =>
    (m === "edit-point" && (g === "Point" || g === "Geometry")) ||
    (m === "edit-line" && (g === "LineString" || g === "Geometry")) ||
    (m === "edit-polygon" && (g === "Polygon" || g === "Geometry")) ||
    ["edit-vertex", "edit-move", "edit-split"].includes(m);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      ws.setState({ editing: { ...(ws.getState().editing ?? editing), message: errorText(e) } });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="edit-toolbar" role="toolbar" aria-label={`Editing ${rec.name}`} data-testid="edit-toolbar">
      <strong className="edit-title">Editing {rec.name}</strong>
      <div className="edit-tools">
        {TOOLS.filter(allowed).map((m) => (
          <button key={m} type="button" className={`btn ${mode === m ? "active" : ""}`} aria-pressed={mode === m} data-testid={`tool-${m}`} onClick={() => ws.getState().setMode(mode === m ? "inspect" : m)}>
            {MODE_LABEL[m]}
          </button>
        ))}
      </div>
      <div className="edit-tools">
        <label className="check">
          <input type="checkbox" checked={editing.snapping} onChange={(e) => ws.setState({ editing: { ...editing, snapping: e.target.checked } })} data-testid="snapping" />
          Snapping
        </label>
        <label className="check" title="Keep self-intersecting shapes and flag them instead of refusing them">
          <input type="checkbox" checked={editing.allowInvalid} onChange={(e) => ws.setState({ editing: { ...editing, allowInvalid: e.target.checked } })} />
          Allow invalid
        </label>
        <button data-tip="Merge the selected features" type="button" className="btn" disabled={busy || selected.length < 2} data-testid="edit-merge" onClick={() => act(() => runEdit(ws, rec.id, { op: "merge", fids: selected }))}>
          Merge {selected.length > 1 ? selected.length : ""}
        </button>
        <button data-tip="Split multi-part features" type="button" className="btn" disabled={busy || editing.fid === null} data-testid="edit-explode" onClick={() => act(() => runEdit(ws, rec.id, { op: "explode", fid: editing.fid as number }))}>
          Explode parts
        </button>
        <button data-tip="Delete the selected features"
          type="button"
          className="btn danger"
          disabled={busy || (selected.length === 0 && editing.fid === null)}
          data-testid="edit-delete"
          onClick={() =>
            act(async () => {
              const fids = selected.length ? selected : [editing.fid as number];
              await runEdit(ws, rec.id, { op: "delete", fids });
              ws.setState({ editing: { ...editing, fid: null, geometry: null }, selection: null });
              notify(`Deleted ${fids.length} feature${fids.length === 1 ? "" : "s"}`, { action: { label: "Undo", run: () => void undoRedo(ws, rec.id, "undo") } });
            })
          }
        >
          Delete
        </button>
      </div>
      <div className="edit-tools">
        <button data-tip="Check geometries for errors"
          type="button"
          className="btn"
          disabled={busy}
          data-testid="edit-validate"
          onClick={() =>
            act(async () => {
              const s = ws.getState();
              if (!s.transport.data) return;
              const bad = await s.transport.data.validate(s.projectId, rec.id);
              ws.setState({
                editing: { ...editing, message: bad.length ? `${bad.length} invalid: ${bad.slice(0, 5).map((b) => `#${b.fid}`).join(", ")}` : "All geometries are valid." },
                selection: bad.length ? { byDataset: { [`user:${rec.id}`]: bad.map((b) => b.fid) }, method: "list", truncated: false, pending: false } : s.selection,
              });
            })
          }
        >
          Validate
        </button>
        <button data-tip="Fix invalid geometries" type="button" className="btn" disabled={busy} data-testid="edit-repair" onClick={() => act(() => runEdit(ws, rec.id, { op: "repair", fids: selected.length ? selected : null }))}>
          Repair
        </button>
        <label className="field inline">
          Simplify (m)
          <input type="number" min={0.1} step={0.5} value={tolerance} onChange={(e) => setTolerance(Number(e.target.value))} style={{ width: 64 }} aria-label="Simplify tolerance in metres" />
        </label>
        <button data-tip="Remove unneeded vertices" type="button" className="btn" disabled={busy} data-testid="edit-simplify" onClick={() => act(() => runEdit(ws, rec.id, { op: "simplify", fids: selected.length ? selected : null, toleranceM: tolerance }))}>
          Simplify
        </button>
        <button data-tip="Undo the last edit" type="button" className="btn" data-testid="edit-undo" onClick={() => act(() => undoRedo(ws, rec.id, "undo"))}>
          ↶ Undo
        </button>
        <button data-tip="Redo the last undone edit" type="button" className="btn" data-testid="edit-redo" onClick={() => act(() => undoRedo(ws, rec.id, "redo"))}>
          ↷ Redo
        </button>
        <button data-tip="Finish editing this layer"
          type="button"
          className="btn primary"
          onClick={() => {
            ws.setState({ editing: null });
            ws.getState().setMode("inspect");
          }}
          data-testid="edit-stop"
        >
          Stop editing
        </button>
      </div>
      {editing.fid !== null && <p className="muted">Feature {editing.fid} selected for editing.</p>}
      {editing.message && (
        <p className="edit-message" role="status" data-testid="edit-message">
          {editing.message}
        </p>
      )}
    </div>
  );
}
