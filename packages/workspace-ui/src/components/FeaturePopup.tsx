import { attributesText, copyText } from "../clipboard";
import { formatCoordinate } from "../geo";
import { openMenu } from "./ContextMenu";
import { CopyIcon } from "./icons";
import { buildingHeight } from "./Terrain";
import { type Workspace, useWs } from "../store";
import { datasetOf } from "../style";

/** Compact identify overview anchored at the clicked point; "Details" opens the Inspect panel. */
export function FeaturePopup({ ws, x, y }: { ws: Workspace; x: number; y: number }) {
  const popup = useWs(ws, (s) => s.popup);
  const catalog = useWs(ws, (s) => s.catalog);
  if (!popup) return null;
  const d = datasetOf(catalog, popup.datasetLogicalId);
  const fromBasemap = popup.datasetLogicalId === "basemap";
  const cls = typeof popup.properties.class === "string" ? popup.properties.class.replace(/_/g, " ") : null;
  const title = String((fromBasemap ? (popup.properties["name:en"] ?? popup.properties.name) : popup.properties[d?.titleAttribute ?? "name"]) ?? (cls ? `${cls.charAt(0).toUpperCase()}${cls.slice(1)}` : null) ?? (fromBasemap ? "No name recorded" : `Feature ${popup.id}`));
  const bh = popup.datasetLogicalId === "osm.buildings" ? buildingHeight(popup.properties) : null;
  const rh = fromBasemap && popup.properties.render_height !== undefined ? Number(popup.properties.render_height) : null;
  const rows = Object.entries(popup.properties)
    .filter(([k, v]) => k !== "mvt_id" && v !== null && v !== "" && k !== (d?.titleAttribute ?? "name") && !(fromBasemap && ["name", "name:en", "render_height", "render_min_height"].includes(k)))
    .slice(0, 4);
  return (
    <div
      className="feature-popup"
      role="dialog"
      aria-label={`${popup.layerName}: ${title}`}
      style={{ left: x, top: y }}
      data-testid="feature-popup"
      onContextMenu={(e) => {
        const dd = (e.target as Element).closest?.("[data-attr]") as HTMLElement | null;
        const key = dd?.dataset.attr;
        openMenu(
          e,
          [
            ...(key ? [{ label: `Copy ${key}`, run: () => void copyText(String(popup.properties[key] ?? ""), "Value") }] : []),
            { label: "Copy all attributes", run: () => void copyText(attributesText(popup.properties), "Attributes") },
            { label: "Copy name", run: () => void copyText(title, "Name") },
            { label: "Copy coordinates", run: () => void copyText(formatCoordinate(popup.lngLat, ws.getState().doc.coordinatePreferences?.display ?? "decimal_degrees"), "Coordinates") },
          ],
          { label: "Feature actions" },
        );
      }}
    >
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
      {rh !== null && Number.isFinite(rh) && (
        <p className="muted" data-testid="basemap-height">
          Height about {Math.round(rh)} m (from the map data)
        </p>
      )}
      {rows.length > 0 && (
        <dl className="kv">
          {rows.map(([k, v]) => (
            <div key={k} data-attr={k}>
              <dt>{k}</dt>
              <dd>{String(v)}</dd>
            </div>
          ))}
        </dl>
      )}
      <div className="feature-popup-foot">
        <span className="muted">{fromBasemap ? "From the basemap" : `ID ${popup.id}`}</span>
        <button type="button" className="icon-btn popup-copy" data-tip="Copy all attributes" aria-label="Copy all attributes" data-testid="popup-copy" onClick={() => void copyText(attributesText(popup.properties), "Attributes")}>
          <CopyIcon />
        </button>
        {fromBasemap ? null : popup.datasetLogicalId.startsWith("user:") ? (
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
