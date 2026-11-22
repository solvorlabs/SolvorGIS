import type { LayerGroup, LayerNode, MapLayer, ProjectDocument } from "@solvor/contracts";
import { useState } from "react";
import { addGroup, findNode, moveNode, parentOf, removeNode, reparentNode, updateNode } from "../project";
import { type Workspace, useWs } from "../store";
import { datasetOf } from "../style";
import { errorText } from "../data";
import { addUserLayer, isReadOnlyDataset } from "../userdata";
import { RasterStyleFor } from "./Imagery";
import { SymbologyEditor } from "./Symbology";
import { PRODUCT_LABEL } from "../time";

const BASEMAPS: Array<{ id: ProjectDocument["basemap"]; title: string; swatch: string }> = [
  { id: "street", title: "Street", swatch: "linear-gradient(135deg,#f2efe9 55%,#a8cbe8 55%)" },
  { id: "satellite", title: "Satellite", swatch: "linear-gradient(135deg,#3d4a33,#7a7c62)" },
  { id: "terrain", title: "Terrain", swatch: "linear-gradient(135deg,#cfcabd,#8f8a7e)" },
  { id: "none", title: "None", swatch: "#f6f5f2" },
];

export function BasemapGallery({ ws }: { ws: Workspace }) {
  const basemap = useWs(ws, (s) => s.doc.basemap);
  const readOnly = useWs(ws, (s) => s.readOnly);
  return (
    <fieldset className="basemaps" aria-label="Basemap">
      <legend>Basemap</legend>
      {BASEMAPS.map((b) => (
        <label key={b.id} className={`basemap ${basemap === b.id ? "active" : ""}`} data-tip={b.id === "none" ? "No basemap" : `${b.title} basemap`}>
          <input
            type="radio"
            name="basemap"
            value={b.id}
            checked={basemap === b.id}
            onChange={() => (readOnly ? ws.setState({ doc: { ...ws.getState().doc, basemap: b.id } }) : ws.getState().update((d) => ({ ...d, basemap: b.id })))}
          />
          <span className="swatch" style={{ background: b.swatch }} aria-hidden="true" />
          {b.title}
        </label>
      ))}
    </fieldset>
  );
}

