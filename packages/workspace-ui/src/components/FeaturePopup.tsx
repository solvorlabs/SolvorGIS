import { buildingHeight } from "./Terrain";
import { type Workspace, useWs } from "../store";
import { datasetOf } from "../style";

/** Compact identify overview anchored at the clicked point; "Details" opens the Inspect panel. */
export function FeaturePopup({ ws, x, y }: { ws: Workspace; x: number; y: number }) {
  const popup = useWs(ws, (s) => s.popup);
  const catalog = useWs(ws, (s) => s.catalog);
  if (!popup) return null;
  const d = datasetOf(catalog, popup.datasetLogicalId);
  const title = String(popup.properties[d?.titleAttribute ?? "name"] ?? popup.properties.class ?? `Feature ${popup.id}`);
  const bh = popup.datasetLogicalId === "osm.buildings" ? buildingHeight(popup.properties) : null;
  const rows = Object.entries(popup.properties)
    .filter(([k, v]) => k !== "mvt_id" && v !== null && v !== "" && k !== (d?.titleAttribute ?? "name"))
    .slice(0, 4);
  return (
    <div className="feature-popup" role="dialog" aria-label={`${popup.layerName}: ${title}`} style={{ left: x, top: y }} data-testid="feature-popup">
      <div className="feature-popup-head">
        <div>
          <div className="eyebrow">{popup.layerName}</div>
          <strong>{title}</strong>
        </div>
        <button data-tip="Close" type="button" className="icon-btn" aria-label="Close" onClick={() => ws.setState({ popup: null })}>
          ×
        </button>
      </div>
      {bh && (
        <p className="muted" data-testid="building-height" data-source={bh.source}>
          {bh.source === "mapped" ? `Height ${bh.metres} m (mapped)` : bh.source === "estimated" ? `Height about ${bh.metres} m (estimated: storeys × 3 m)` : "Height unknown"}
        </p>
      )}
      {rows.length > 0 && (
        <dl className="kv">
          {rows.map(([k, v]) => (
            <div key={k}>
              <dt>{k}</dt>
              <dd>{String(v)}</dd>
            </div>
          ))}
        </dl>
      )}
      <div className="feature-popup-foot">
        <span className="muted">ID {popup.id}</span>
        {popup.datasetLogicalId.startsWith("user:") ? (
          <button data-tip="Open the attribute table" type="button" className="link-btn" onClick={() => ws.setState({ tableDatasetId: popup.datasetLogicalId.slice(5) })}>
            Open table
          </button>
        ) : (
          <button data-tip="Show layer details" type="button" className="link-btn" onClick={() => ws.setState({ panel: "inspect" })}>
            Details
          </button>
        )}
      </div>
    </div>
  );
}