function Row({ ws, node, depth }: { ws: Workspace; node: LayerNode; depth: number }) {
  const catalog = useWs(ws, (s) => s.catalog);
  const inspector = useWs(ws, (s) => s.inspectorLayerId);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const tree = useWs(ws, (s) => s.doc.layerTree);
  const set = (patch: Partial<MapLayer> | Partial<LayerGroup>) => {
    if (readOnly) ws.setState({ doc: { ...ws.getState().doc, layerTree: updateNode(ws.getState().doc.layerTree, node.id, patch) } });
    else ws.getState().setTree((t) => updateNode(t, node.id, patch));
  };
  const move = (delta: -1 | 1) => {
    ws.getState().setTree((t) => moveNode(t, node.id, delta));
    ws.getState().announce(`${node.name} moved ${delta < 0 ? "up" : "down"}.`);
  };
  const groups: LayerGroup[] = [];
  const collect = (ns: LayerNode[]) => ns.forEach((n) => n.kind === "group" && (groups.push(n), collect(n.children)));
  collect(tree);
  const parent = parentOf(tree, node.id);
  const d = node.kind === "layer" && node.source.datasetLogicalId ? datasetOf(catalog, node.source.datasetLogicalId) : undefined;

  const onDrop = (e: React.DragEvent) => {
    e.preventDefault();
    const id = e.dataTransfer.getData("text/solvor-layer");
    if (!id || id === node.id) return;
    ws.getState().setTree((t) => {
      if (node.kind === "group") return reparentNode(t, id, node.id, 0);
      const p = parentOf(t, node.id);
      const siblings = p ? p.children : t;
      return reparentNode(t, id, p?.id ?? null, siblings.findIndex((n) => n.id === node.id));
    });
  };

  return (
    <li className={`layer-row depth-${Math.min(depth, 4)}`} aria-label={node.name} data-layer-id={node.id}>
      <div
        className={`layer-line ${inspector === node.id ? "selected" : ""}`}
        draggable={!readOnly}
        onDragStart={(e) => e.dataTransfer.setData("text/solvor-layer", node.id)}
        onDragOver={(e) => !readOnly && e.preventDefault()}
        onDrop={onDrop}
        style={{ paddingLeft: 6 + depth * 14 }}
      >
        {node.kind === "group" && (
          <button type="button" className="icon-btn" aria-expanded={node.expanded !== false} aria-label={`${node.expanded !== false ? "Collapse" : "Expand"} ${node.name}`} onClick={() => set({ expanded: node.expanded === false })}>
            {node.expanded !== false ? "▾" : "▸"}
          </button>
        )}
        <input type="checkbox" checked={node.visible} aria-label={`Show ${node.name}`} onChange={(e) => set({ visible: e.target.checked })} />
        <button data-tip={`Settings for ${node.name}`} type="button" className="layer-name" onClick={() => ws.setState({ inspectorLayerId: inspector === node.id ? null : node.id })} title={d ? `${d.provider} · ${d.licence}` : undefined}>
          {node.kind === "group" ? <strong>{node.name}</strong> : node.name}
        </button>
        {!readOnly && (
          <span className="row-actions">
            <button type="button" className="icon-btn" aria-label={`Move ${node.name} up`} onClick={() => move(-1)}>
              ↑
            </button>
            <button type="button" className="icon-btn" aria-label={`Move ${node.name} down`} onClick={() => move(1)}>
              ↓
            </button>
          </span>
        )}
      </div>
      {node.kind === "layer" && (
        <div className="layer-opacity" style={{ paddingLeft: 30 + depth * 14 }}>
          <input
            type="range"
            min={0}
            max={100}
            value={Math.round(node.opacity * 100)}
            aria-label={`${node.name} opacity`}
            onChange={(e) => set({ opacity: Number(e.target.value) / 100 })}
          />
          <span className="muted">{Math.round(node.opacity * 100)}%</span>
        </div>
      )}
      {inspector === node.id && (
        <LayerInspector ws={ws} node={node} groups={groups.filter((g) => g.id !== node.id)} parentId={parent?.id ?? null} />
      )}
      {node.kind === "group" && node.expanded !== false && (
        <ul className="layer-list" aria-label={`${node.name} layers`}>
          {node.children.map((c) => (
            <Row key={c.id} ws={ws} node={c} depth={depth + 1} />
          ))}
          {node.children.length === 0 && <li className="muted empty-group">Drop layers here</li>}
        </ul>
      )}
    </li>
  );
}

function LayerInspector({ ws, node, groups, parentId }: { ws: Workspace; node: LayerNode; groups: LayerGroup[]; parentId: string | null }) {
  const catalog = useWs(ws, (s) => s.catalog);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const mapApi = useWs(ws, (s) => s.mapApi);
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const userRec = useWs(ws, (s) => (node.kind === "layer" && node.source.userDatasetId ? s.datasets[node.source.userDatasetId] : undefined));
  const editing = useWs(ws, (s) => s.editing);
  const [msg, setMsg] = useState<string | null>(null);
  const d = node.kind === "layer" && node.source.datasetLogicalId ? datasetOf(catalog, node.source.datasetLogicalId) : undefined;
  const style = node.kind === "layer" ? { ...(d?.defaultStyle ?? {}), ...(node.style ?? {}) } : {};
  const setStyle = (patch: Record<string, unknown>) =>
    node.kind === "layer" && ws.getState().setTree((t) => updateNode(t, node.id, { style: { ...(node.style ?? {}), ...patch } }));
  return (
    <div className="inspector" role="region" aria-label={`${node.name} settings`}>
      {!readOnly && (
        <label className="field">
          Name
          <input value={node.name} onChange={(e) => e.target.value.trim() && ws.getState().setTree((t) => updateNode(t, node.id, { name: e.target.value }))} />
        </label>
      )}
      {node.kind === "layer" && d && (
        <>
          {!readOnly && d.kind === "vector" && (
            <div className="style-grid">
              <label className="field">
                {d.geometryType === "line" ? "Line colour" : "Fill colour"}
                <input type="color" value={style.color ?? "#3388cc"} onChange={(e) => setStyle({ color: e.target.value })} />
              </label>
              {d.geometryType === "polygon" && (
                <label className="field">
                  Outline
                  <input type="color" value={style.outlineColor ?? "#555555"} onChange={(e) => setStyle({ outlineColor: e.target.value })} />
                </label>
              )}
              {d.geometryType === "line" && (
                <label className="field">
                  Width
                  <input type="number" min={0.5} max={20} step={0.5} value={style.width ?? 2} onChange={(e) => setStyle({ width: Number(e.target.value) })} />
                </label>
              )}
              {d.geometryType === "point" && (
                <label className="field">
                  Radius
                  <input type="number" min={1} max={20} step={1} value={style.radius ?? 4} onChange={(e) => setStyle({ radius: Number(e.target.value) })} />
                </label>
              )}
              {d.titleAttribute && (
                <label className="check">
                  <input type="checkbox" checked={Boolean(style.labels)} onChange={(e) => setStyle({ labels: e.target.checked })} />
                  Labels
                </label>
              )}
              <button data-tip="Back to the default style" type="button" className="link-btn" onClick={() => node.kind === "layer" && ws.getState().setTree((t) => updateNode(t, node.id, { style: undefined }))}>
                Reset style
              </button>
            </div>
          )}
          <dl className="kv source-meta" aria-label="Source">
            <div><dt>Source</dt><dd>{d.provider}</dd></div>
            <div><dt>Licence</dt><dd>{d.licence}</dd></div>
            <div><dt>Updated</dt><dd>{d.timestamp.slice(0, 10)}</dd></div>
            <div><dt>CRS</dt><dd>{d.crs}</dd></div>
            {d.resolution && <div><dt>Resolution</dt><dd>{d.resolution}</dd></div>}
            {d.featureCount !== undefined && <div><dt>Features</dt><dd>{d.featureCount.toLocaleString()}</dd></div>}
            <div><dt>Revision</dt><dd>{node.kind === "layer" ? (node.source.revisionId ?? d.revisionId) : d.revisionId}</dd></div>
          </dl>
          <p className="attribution-note">{d.attribution}</p>
        </>
      )}
      {node.kind === "layer" && userRec?.kind === "raster" && !readOnly && <RasterStyleFor ws={ws} layerId={node.id} />}
      {node.kind === "layer" && !readOnly && (userRec?.kind === "vector" || (d?.kind === "vector" && d.features)) && <SymbologyEditor ws={ws} layerId={node.id} />}
      {node.kind === "layer" && userRec?.time && (
        <p className="muted" data-testid="layer-time-label">
          {PRODUCT_LABEL[userRec.time.product]}
          {userRec.time.label ? ` · ${userRec.time.label}` : ""}
        </p>
      )}
      {node.kind === "layer" && userRec && (
        <div className="user-layer-actions" aria-label="Layer data">
          <p className="muted">
            {userRec.kind === "raster" ? "Raster" : `${userRec.geometryType} · ${userRec.featureCount.toLocaleString()} features`} · {userRec.epsg ? `EPSG:${userRec.epsg}` : userRec.crsName} · r{userRec.revision}
            {userRec.source ? ` · ${userRec.source.kind.toUpperCase()} snapshot` : ""}
          </p>
          <div className="catalog-actions">
            {userRec.kind === "vector" && (
              <button data-tip="Open the attribute table" type="button" className="btn" data-testid="open-table" onClick={() => ws.setState({ tableDatasetId: userRec.id })}>
                Attribute table
              </button>
            )}
            {userRec.kind === "vector" && !readOnly && !isReadOnlyDataset(userRec) && (
              <button data-tip={editing?.datasetId === userRec.id ? "Finish editing" : "Edit features of this layer"}
                type="button"
                className={`btn ${editing?.datasetId === userRec.id ? "active" : ""}`}
                data-testid="start-editing"
                onClick={() =>
                  ws.setState({
                    editing: editing?.datasetId === userRec.id ? null : { datasetId: userRec.id, layerId: node.id, fid: null, geometry: null, snapping: true, allowInvalid: false, message: null },
                  })
                }
              >
                {editing?.datasetId === userRec.id ? "Stop editing" : "Edit"}
              </button>
            )}
            <button data-tip="Source, refresh and export" type="button" className="btn" data-testid="open-details" onClick={() => ws.setState({ detailsDatasetId: userRec.id, panel: "details" })}>
              Details
            </button>
          </div>
        </div>
      )}
      {node.kind === "layer" && node.source.service && (
        <p className="muted">
          Live {node.source.service.kind.toUpperCase()} service · {node.source.service.url ?? node.source.service.pmtiles ?? ""}
          {node.source.service.attribution ? ` · ${node.source.service.attribution}` : ""}
        </p>
      )}
      {node.kind === "layer" && d?.features && !readOnly && transport.data && (
        <div className="catalog-actions">
          <button data-tip="Copy into the project to edit"
            type="button"
            className="btn"
            data-testid="working-copy"
            title="Copy this public dataset into the project to edit it; the pinned public source stays unchanged"
            onClick={async () => {
              setMsg(null);
              const data = transport.data;
              if (!data) return;
              try {
                const r = await data.copyPublic(projectId, d.logicalId);
                addUserLayer(ws, r.dataset, false);
                setMsg(`Working copy “${r.dataset.name}” added.`);
              } catch (e) {
                setMsg(errorText(e));
              }
            }}
          >
            Make editable copy
          </button>
        </div>
      )}
      {msg && <p className="service-message" role="status">{msg}</p>}
      <div className="inspector-actions">
        {node.kind === "layer" && (userRec?.bbox ?? null) && (
          <button data-tip="Zoom to the layer's extent" type="button" className="btn" onClick={() => userRec?.bbox && mapApi?.fitBounds(userRec.bbox)}>
            Zoom to layer
          </button>
        )}
        {node.kind === "layer" && d && (
          <button data-tip="Zoom to the layer's extent" type="button" className="btn" onClick={() => mapApi?.fitBounds(d.bounds as [number, number, number, number])}>
            Zoom to layer
          </button>
        )}
        {!readOnly && (
          <>
            <label className="field inline">
              Group
              <select
                value={parentId ?? ""}
                onChange={(e) => ws.getState().setTree((t) => reparentNode(t, node.id, e.target.value || null, 0))}
              >
                <option value="">(top level)</option>
                {groups.map((g) => (
                  <option key={g.id} value={g.id}>
                    {g.name}
                  </option>
                ))}
              </select>
            </label>
            <button data-tip="Remove the layer from the map"
              type="button"
              className="btn danger"
              onClick={() => {
                ws.getState().setTree((t) => removeNode(t, node.id));
                ws.setState({ inspectorLayerId: null });
                ws.getState().announce(`${node.name} removed.`);
              }}
            >
              Remove
            </button>
          </>
        )}
      </div>
    </div>
  );
}

export function LayersPanel({ ws }: { ws: Workspace }) {
  const tree = useWs(ws, (s) => s.doc.layerTree);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const missing = useWs(ws, (s) => s.missingDatasets);
  const [groupName, setGroupName] = useState("");
  return (
    <section className="panel layers-panel" aria-label="Layers" data-tour="layers">
      <header className="panel-head">
        <h2>Layers</h2>
        <button type="button" className="icon-btn panel-close" aria-label="Hide layers" onClick={() => ws.setState({ layersOpen: false })}>
          ×
        </button>
      </header>
      <BasemapGallery ws={ws} />
      {tree.length === 0 && (
        <p className="muted">
          No layers yet. <button data-tip="Find public data to add" type="button" className="link-btn" onClick={() => ws.setState({ panel: "browse" })}>Browse data</button> to add one.
        </p>
      )}
      <ul className="layer-list root" aria-label="Layer tree, top layer first">
        {tree.map((n) => (
          <Row key={n.id} ws={ws} node={n} depth={0} />
        ))}
      </ul>
      {missing.length > 0 && <p className="warning">Not in the current data set: {missing.join(", ")}</p>}
      {!readOnly && (
        <form
          className="add-group"
          onSubmit={(e) => {
            e.preventDefault();
            if (!groupName.trim()) return;
            ws.getState().setTree((t) => addGroup(t, groupName.trim()));
            setGroupName("");
          }}
        >
          <input value={groupName} onChange={(e) => setGroupName(e.target.value)} placeholder="New group name" aria-label="New group name" />
          <button data-tip="Create a layer group" type="submit" className="btn">
            Add group
          </button>
        </form>
      )}
    </section>
  );
}

export { findNode };
